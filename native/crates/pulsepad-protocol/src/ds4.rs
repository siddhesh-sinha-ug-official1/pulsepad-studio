//! Clean-room DualShock 4 (v1 `0x05C4`, v2 `0x09CC`, Sony Dongle `0x0BA0`) USB & Bluetooth
//! HID input parsers, microphone SBC/mSBC demuxer, and output/audio report builders.

use crate::crc::{validate_bt_input_crc32, validate_bt_output_crc32, write_bt_output_crc32};
use pulsepad_core::{
    BluetoothAudioDestination, ControllerGeneration, ControllerInputState, ControllerModel,
    ControllerTransport, LedConfig, ReportCompleteness, TouchContact, buttons, jack_flags,
};
use thiserror::Error;

pub const DS4_USB_INPUT_LEN: usize = 64;
pub const DS4_USB_OUTPUT_LEN: usize = 32;
pub const DS4_BT_AUDIO_CONTROL_LEN: usize = 78;
pub const DS4_BT_AUDIO_1FRAME_LEN: usize = 142;
pub const DS4_BT_AUDIO_2FRAME_LEN: usize = 270;
pub const DS4_BT_AUDIO_4FRAME_LEN: usize = 462;
pub const DS4_SBC_FRAME_LEN: usize = 109;
pub const DS4_MSBC_FRAME_LEN: usize = 57;
pub const DS4_MAX_AUDIO_VOLUME: u8 = 0x4F;
pub const DS4_MAX_MIC_VOLUME: u8 = 0x40;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Ds4ParseError {
    #[error("empty report")]
    Empty,
    #[error("unsupported transport")]
    UnsupportedTransport,
    #[error("unexpected report ID 0x{0:02X}")]
    WrongReportId(u8),
    #[error("wrong report length {actual}, expected {expected}")]
    WrongLength { actual: usize, expected: usize },
    #[error("Bluetooth report lacks HID state bit (0x80)")]
    NoHidState,
    #[error("Bluetooth CRC-32 mismatch")]
    BadCrc,
    #[error("reserved D-pad nibble {0}")]
    ReservedDpad(u8),
    #[error("DS4 wireless USB dongle reports controller disconnected")]
    DongleDisconnected,
}

/// Expected logical Bluetooth report length by Report ID (`0x11..=0x19`).
pub const fn ds4_bt_report_len(report_id: u8) -> usize {
    match report_id {
        0x11 => 78,
        0x12 => 142,
        0x13 => 206,
        0x14 => 270,
        0x15 => 334,
        0x16 => 398,
        0x17 => 462,
        0x18 => 526,
        0x19 => 547,
        _ => 0,
    }
}

/// Strictly parse a DS4 USB (`0x01`, 64 B) or Bluetooth (`0x11..=0x19`, CRC-checked) input report.
/// Supports basic Bluetooth `0x01` (10 B) fallback if extended mode has not yet been woken.
pub fn parse_ds4_input(
    report: &[u8],
    model: ControllerModel,
    transport: ControllerTransport,
    generation: ControllerGeneration,
) -> Result<ControllerInputState, Ds4ParseError> {
    if report.is_empty() {
        return Err(Ds4ParseError::Empty);
    }

    match transport {
        ControllerTransport::Usb => {
            if report[0] != 0x01 {
                return Err(Ds4ParseError::WrongReportId(report[0]));
            }
            if report.len() < DS4_USB_INPUT_LEN {
                return Err(Ds4ParseError::WrongLength {
                    actual: report.len(),
                    expected: DS4_USB_INPUT_LEN,
                });
            }
            parse_ds4_body(
                &report[..DS4_USB_INPUT_LEN],
                0,
                DS4_USB_INPUT_LEN,
                model,
                transport,
                generation,
            )
        }
        ControllerTransport::Bluetooth => {
            if report[0] == 0x01 {
                if report.len() < 10 {
                    return Err(Ds4ParseError::WrongLength {
                        actual: report.len(),
                        expected: 10,
                    });
                }
                return parse_ds4_basic_bt(report, model, generation);
            }
            let expected = ds4_bt_report_len(report[0]);
            if expected == 0 {
                return Err(Ds4ParseError::WrongReportId(report[0]));
            }
            if report.len() < expected {
                return Err(Ds4ParseError::WrongLength {
                    actual: report.len(),
                    expected,
                });
            }
            let logical = &report[..expected];
            // Validate 0xA1 CRC-32 BEFORE checking header flags so corrupted frames never masquerade as NoHidState.
            if !validate_bt_input_crc32(logical) {
                return Err(Ds4ParseError::BadCrc);
            }
            if (logical[1] & 0x80) == 0 {
                return Err(Ds4ParseError::NoHidState);
            }
            // Payload stops before the 4-byte trailing CRC-32 (and 74 B HID body ceiling).
            let payload_end = (expected - 4).min(74);
            parse_ds4_body(logical, 2, payload_end, model, transport, generation)
        }
        ControllerTransport::Unknown => Err(Ds4ParseError::UnsupportedTransport),
    }
}

