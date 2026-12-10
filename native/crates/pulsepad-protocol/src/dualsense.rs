//! Clean-room DualSense (`0x0CE6`) & DualSense Edge (`0x0DF2`) USB & Bluetooth HID
//! input parsers, mic frame demuxer + RFC 6716 TOC inspector, canonical 47-byte `SetStateData`
//! builder with dirty-bit tracking, `0x02` / `0x31` / `0x32` / `0x35` / `0x36` output builders,
//! and USB `0x02` -> Bluetooth `0x31` translator.

use crate::crc::{validate_bt_input_crc32, validate_bt_output_crc32, write_bt_output_crc32};
use crate::ds4::{decode_dpad, decode_faces, decode_touch, decode_upper};
use crate::triggers::encode_trigger_effect;
use pulsepad_core::{
    AudioRouteTarget, BluetoothAudioDestination, ControllerGeneration, ControllerInputState,
    ControllerModel, ControllerTransport, DualSenseAudioContract, LedConfig, ReportCompleteness,
    TouchContact, TriggerEffectConfig, buttons, jack_flags,
};
use thiserror::Error;

pub const DS5_USB_INPUT_LEN: usize = 64;
pub const DS5_USB_OUTPUT_LEN: usize = 48;
pub const DS5_EDGE_USB_OUTPUT_LEN: usize = 64;
pub const DS5_BT_BASIC_INPUT_LEN: usize = 10;
pub const DS5_BT_EXTENDED_INPUT_LEN: usize = 78;
pub const DS5_BT_OUTPUT_STATE_LEN: usize = 78;
pub const DS5_BT_PRIME_LEN: usize = 142;
pub const DS5_BT_HAPTICS_LEN: usize = 142;
pub const DS5_BT_SPEAKER_LEN: usize = 334;
pub const DS5_BT_COMBINED_LEN: usize = 398;
pub const DS5_SET_STATE_LEN: usize = 47;
pub const DS5_HAPTICS_PAYLOAD_LEN: usize = 64;
pub const DS5_OPUS_PAYLOAD_LEN: usize = 200;
pub const DS5_BT_MIC_OPUS_LEN: usize = 71;

/// ValidFlag0 bits (SetStateData offset 0).
pub mod valid_flag0 {
    pub const ENABLE_RUMBLE_EMU: u8 = 1 << 0;
    pub const USE_RUMBLE_NOT_HAPTICS: u8 = 1 << 1;
    pub const ALLOW_RIGHT_TRIGGER: u8 = 1 << 2;
    pub const ALLOW_LEFT_TRIGGER: u8 = 1 << 3;
    pub const ALLOW_HP_VOLUME: u8 = 1 << 4;
    pub const ALLOW_SPK_VOLUME: u8 = 1 << 5;
    pub const ALLOW_MIC_VOLUME: u8 = 1 << 6;
    pub const ALLOW_AUDIO_CONTROL: u8 = 1 << 7;
}

/// ValidFlag1 bits (SetStateData offset 1).
pub mod valid_flag1 {
    pub const ALLOW_MUTE_LED: u8 = 1 << 0;
    pub const ALLOW_AUDIO_MUTE: u8 = 1 << 1;
    pub const ALLOW_LED_COLOR: u8 = 1 << 2;
    pub const RESET_LIGHTS: u8 = 1 << 3;
    pub const ALLOW_PLAYER_LEDS: u8 = 1 << 4;
    pub const ALLOW_HAPTIC_LPF: u8 = 1 << 5;
    pub const ALLOW_MOTOR_POWER: u8 = 1 << 6;
    pub const ALLOW_AUDIO_CONTROL2: u8 = 1 << 7;
}

/// ValidFlag2 bits (SetStateData offset 38).
pub mod valid_flag2 {
    pub const ALLOW_BRIGHTNESS: u8 = 1 << 0;
    pub const ALLOW_COLOR_FADE_ANIM: u8 = 1 << 1;
    pub const ENABLE_IMPROVED_RUMBLE_EMU: u8 = 1 << 2;
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Ds5ParseError {
    #[error("empty report")]
    Empty,
    #[error("unsupported transport")]
    UnsupportedTransport,
    #[error("unexpected report ID 0x{0:02X}")]
    WrongReportId(u8),
    #[error("wrong report length {actual}, expected {expected}")]
    WrongLength { actual: usize, expected: usize },
    #[error("Bluetooth report is a microphone frame, not controller state")]
    MicrophoneFrameNotState,
    #[error("Bluetooth report lacks normal input flag (0x01)")]
    NoInputState,
    #[error("Bluetooth CRC-32 mismatch")]
    BadCrc,
    #[error("reserved D-pad nibble {0}")]
    ReservedDpad(u8),
}

/// Parsed RFC 6716 §3.1 Opus TOC header for DualSense BT microphone frame inspection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpusTocInfo {
    pub raw_toc: u8,
    pub config: u8,
    pub is_stereo: bool,
    pub frame_code: u8,
}

impl OpusTocInfo {
    pub const fn parse(toc: u8) -> Self {
        Self {
            raw_toc: toc,
            config: toc >> 3,
            is_stereo: ((toc >> 2) & 1) != 0,
            frame_code: toc & 0x03,
        }
    }
}

/// Extracted DualSense Bluetooth `0x31` 71-byte Opus microphone frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ds5BtMicFrame {
    pub sequence: u8,
    pub toc: OpusTocInfo,
    pub payload: [u8; DS5_BT_MIC_OPUS_LEN],
}

/// Demux a DualSense BT `0x31` report: returns `Some(Ds5BtMicFrame)` if CRC-valid and mic flag (`0x02`) is set.
pub fn extract_dualsense_bt_mic_frame(report: &[u8]) -> Option<Ds5BtMicFrame> {
    if report.len() < DS5_BT_EXTENDED_INPUT_LEN || report[0] != 0x31 {
        return None;
    }
    let logical = &report[..DS5_BT_EXTENDED_INPUT_LEN];
    if (logical[1] & 0x02) == 0 || !validate_bt_input_crc32(logical) {
        return None;
    }
    let mut payload = [0u8; DS5_BT_MIC_OPUS_LEN];
    payload.copy_from_slice(&logical[3..74]);
    Some(Ds5BtMicFrame {
        sequence: logical[2],
        toc: OpusTocInfo::parse(payload[0]),
        payload,
    })
}

/// Strictly parse DualSense USB (`0x01`, 64 B), BT Basic (`0x01`, 10 B), or BT Extended (`0x31`, 78 B, CRC-checked).
pub fn parse_dualsense_input(
    report: &[u8],
    model: ControllerModel,
    transport: ControllerTransport,
    generation: ControllerGeneration,
) -> Result<ControllerInputState, Ds5ParseError> {
    if report.is_empty() {
        return Err(Ds5ParseError::Empty);
    }

    match transport {
        ControllerTransport::Usb => {
            if report[0] != 0x01 {
                return Err(Ds5ParseError::WrongReportId(report[0]));
            }
            if report.len() < DS5_USB_INPUT_LEN {
                return Err(Ds5ParseError::WrongLength {
                    actual: report.len(),
                    expected: DS5_USB_INPUT_LEN,
                });
            }
            parse_dualsense_full(&report[..DS5_USB_INPUT_LEN], 0, model, transport, generation)
        }
        ControllerTransport::Bluetooth => match report[0] {
            0x01 => {
                if report.len() < DS5_BT_BASIC_INPUT_LEN {
                    return Err(Ds5ParseError::WrongLength {
                        actual: report.len(),
                        expected: DS5_BT_BASIC_INPUT_LEN,
                    });
                }
                parse_dualsense_basic_bt(report, model, generation)
            }
            0x31 => {
                if report.len() < DS5_BT_EXTENDED_INPUT_LEN {
                    return Err(Ds5ParseError::WrongLength {
                        actual: report.len(),
                        expected: DS5_BT_EXTENDED_INPUT_LEN,
                    });
                }
                let logical = &report[..DS5_BT_EXTENDED_INPUT_LEN];
                if !validate_bt_input_crc32(logical) {
                    return Err(Ds5ParseError::BadCrc);
                }
                if (logical[1] & 0x02) != 0 {
                    return Err(Ds5ParseError::MicrophoneFrameNotState);
                }
                if (logical[1] & 0x01) == 0 {
                    return Err(Ds5ParseError::NoInputState);
                }
                parse_dualsense_full(logical, 1, model, transport, generation)
            }
            other => Err(Ds5ParseError::WrongReportId(other)),
        },
        ControllerTransport::Unknown => Err(Ds5ParseError::UnsupportedTransport),
    }
}

fn parse_dualsense_basic_bt(
    report: &[u8],
    model: ControllerModel,
    generation: ControllerGeneration,
) -> Result<ControllerInputState, Ds5ParseError> {
    let dpad = report[5] & 0x0F;
    if dpad > 8 {
        return Err(Ds5ParseError::ReservedDpad(dpad));
    }
    let mut btn = decode_dpad(dpad) | decode_faces(report[5]) | decode_upper(report[6]);
    if (report[7] & 0x01) != 0 {
        btn |= buttons::PS;
    }
    if (report[7] & 0x02) != 0 {
        btn |= buttons::TOUCHPAD_CLICK;
    }
    Ok(ControllerInputState {
        model,
        transport: ControllerTransport::Bluetooth,
        generation,
        completeness: ReportCompleteness::Basic,
        buttons: btn,
        lx: report[1],
        ly: report[2],
        rx: report[3],
        ry: report[4],
        l2: report[8],
        r2: report[9],
        gyro: [0; 3],
        accel: [0; 3],
        sensor_timestamp: 0,
        temperature_raw: 0,
        battery_percent: 0,
        charging_state: 3,
        jack_status: 0,
        trigger_status_l: 0,
        trigger_status_r: 0,
        touches: [TouchContact::default(); 2],
    })
}