fn parse_ds4_basic_bt(
    report: &[u8],
    model: ControllerModel,
    generation: ControllerGeneration,
) -> Result<ControllerInputState, Ds4ParseError> {
    let dpad_nibble = report[5] & 0x0F;
    if dpad_nibble > 8 {
        return Err(Ds4ParseError::ReservedDpad(dpad_nibble));
    }
    let mut btn = decode_dpad(dpad_nibble) | decode_faces(report[5]) | decode_upper(report[6]);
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

fn parse_ds4_body(
    report: &[u8],
    o: usize,
    payload_end: usize,
    model: ControllerModel,
    transport: ControllerTransport,
    generation: ControllerGeneration,
) -> Result<ControllerInputState, Ds4ParseError> {
    // Sony DS4 Wireless USB Dongle (`0x0BA0`) sets bit 2 (0x04) of status1 (`o + 31`) when the
    // paired controller is powered off / out of range. Gate strictly on `DualShock4Dongle`!
    if model == ControllerModel::DualShock4Dongle && (report[o + 31] & 0x04) != 0 {
        return Err(Ds4ParseError::DongleDisconnected);
    }

    let dpad_nibble = report[o + 5] & 0x0F;
    if dpad_nibble > 8 {
        return Err(Ds4ParseError::ReservedDpad(dpad_nibble));
    }
    let mut btn =
        decode_dpad(dpad_nibble) | decode_faces(report[o + 5]) | decode_upper(report[o + 6]);
    if (report[o + 7] & 0x01) != 0 {
        btn |= buttons::PS;
    }
    if (report[o + 7] & 0x02) != 0 {
        btn |= buttons::TOUCHPAD_CLICK;
    }

    let read_i16 = |idx: usize| i16::from_le_bytes([report[idx], report[idx + 1]]);
    let sensor_ts = u16::from_le_bytes([report[o + 10], report[o + 11]]) as u32;
    let temp = report[o + 12] as i8;
    let gyro = [read_i16(o + 13), read_i16(o + 15), read_i16(o + 17)];
    let accel = [read_i16(o + 19), read_i16(o + 21), read_i16(o + 23)];

    // Verified DS4 status byte at `o + 30` (USB byte 30, BT byte 32):
    //   bits 0..=3 (0x0F): battery level
    //   bit 4 (0x10): USB cable / charging
    //   bit 5 (0x20): 3.5 mm Headphones plugged
    //   bit 6 (0x40): 3.5 mm Microphone plugged
    //   bit 7 (0x80): EXT port connected
    let status0 = report[o + 30];
    let cable = (status0 & 0x10) != 0;
    let level = (status0 & 0x0F) as u16;
    let battery_percent = if cable {
        ((level * 100) / 10).min(100) as u8
    } else {
        ((level * 100) / 8).min(100) as u8
    };
    let charging_state = if cable {
        if level >= 10 { 2 } else { 1 }
    } else {
        0
    };

    let mut jflags = 0u8;
    if cable {
        jflags |= jack_flags::USB_CABLE_POWER;
    }
    if (status0 & 0x20) != 0 {
        jflags |= jack_flags::HEADPHONES_PLUGGED;
    }
    if (status0 & 0x40) != 0 {
        jflags |= jack_flags::EXTERNAL_MIC_PLUGGED;
    }
    if (status0 & 0x80) != 0 {
        jflags |= jack_flags::EXT_PORT_CONNECTED;
    }

    // Clamp coalesced touch packet count strictly inside `payload_end` before reading `num_touch - 1`.
    let max_touch_pkts = payload_end.saturating_sub(o + 34) / 9;
    let num_touch = (report[o + 33] as usize).min(max_touch_pkts);
    let touches = if num_touch > 0 {
        let pkt_base = o + 34 + (num_touch - 1) * 9;
        [
            decode_touch(&report[pkt_base + 1..pkt_base + 5], 942),
            decode_touch(&report[pkt_base + 5..pkt_base + 9], 942),
        ]
    } else {
        [TouchContact::default(); 2]
    };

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
        l2: report[o + 8],
        r2: report[o + 9],
        gyro,
        accel,
        sensor_timestamp: sensor_ts,
        temperature_raw: temp,
        battery_percent,
        charging_state,
        jack_status: jflags,
        trigger_status_l: 0,
        trigger_status_r: 0,
        touches,
    })
}