fn parse_dualsense_full(
    report: &[u8],
    o: usize,
    model: ControllerModel,
    transport: ControllerTransport,
    generation: ControllerGeneration,
) -> Result<ControllerInputState, Ds5ParseError> {
    let dpad = report[o + 8] & 0x0F;
    if dpad > 8 {
        return Err(Ds5ParseError::ReservedDpad(dpad));
    }
    let mut btn = decode_dpad(dpad) | decode_faces(report[o + 8]) | decode_upper(report[o + 9]);
    let aux = report[o + 10];
    if (aux & 0x01) != 0 {
        btn |= buttons::PS;
    }
    if (aux & 0x02) != 0 {
        btn |= buttons::TOUCHPAD_CLICK;
    }
    if (aux & 0x04) != 0 {
        btn |= buttons::MUTE_BUTTON;
    }
    if model == ControllerModel::DualSenseEdge {
        if (aux & 0x10) != 0 {
            btn |= buttons::EDGE_FN_L;
        }
        if (aux & 0x20) != 0 {
            btn |= buttons::EDGE_FN_R;
        }
        if (aux & 0x40) != 0 {
            btn |= buttons::EDGE_BLP;
        }
        if (aux & 0x80) != 0 {
            btn |= buttons::EDGE_BRP;
        }
    }

    let read_i16 = |idx: usize| i16::from_le_bytes([report[idx], report[idx + 1]]);
    let gyro = [read_i16(o + 16), read_i16(o + 18), read_i16(o + 20)];
    let accel = [read_i16(o + 22), read_i16(o + 24), read_i16(o + 26)];
    let sensor_timestamp = u32::from_le_bytes([
        report[o + 28],
        report[o + 29],
        report[o + 30],
        report[o + 31],
    ]);
    let temperature_raw = report[o + 32] as i8;

    let touches = [
        decode_touch(&report[o + 33..o + 37], 1079),
        decode_touch(&report[o + 37..o + 41], 1079),
    ];

    let trigger_status_r = report[o + 42];
    let trigger_status_l = report[o + 43];

    let status0 = report[o + 53];
    let status1 = report[o + 54];

    let bat_level = (status0 & 0x0F).min(10);
    let bat_state = (status0 >> 4) & 0x0F;
    let charging_state = match bat_state {
        0x0 => 0, // discharging
        0x1 => 1, // charging
        0x2 => 2, // full
        _ => 3,   // fault/unknown
    };
    let battery_percent = if charging_state == 2 {
        100
    } else {
        ((bat_level as u16 * 100) / 10).min(100) as u8
    };

    let mut jflags = 0u8;
    if (status1 & 0x01) != 0 {
        jflags |= jack_flags::HEADPHONES_PLUGGED;
    }
    if (status1 & 0x02) != 0 {
        jflags |= jack_flags::EXTERNAL_MIC_PLUGGED;
    }
    if (status1 & 0x04) != 0 {
        jflags |= jack_flags::HW_MUTE_LATCHED;
    }
    if (status1 & 0x18) != 0 {
        jflags |= jack_flags::USB_CABLE_POWER;
    }

    Ok(ControllerInputState {
        model,
        transport,
        generation,
        completeness: ReportCompleteness::Full,
        buttons: btn,
        lx: report[o + 1],
        ly: report[o + 2],
        rx: report[o + 3],
        ry: report[o + 4],
        l2: report[o + 5],
        r2: report[o + 6],
        gyro,
        accel,
        sensor_timestamp,
        temperature_raw,
        battery_percent,
        charging_state,
        jack_status: jflags,
        trigger_status_l,
        trigger_status_r,
        touches,
    })
}

/// Dirty-bit mask for DualSense `SetStateData` so unchanged ticks emit `ValidFlag0/1/2 = 0`
/// and NEVER re-trigger adaptive trigger motors or LED fade animations at 100 Hz.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DualSenseDirtyFlags {
    pub rumble: bool,
    pub haptic_lpf: bool,
    pub motor_power: bool,
    pub triggers: bool,
    pub audio_route: bool,
    pub mic_vol: bool,
    pub mic_mute: bool,
    pub leds: bool,
    pub mute_led: bool,
    pub initial_bt_takeover: bool,
    pub restore_usb_unmute: bool,
}

impl DualSenseDirtyFlags {
    pub const fn all() -> Self {
        Self {
            rumble: true,
            haptic_lpf: true,
            motor_power: true,
            triggers: true,
            audio_route: true,
            mic_vol: true,
            mic_mute: true,
            leds: true,
            mute_led: true,
            initial_bt_takeover: true,
            restore_usb_unmute: false,
        }
    }

    /// Pure audio-routing dirty mask (`vf0 = 0xB0`, `vf1 = 0x82`) without `ENABLE_RUMBLE_EMU`.
    /// Empirically required for glitch-free DualSense Bluetooth `0x31` -> `0x32` -> `0x36` audio priming!
    pub const fn audio_only() -> Self {
        Self {
            rumble: false,
            haptic_lpf: false,
            motor_power: false,
            triggers: false,
            audio_route: true,
            mic_vol: false,
            mic_mute: false,
            leds: false,
            mute_led: false,
            initial_bt_takeover: false,
            restore_usb_unmute: false,
        }
    }

    pub const fn any(self) -> bool {
        self.rumble
            || self.haptic_lpf
            || self.motor_power
            || self.triggers
            || self.audio_route
            || self.mic_vol
            || self.mic_mute
            || self.leds
            || self.mute_led
            || self.initial_bt_takeover
            || self.restore_usb_unmute
    }
}

/// Parameters for building a canonical 0-based 47-byte DualSense `SetStateData` payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DualSenseOutputParams {
    pub transport: ControllerTransport,
    pub rumble_right: u8,
    pub rumble_left: u8,
    pub improved_rumble_emu: bool,
    pub haptic_lpf: bool,
    /// DualSense Byte 36 upper nibble (`0..=7`: 0 = 100% power, 1..=7 = -12.5% per step).
    pub haptic_power_reduction: u8,
    /// DualSense Byte 36 lower nibble (`0..=7`: 0 = 100% trigger force, 1..=7 = -12.5% per step).
    pub trigger_power_reduction: u8,
    pub trigger_left: TriggerEffectConfig,
    pub trigger_right: TriggerEffectConfig,
    pub leds: LedConfig,
    pub audio_route: AudioRouteTarget,
    pub jack_headphones_plugged: bool,
    pub speaker_volume_pct: u8,
    pub headphone_volume_pct: u8,
    pub mic_volume_pct: u8,
    pub speaker_preamp: u8,
    pub mic_muted: bool,
    pub all_audio_muted: bool,
    pub audio_contract: DualSenseAudioContract,
    pub host_timestamp: u32,
}

impl Default for DualSenseOutputParams {
    fn default() -> Self {
        Self {
            transport: ControllerTransport::Bluetooth,
            rumble_right: 0,
            rumble_left: 0,
            improved_rumble_emu: true,
            haptic_lpf: false,
            haptic_power_reduction: 0,
            trigger_power_reduction: 0,
            trigger_left: TriggerEffectConfig::Off,
            trigger_right: TriggerEffectConfig::Off,
            leds: LedConfig::default(),
            audio_route: AudioRouteTarget::Off,
            jack_headphones_plugged: false,
            speaker_volume_pct: 80,
            headphone_volume_pct: 75,
            mic_volume_pct: 75,
            speaker_preamp: 2,
            mic_muted: true,
            all_audio_muted: false,
            audio_contract: DualSenseAudioContract::DualSenseClient,
            host_timestamp: 0,
        }
    }
}

/// Map 0..=100% UI slider onto DualSense safe volume ceiling (`0x00..=0x64`; speaker min `0x3D` when nonzero).
pub const fn pct_to_ds5_speaker_vol(pct: u8) -> u8 {
    if pct == 0 {
        return 0;
    }
    let clamped = if pct > 100 { 100 } else { pct } as u16;
    (0x3D + ((clamped * (0x64 - 0x3D)) / 100)) as u8
}

pub const fn pct_to_ds5_headphone_vol(pct: u8) -> u8 {
    let clamped = if pct > 100 { 100 } else { pct } as u16;
    ((clamped * 0x64) / 100) as u8
}

pub const fn pct_to_ds5_mic_vol(pct: u8) -> u8 {
    let clamped = if pct > 100 { 100 } else { pct } as u16;
    ((clamped * 0x64) / 100) as u8
}

/// Resolve the active DualSense BT route tag (`0x93` Speaker vs `0x96` Headset) from user target + jack state.
pub const fn resolve_ds5_bt_destination(
    target: AudioRouteTarget,
    headphones_plugged: bool,
) -> Option<BluetoothAudioDestination> {
    match target {
        AudioRouteTarget::Off => None,
        AudioRouteTarget::ForceSpeaker => Some(BluetoothAudioDestination::DualSenseSpeaker),
        AudioRouteTarget::ForceHeadsetJack => Some(BluetoothAudioDestination::DualSenseHeadset),
        AudioRouteTarget::AutoFollowJack | AudioRouteTarget::UsbSplitBoth => {
            if headphones_plugged {
                Some(BluetoothAudioDestination::DualSenseHeadset)
            } else {
                Some(BluetoothAudioDestination::DualSenseSpeaker)
            }
        }
    }
}