/// Extracted DS4 Bluetooth microphone frame (either 57-byte mSBC `0xAD 0x00 0x00` or SBC `0x9C`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ds4MicFrame {
    pub sequence: u16,
    pub is_msbc: bool,
    pub payload: Vec<u8>,
}

/// Extract SBC/mSBC microphone frames from a CRC-validated DS4 BT input report (`0x11..=0x19`).
pub fn extract_ds4_bt_mic_frames(report: &[u8]) -> Vec<Ds4MicFrame> {
    if report.is_empty() {
        return Vec::new();
    }
    let expected = ds4_bt_report_len(report[0]);
    if expected == 0 || report.len() < expected {
        return Vec::new();
    }
    let logical = &report[..expected];
    if (logical[2] & 0x80) == 0 || !validate_bt_input_crc32(logical) {
        return Vec::new();
    }

    let crc_off = expected - 4;
    let is_mic_target = |b: u8| b == 0x01 || b == 0x03;

    // Require `(logical[1] & 0x80) != 0` strictly for audio payload at offset 78 (target byte 80).
    let audio_off = if (logical[1] & 0x80) != 0 {
        if 80 < crc_off && is_mic_target(logical[80]) {
            Some(78)
        } else {
            None
        }
    } else if 5 < crc_off && is_mic_target(logical[5]) {
        Some(3)
    } else {
        None
    };

    let Some(audio_off) = audio_off else {
        return Vec::new();
    };
    if audio_off + 3 > crc_off {
        return Vec::new();
    }

    let first_seq = u16::from_le_bytes([logical[audio_off], logical[audio_off + 1]]);
    let mut frames = Vec::new();
    let mut scan = audio_off + 3;
    while scan + 3 <= crc_off && frames.len() < 32 {
        // Strict mSBC 3-byte sync header (`0xAD 0x00 0x00`) prevents false syncs on random payload bytes.
        let is_msbc =
            logical[scan] == 0xAD && logical[scan + 1] == 0x00 && logical[scan + 2] == 0x00;
        let frame_len = if is_msbc {
            DS4_MSBC_FRAME_LEN
        } else {
            sbc_frame_length(logical, scan, crc_off)
        };
        if frame_len == 0 {
            scan += 1;
            continue;
        }
        if scan + frame_len > crc_off {
            break;
        }
        frames.push(Ds4MicFrame {
            sequence: first_seq.wrapping_add(frames.len() as u16),
            is_msbc,
            payload: logical[scan..scan + frame_len].to_vec(),
        });
        scan += frame_len;
    }
    frames
}

fn sbc_frame_length(buf: &[u8], off: usize, limit: usize) -> usize {
    if off + 4 > limit || buf[off] != 0x9C {
        return 0;
    }
    let header = buf[off + 1];
    let blocks = ((((header >> 4) & 3) + 1) * 4) as usize;
    let mode = (header >> 2) & 3;
    let subbands = if (header & 1) == 0 { 4usize } else { 8usize };
    let channels = if mode == 0 { 1usize } else { 2usize };
    let bitpool = buf[off + 2] as usize;
    let max_bp = if mode <= 1 {
        16 * subbands
    } else {
        32 * subbands
    };
    if bitpool < 2 || bitpool > max_bp {
        return 0;
    }
    let audio_bits = if mode <= 1 {
        blocks * channels * bitpool
    } else {
        blocks * bitpool + if mode == 3 { subbands } else { 0 }
    };
    let len = 4 + (4 * subbands * channels).div_ceil(8) + audio_bits.div_ceil(8);
    if (8..=256).contains(&len) { len } else { 0 }
}