/// Build the canonical 0-based 47-byte DualSense `SetStateData` payload respecting `dirty` flags.
///
/// Exact verified 0-based offsets:
/// - `0`: ValidFlag0, `1`: ValidFlag1, `2`: RumbleRight, `3`: RumbleLeft
/// - `4`: HeadphoneVol, `5`: SpeakerVol, `6`: MicVol, `7`: AudioControl
/// - `8`: MuteLedMode, `9`: PowerSaveControl
/// - `10..=20`: Right Trigger (R2), `21..=31`: Left Trigger (L2)
/// - `32..=35`: HostTimestamp LE, `36`: MotorPowerReduction, `37`: AudioControl2
/// - `38`: ValidFlag2, `39`: HapticLowPassFilter, `41`: LightFadeAnimation
/// - `42`: LightBrightness, `43`: PlayerLeds, `44..=46`: RGB
pub fn build_dualsense_set_state(
    params: &DualSenseOutputParams,
    dirty: DualSenseDirtyFlags,
    out: &mut [u8; DS5_SET_STATE_LEN],
) {
    out.fill(0);
    if !dirty.any() {
        return;
    }

    let mut vf0 = 0u8;
    let mut vf1 = 0u8;
    let mut vf2 = 0u8;

    if dirty.rumble {
        vf0 |= valid_flag0::ENABLE_RUMBLE_EMU | valid_flag0::USE_RUMBLE_NOT_HAPTICS;
        if params.improved_rumble_emu {
            vf2 |= valid_flag2::ENABLE_IMPROVED_RUMBLE_EMU;
        }
        out[2] = params.rumble_right;
        out[3] = params.rumble_left;
    }

    if dirty.haptic_lpf {
        vf1 |= valid_flag1::ALLOW_HAPTIC_LPF;
        out[39] = if params.haptic_lpf { 0x01 } else { 0x00 };
    }

    if dirty.motor_power {
        vf1 |= valid_flag1::ALLOW_MOTOR_POWER;
        let hap_red = params.haptic_power_reduction.min(7);
        let trig_red = params.trigger_power_reduction.min(7);
        out[36] = (hap_red << 4) | trig_red;
    }

    if dirty.triggers {
        vf0 |= valid_flag0::ALLOW_RIGHT_TRIGGER | valid_flag0::ALLOW_LEFT_TRIGGER;
        out[10..21].copy_from_slice(&encode_trigger_effect(params.trigger_right));
        out[21..32].copy_from_slice(&encode_trigger_effect(params.trigger_left));
    }

    if dirty.audio_route || dirty.restore_usb_unmute {
        if params.all_audio_muted {
            vf0 |= valid_flag0::ALLOW_HP_VOLUME | valid_flag0::ALLOW_SPK_VOLUME;
            vf1 |= valid_flag1::ALLOW_AUDIO_MUTE;
            out[4] = 0;
            out[5] = 0;
            out[9] |= 0x10;
        } else if params.transport == ControllerTransport::Usb
            && params.audio_route == AudioRouteTarget::Off
        {
            if dirty.restore_usb_unmute {
                // Restore HP/speaker volumes and unmute hardware DAC when leaving all-audio mute
                // while leaving USB audio routing controls untouched for native Windows/game audio.
                vf0 |= valid_flag0::ALLOW_HP_VOLUME | valid_flag0::ALLOW_SPK_VOLUME;
                vf1 |= valid_flag1::ALLOW_AUDIO_MUTE;
                out[4] = pct_to_ds5_headphone_vol(params.headphone_volume_pct);
                out[5] = pct_to_ds5_speaker_vol(params.speaker_volume_pct);
                out[9] = if params.mic_muted { 0x10 } else { 0x00 };
            }
            // Otherwise NEVER touch the native USB DAC when PulsePad audio routing is Off — preserves
            // Windows USB speaker/headset playback and native game audio (e.g. CoD BOCW).
        } else {
            vf0 |= valid_flag0::ALLOW_HP_VOLUME
                | valid_flag0::ALLOW_SPK_VOLUME
                | valid_flag0::ALLOW_AUDIO_CONTROL;
            vf1 |= valid_flag1::ALLOW_AUDIO_CONTROL2 | valid_flag1::ALLOW_AUDIO_MUTE;

            let (hp_vol, spk_vol) = if params.audio_route == AudioRouteTarget::Off {
                (0u8, 0u8)
            } else {
                (
                    pct_to_ds5_headphone_vol(params.headphone_volume_pct),
                    pct_to_ds5_speaker_vol(params.speaker_volume_pct),
                )
            };
            out[4] = hp_vol;
            out[5] = spk_vol;
            out[6] = 0x00;

            let effective_hp = match params.audio_route {
                AudioRouteTarget::ForceHeadsetJack => true,
                AudioRouteTarget::ForceSpeaker | AudioRouteTarget::Off => false,
                AudioRouteTarget::AutoFollowJack => params.jack_headphones_plugged,
                AudioRouteTarget::UsbSplitBoth => false,
            };

            out[7] = match (params.audio_route, params.audio_contract, effective_hp) {
                (AudioRouteTarget::Off, _, _) => 0x00,
                (AudioRouteTarget::UsbSplitBoth, _, _) => 0x20, // Left -> HP, Right -> Speaker
                (_, DualSenseAudioContract::Ds4WindowsV5, false) => 0x09, // V5 speaker contract
                (_, DualSenseAudioContract::Ds4WindowsV5, true) => 0x00,  // HP L+R
                (_, DualSenseAudioContract::DualSenseClient, false) => 0x30, // Speaker (Right ch)
                (_, DualSenseAudioContract::DualSenseClient, true) => 0x00,  // HP L+R
            };
            out[9] = if params.mic_muted { 0x10 } else { 0x00 };
            out[37] = match params.audio_contract {
                DualSenseAudioContract::DualSenseClient => params.speaker_preamp.min(7),
                DualSenseAudioContract::Ds4WindowsV5 => 0x08 | params.speaker_preamp.min(7),
            };
        }
    }

    if dirty.mic_vol {
        vf0 |= valid_flag0::ALLOW_MIC_VOLUME;
        out[6] = pct_to_ds5_mic_vol(params.mic_volume_pct);
    }

    if dirty.mic_mute {
        vf1 |= valid_flag1::ALLOW_AUDIO_MUTE;
        if params.all_audio_muted {
            vf0 |= valid_flag0::ALLOW_HP_VOLUME | valid_flag0::ALLOW_SPK_VOLUME;
            out[4] = 0;
            out[5] = 0;
            out[9] |= 0x10;
        } else if params.mic_muted {
            out[9] |= 0x10;
        } else {
            out[9] &= !0x10;
        }
    }

    if dirty.mute_led {
        vf1 |= valid_flag1::ALLOW_MUTE_LED;
        out[8] = params.leds.mute_led as u8;
    }

    if dirty.initial_bt_takeover {
        // Required on initial BT connection to stop default blue pulse before custom RGB takes effect.
        vf2 |= valid_flag2::ALLOW_COLOR_FADE_ANIM;
        out[41] = 0x02; // Fade-out default pulse
    }

    if dirty.leds {
        vf1 |= valid_flag1::ALLOW_LED_COLOR | valid_flag1::ALLOW_PLAYER_LEDS;
        vf2 |= valid_flag2::ALLOW_BRIGHTNESS;
        out[42] = params.leds.brightness as u8;
        out[43] = params.leds.player_led_mask & 0x3F;
        out[44] = params.leds.r;
        out[45] = params.leds.g;
        out[46] = params.leds.b;
    }

    out[32..36].copy_from_slice(&params.host_timestamp.to_le_bytes());
    out[0] = vf0;
    out[1] = vf1;
    out[38] = vf2;
}

/// Build a 48-byte DualSense USB Output Report `0x02`.
pub fn build_dualsense_usb_output(
    state: &[u8; DS5_SET_STATE_LEN],
    out: &mut [u8; DS5_USB_OUTPUT_LEN],
) {
    out[0] = 0x02;
    out[1..48].copy_from_slice(state);
}

/// Build a DualSense (`48 B`) or DualSense Edge (`64 B`) USB Output Report `0x02` into `out`,
/// guarding strictly against `out.len() >= 64` for Edge and falling back to `48 B` otherwise.
pub fn build_dualsense_usb_output_slice(
    state: &[u8; DS5_SET_STATE_LEN],
    is_edge: bool,
    out: &mut [u8],
) -> Option<usize> {
    let target_len = if is_edge && out.len() >= DS5_EDGE_USB_OUTPUT_LEN {
        DS5_EDGE_USB_OUTPUT_LEN
    } else if out.len() >= DS5_USB_OUTPUT_LEN {
        DS5_USB_OUTPUT_LEN
    } else {
        return None;
    };
    out[..target_len].fill(0);
    out[0] = 0x02;
    out[1..48].copy_from_slice(state);
    Some(target_len)
}

/// Build a 78-byte DualSense Bluetooth `0x31` output state report.
pub fn build_dualsense_bt_state_report(
    seq: u8,
    state: &[u8; DS5_SET_STATE_LEN],
    out: &mut [u8; DS5_BT_OUTPUT_STATE_LEN],
) {
    out.fill(0);
    out[0] = 0x31;
    out[1] = (seq & 0x0F) << 4;
    out[2] = 0x10;
    out[3..50].copy_from_slice(state);
    let _ = write_bt_output_crc32(out);
}