/// Authoritative DS4 Bluetooth audio overlay preserved across every `0x11` control/rumble write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ds4AudioOverlay {
    pub speaker_enabled: bool,
    pub mic_enabled: bool,
    pub headphone_vol_l: u8,
    pub headphone_vol_r: u8,
    pub mic_vol: u8,
    pub speaker_vol: u8,
    /// BT poll interval in ms; clamped to `4..=16` while audio is active (never 0!).
    pub poll_interval_ms: u8,
}

impl Ds4AudioOverlay {
    /// Map 0..=100% UI slider cleanly onto DS4 hardware `0x00..=0x4F` ceiling.
    pub const fn pct_to_ds4_vol(pct: u8) -> u8 {
        let clamped = if pct > 100 { 100 } else { pct } as u16;
        ((clamped * DS4_MAX_AUDIO_VOLUME as u16) / 100) as u8
    }

    pub const fn safe_poll_interval(self) -> u8 {
        if self.speaker_enabled || self.mic_enabled {
            if self.poll_interval_ms < 4 {
                4
            } else if self.poll_interval_ms > 16 {
                16
            } else {
                self.poll_interval_ms
            }
        } else if self.poll_interval_ms > 16 {
            16
        } else {
            self.poll_interval_ms
        }
    }
}

/// Per-field dirty mask for DS4 USB `0x05` and BT `0x11` output reports so rumble updates
/// never reset LED blink timers or accidentally zero the user's 3.5 mm headset microphone (`0x40`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ds4DirtyFlags {
    pub rumble: bool,
    pub leds: bool,
    pub flash: bool,
    /// Headphone L/R (`0x10 | 0x20`) + Speaker (`0x80`) output volumes (never touches mic `0x40`).
    pub audio_output_vol: bool,
    /// Microphone volume (`0x40`) — leave `false` unless explicitly muting or setting DS4 mic gain.
    pub mic_vol: bool,
}

impl Ds4DirtyFlags {
    pub const fn all_no_mic() -> Self {
        Self {
            rumble: true,
            leds: true,
            flash: true,
            audio_output_vol: true,
            mic_vol: false,
        }
    }

    pub const fn rumble_only() -> Self {
        Self {
            rumble: true,
            leds: false,
            flash: false,
            audio_output_vol: false,
            mic_vol: false,
        }
    }

    pub const fn valid_byte(self) -> u8 {
        let mut v = 0u8;
        if self.rumble {
            v |= 0x01;
        }
        if self.leds {
            v |= 0x02;
        }
        if self.flash {
            v |= 0x04;
        }
        if self.audio_output_vol {
            v |= 0xB0; // 0x10 HP L | 0x20 HP R | 0x80 Speaker
        }
        if self.mic_vol {
            v |= 0x40;
        }
        v
    }
}

/// Build a 32-byte DS4 USB Output Report `0x05` with explicit dirty-bit masking (never forces
/// `0x40` mic-mute or resets active LED flash timers during ERM rumble updates).
pub fn build_ds4_usb_output_dirty(
    rumble_right: u8,
    rumble_left: u8,
    leds: LedConfig,
    audio: Option<Ds4AudioOverlay>,
    dirty: Ds4DirtyFlags,
    out: &mut [u8; DS4_USB_OUTPUT_LEN],
) {
    out.fill(0);
    out[0] = 0x05;
    let mut effective_dirty = dirty;
    if audio.is_none() {
        effective_dirty.audio_output_vol = false;
        effective_dirty.mic_vol = false;
    }
    out[1] = effective_dirty.valid_byte();
    out[4] = rumble_right;
    out[5] = rumble_left;
    out[6] = leds.r;
    out[7] = leds.g;
    out[8] = leds.b;
    out[9] = leds.ds4_flash_on;
    out[10] = leds.ds4_flash_off;
    if let Some(a) = audio {
        if effective_dirty.audio_output_vol && a.speaker_enabled {
            out[19] = a.headphone_vol_l.min(DS4_MAX_AUDIO_VOLUME);
            out[20] = a.headphone_vol_r.min(DS4_MAX_AUDIO_VOLUME);
            out[22] = a.speaker_vol.min(DS4_MAX_AUDIO_VOLUME);
        }
        if effective_dirty.mic_vol && a.mic_enabled {
            out[21] = a.mic_vol.min(DS4_MAX_MIC_VOLUME);
        }
    }
}

/// Build a 32-byte DS4 USB Output Report `0x05` (supports DS4 v2 & Sony Dongle UAC volume routing
/// without touching bit `0x40` mic volume unless `mic_enabled` is explicitly set).
pub fn build_ds4_usb_output(
    rumble_right: u8,
    rumble_left: u8,
    leds: LedConfig,
    audio: Option<Ds4AudioOverlay>,
    out: &mut [u8; DS4_USB_OUTPUT_LEN],
) {
    let dirty = Ds4DirtyFlags {
        rumble: true,
        leds: true,
        flash: true,
        audio_output_vol: audio.is_some(),
        mic_vol: audio.is_some_and(|a| a.mic_enabled),
    };
    build_ds4_usb_output_dirty(rumble_right, rumble_left, leds, audio, dirty, out);
}

/// Build a 78-byte DS4 Bluetooth `0x11` control/arm/rumble/LED report with explicit dirty-bit masking.
///
/// Enforces:
/// - `report[1] = 0xC0 | safe_poll_interval` (minimum 4 ms floor while audio armed!)
/// - `report[2]` = `0xA1` (full-duplex), `0xA0` (output-only), or `0x00` (disarmed) — NEVER `0xA2`!
/// - `report[3]` = `dirty.valid_byte()` (e.g. `0x01` for rumble-only updates during BT audio streaming).
/// - `report[6]` = Right/Fast rumble, `report[7]` = Left/Slow rumble (verified R/L order).
pub fn build_ds4_bt_control_report_dirty(
    rumble_right: u8,
    rumble_left: u8,
    leds: LedConfig,
    audio: Ds4AudioOverlay,
    dirty: Ds4DirtyFlags,
    out: &mut [u8; DS4_BT_AUDIO_CONTROL_LEN],
) {
    out.fill(0);
    let poll = audio.safe_poll_interval();
    out[0] = 0x11;
    out[1] = 0xC0 | poll;
    out[2] = if audio.mic_enabled {
        0xA1
    } else if audio.speaker_enabled {
        0xA0
    } else {
        0x00
    };
    out[3] = dirty.valid_byte();
    out[6] = rumble_right;
    out[7] = rumble_left;
    out[8] = leds.r;
    out[9] = leds.g;
    out[10] = leds.b;
    out[11] = leds.ds4_flash_on;
    out[12] = leds.ds4_flash_off;
    if dirty.audio_output_vol && audio.speaker_enabled {
        out[21] = audio.headphone_vol_l.min(DS4_MAX_AUDIO_VOLUME);
        out[22] = audio.headphone_vol_r.min(DS4_MAX_AUDIO_VOLUME);
        out[24] = audio.speaker_vol.min(DS4_MAX_AUDIO_VOLUME);
    }
    if dirty.mic_vol && audio.mic_enabled {
        out[23] = audio.mic_vol.min(DS4_MAX_MIC_VOLUME);
    }
    let _ = write_bt_output_crc32(out);
}

/// Build a full 78-byte DS4 Bluetooth `0x11` control/arm/rumble/LED report with authoritative audio overlay.
pub fn build_ds4_bt_control_report(
    rumble_right: u8,
    rumble_left: u8,
    leds: LedConfig,
    audio: Ds4AudioOverlay,
    out: &mut [u8; DS4_BT_AUDIO_CONTROL_LEN],
) {
    let dirty = Ds4DirtyFlags {
        rumble: true,
        leds: true,
        flash: true,
        audio_output_vol: true,
        mic_vol: audio.mic_enabled,
    };
    build_ds4_bt_control_report_dirty(rumble_right, rumble_left, leds, audio, dirty, out);
}