/// Translate a raw DualSense USB `0x02` output report (`>= 48 B`) from a game / virtual USB bridge
/// into a CRC-signed 78-byte Bluetooth `0x31` state report while masking host audio/mute flags:
/// - Preserves exact 11-byte R2 (`usb_02[11..22]`) and L2 (`usb_02[22..33]`) adaptive trigger blocks
///   and `valid_flag0` bits `0x04`/`0x08`.
/// - Masks `valid_flag0` bits `0xF0` (HP/SPK/MIC volume & AudioControl), plus `0x03`
///   (`ENABLE_RUMBLE_EMU | USE_RUMBLE_NOT_HAPTICS`) whenever `bt_audio_active` is true so classic
///   rumble does not collide with `0x36` voice-coil audio.
/// - Masks `valid_flag1` bits `0x82` (`ALLOW_AUDIO_MUTE | ALLOW_AUDIO_CONTROL2`).
///
/// Returns `Some((rumble_right, rumble_left))` extracted from `usb_02[3..5]` so callers can route
/// game rumble into `0x92` haptics when `bt_audio_active` is true.
pub fn translate_ds5_usb_0x02_to_bt_0x31(
    usb_02: &[u8],
    seq: u8,
    bt_audio_active: bool,
    out: &mut [u8; DS5_BT_OUTPUT_STATE_LEN],
) -> Option<(u8, u8)> {
    if usb_02.len() < DS5_USB_OUTPUT_LEN || usb_02[0] != 0x02 {
        return None;
    }
    let mut state = [0u8; DS5_SET_STATE_LEN];
    state.copy_from_slice(&usb_02[1..48]);
    // Verify exact adaptive trigger alignment: usb_02[11..22] -> state[10..21] (R2), usb_02[22..33] -> state[21..32] (L2)
    debug_assert_eq!(&state[10..21], &usb_02[11..22]);
    debug_assert_eq!(&state[21..32], &usb_02[22..33]);

    let rumble_right = usb_02[3];
    let rumble_left = usb_02[4];

    let mut vf0_mask = valid_flag0::ALLOW_HP_VOLUME
        | valid_flag0::ALLOW_SPK_VOLUME
        | valid_flag0::ALLOW_MIC_VOLUME
        | valid_flag0::ALLOW_AUDIO_CONTROL;
    if bt_audio_active {
        vf0_mask |= valid_flag0::ENABLE_RUMBLE_EMU | valid_flag0::USE_RUMBLE_NOT_HAPTICS;
    }
    state[0] &= !vf0_mask;
    state[1] &= !(valid_flag1::ALLOW_AUDIO_MUTE | valid_flag1::ALLOW_AUDIO_CONTROL2);

    build_dualsense_bt_state_report(seq, &state, out);
    Some((rumble_right, rumble_left))
}

/// Build the 142-byte DualSense Bluetooth `0x32` audio stream prime report.
/// Note: `0x32` prime has fixed `report[1] == 0x10` (no rolling sequence nibble).
pub fn build_dualsense_bt_prime_report(
    state: &[u8; DS5_SET_STATE_LEN],
    out: &mut [u8; DS5_BT_PRIME_LEN],
) {
    out.fill(0);
    out[0] = 0x32;
    out[1] = 0x10;
    out[2] = 0x90;
    out[3] = 0x3F;
    out[4..51].copy_from_slice(state);
    let _ = write_bt_output_crc32(out);
}

#[inline]
const fn contract_buf_fill(contract: DualSenseAudioContract) -> u8 {
    match contract {
        DualSenseAudioContract::DualSenseClient => 0x40,
        DualSenseAudioContract::Ds4WindowsV5 => 0x80,
    }
}

/// Build a 142-byte DualSense Bluetooth `0x32` standalone voice-coil haptics report.
pub fn build_dualsense_bt_haptics_report(
    seq: u8,
    pkt_counter: u8,
    contract: DualSenseAudioContract,
    haptics_pcm: &[u8; DS5_HAPTICS_PAYLOAD_LEN],
    out: &mut [u8; DS5_BT_HAPTICS_LEN],
) {
    out.fill(0);
    out[0] = 0x32;
    out[1] = (seq & 0x0F) << 4;
    out[2] = 0x91;
    out[3] = 0x07;
    out[4] = 0xFE;
    out[5..10].fill(contract_buf_fill(contract));
    out[10] = pkt_counter;
    out[11] = 0x92;
    out[12] = DS5_HAPTICS_PAYLOAD_LEN as u8;
    out[13..77].copy_from_slice(haptics_pcm);
    let _ = write_bt_output_crc32(out);
}