/// Build a DS4 Bluetooth SBC audio report:
/// - `frame_count == 1` -> `0x12` (142 B)
/// - `frame_count == 2` -> `0x14` (270 B)
/// - `frame_count == 4` -> `0x17` (462 B, optimal steady 16 ms cadence)
///
/// Validates sync byte `0x9C` on every 109-byte SBC frame, preserves `interval_ms.clamp(4, 16)`,
/// writes destination byte `0x02` (Speaker) or `0x24` (3.5 mm Jack), and computes CRC-32 (`0xA2`).
pub fn build_ds4_bt_sbc_report(
    sbc_frames: &[u8],
    frame_count: usize,
    frame_number: u16,
    poll_interval_ms: u8,
    destination: BluetoothAudioDestination,
    mic_enabled: bool,
    out: &mut [u8],
) -> Option<usize> {
    let (report_id, report_len) = match frame_count {
        1 => (0x12u8, DS4_BT_AUDIO_1FRAME_LEN),
        2 => (0x14u8, DS4_BT_AUDIO_2FRAME_LEN),
        4 => (0x17u8, DS4_BT_AUDIO_4FRAME_LEN),
        _ => return None,
    };
    if !matches!(
        destination,
        BluetoothAudioDestination::DualShock4Speaker | BluetoothAudioDestination::DualShock4Headset
    ) {
        return None;
    }
    if sbc_frames.len() != frame_count * DS4_SBC_FRAME_LEN || out.len() < report_len {
        return None;
    }
    for i in 0..frame_count {
        if sbc_frames[i * DS4_SBC_FRAME_LEN] != 0x9C {
            return None;
        }
    }

    let logical = &mut out[..report_len];
    logical.fill(0);
    logical[0] = report_id;
    logical[1] = 0x40 | poll_interval_ms.clamp(4, 16);
    logical[2] = if mic_enabled { 0xA1 } else { 0xA0 };
    logical[3] = (frame_number & 0xFF) as u8;
    logical[4] = (frame_number >> 8) as u8;
    logical[5] = destination as u8;
    logical[6..6 + sbc_frames.len()].copy_from_slice(sbc_frames);
    write_bt_output_crc32(logical).ok()?;
    debug_assert!(validate_bt_output_crc32(logical));
    Some(report_len)
}

pub(crate) fn decode_dpad(nibble: u8) -> u32 {
    match nibble {
        0 => buttons::DPAD_UP,
        1 => buttons::DPAD_UP | buttons::DPAD_RIGHT,
        2 => buttons::DPAD_RIGHT,
        3 => buttons::DPAD_DOWN | buttons::DPAD_RIGHT,
        4 => buttons::DPAD_DOWN,
        5 => buttons::DPAD_DOWN | buttons::DPAD_LEFT,
        6 => buttons::DPAD_LEFT,
        7 => buttons::DPAD_UP | buttons::DPAD_LEFT,
        _ => 0,
    }
}

pub(crate) fn decode_faces(byte: u8) -> u32 {
    let mut b = 0u32;
    if (byte & 0x10) != 0 {
        b |= buttons::SQUARE;
    }
    if (byte & 0x20) != 0 {
        b |= buttons::CROSS;
    }
    if (byte & 0x40) != 0 {
        b |= buttons::CIRCLE;
    }
    if (byte & 0x80) != 0 {
        b |= buttons::TRIANGLE;
    }
    b
}

pub(crate) fn decode_upper(byte: u8) -> u32 {
    let mut b = 0u32;
    if (byte & 0x01) != 0 {
        b |= buttons::L1;
    }
    if (byte & 0x02) != 0 {
        b |= buttons::R1;
    }
    if (byte & 0x04) != 0 {
        b |= buttons::L2_DIGITAL;
    }
    if (byte & 0x08) != 0 {
        b |= buttons::R2_DIGITAL;
    }
    if (byte & 0x10) != 0 {
        b |= buttons::SHARE_CREATE;
    }
    if (byte & 0x20) != 0 {
        b |= buttons::OPTIONS;
    }
    if (byte & 0x40) != 0 {
        b |= buttons::L3;
    }
    if (byte & 0x80) != 0 {
        b |= buttons::R3;
    }
    b
}

pub(crate) fn decode_touch(bytes: &[u8], max_y: u16) -> TouchContact {
    let active = (bytes[0] & 0x80) == 0;
    let tracking_id = bytes[0] & 0x7F;
    let x = ((bytes[1] as u16) | (((bytes[2] & 0x0F) as u16) << 8)).min(1919);
    let y = ((((bytes[2] & 0xF0) >> 4) as u16) | ((bytes[3] as u16) << 4)).min(max_y);
    TouchContact {
        active,
        tracking_id,
        x,
        y,
    }
}