/// Build a 334-byte DualSense Bluetooth `0x35` speaker (`0x93`) or 3.5 mm headset (`0x96`) Opus report.
pub fn build_dualsense_bt_audio_report(
    seq: u8,
    pkt_counter: u8,
    contract: DualSenseAudioContract,
    destination: BluetoothAudioDestination,
    mic_enabled: bool,
    opus_frame: &[u8; DS5_OPUS_PAYLOAD_LEN],
    out: &mut [u8; DS5_BT_SPEAKER_LEN],
) -> bool {
    if !matches!(
        destination,
        BluetoothAudioDestination::DualSenseSpeaker | BluetoothAudioDestination::DualSenseHeadset
    ) {
        return false;
    }
    out.fill(0);
    out[0] = 0x35;
    out[1] = (seq & 0x0F) << 4;
    out[2] = 0x91;
    out[3] = 0x07;
    out[4] = if mic_enabled { 0xFF } else { 0xFE };
    out[5..10].fill(contract_buf_fill(contract));
    out[10] = pkt_counter;
    out[11] = destination as u8;
    out[12] = DS5_OPUS_PAYLOAD_LEN as u8;
    out[13..213].copy_from_slice(opus_frame);
    let _ = write_bt_output_crc32(out);
    true
}

/// Build a 398-byte DualSense Bluetooth `0x36` combined atomic state + haptics + Opus audio report.
///
/// Supports both `DualSenseClient` (`[5..=9]=0x40`) and `Ds4WindowsV5` (`[5..=9]=0x80`) contracts,
/// both `0x93` (Speaker) and `0x96` (3.5 mm Headset), and optional idle Opus omission (`opus_frame: None`).
#[allow(clippy::too_many_arguments)]
pub fn build_dualsense_bt_combined_report(
    seq: u8,
    pkt_counter: u8,
    contract: DualSenseAudioContract,
    destination: BluetoothAudioDestination,
    mic_enabled: bool,
    state: &[u8; DS5_SET_STATE_LEN],
    haptics_pcm: &[u8; DS5_HAPTICS_PAYLOAD_LEN],
    opus_frame: Option<&[u8; DS5_OPUS_PAYLOAD_LEN]>,
    out: &mut [u8; DS5_BT_COMBINED_LEN],
) -> bool {
    if !matches!(
        destination,
        BluetoothAudioDestination::DualSenseSpeaker | BluetoothAudioDestination::DualSenseHeadset
    ) {
        return false;
    }
    out.fill(0);
    out[0] = 0x36;
    out[1] = (seq & 0x0F) << 4;
    out[2] = 0x91;
    out[3] = 0x07;
    out[4] = if mic_enabled { 0xFF } else { 0xFE };
    out[5..10].fill(contract_buf_fill(contract));
    out[10] = pkt_counter;

    // TLV 0x90: 63-byte state sub-block (47B SetStateData + 16B zero tail)
    out[11] = 0x90;
    out[12] = 0x3F;
    out[13..60].copy_from_slice(state);

    // TLV 0x92: 64-byte voice-coil haptics (32 stereo s8 frames)
    out[76] = 0x92;
    out[77] = DS5_HAPTICS_PAYLOAD_LEN as u8;
    out[78..142].copy_from_slice(haptics_pcm);

    // TLV 0x93 (Speaker) / 0x96 (Headset): 200-byte Opus frame (or 0 length if haptics-only)
    out[142] = destination as u8;
    if let Some(opus) = opus_frame {
        out[143] = DS5_OPUS_PAYLOAD_LEN as u8;
        out[144..344].copy_from_slice(opus);
    } else {
        out[143] = 0x00;
    }

    let _ = write_bt_output_crc32(out);
    debug_assert!(validate_bt_output_crc32(out));
    true
}

/// Re-stamp the rolling 4-bit sequence nibble and refresh CRC-32 immediately inside the serialized writer.
/// Enforces exact logical report lengths so a 547 B HIDCLASS-padded buffer can never have its CRC misplaced.
pub fn restamp_dualsense_bt_sequence(logical_report: &mut [u8], seq: u8) -> bool {
    let valid = match (logical_report.first().copied(), logical_report.len()) {
        (Some(0x31), DS5_BT_OUTPUT_STATE_LEN) => true,
        (Some(0x32), DS5_BT_HAPTICS_LEN) => logical_report[2] == 0x91, // haptics only (0x32 prime stays 0x10!)
        (Some(0x35), DS5_BT_SPEAKER_LEN) => true,
        (Some(0x36), DS5_BT_COMBINED_LEN) => true,
        _ => false,
    };
    if !valid {
        return false;
    }
    logical_report[1] = (seq & 0x0F) << 4;
    write_bt_output_crc32(logical_report).is_ok()
}
