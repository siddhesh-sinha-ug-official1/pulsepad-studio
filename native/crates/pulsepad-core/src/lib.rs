//! Pure, zero-I/O domain types, generation fences, and configuration models
//! for PulsePad Studio (DualShock 4, DualSense / Edge, and physical Xbox controllers).

pub mod profile;
pub use profile::*;

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

/// Sony Interactive Entertainment USB / Bluetooth Vendor ID.
pub const SONY_VID: u16 = 0x054C;
/// Microsoft Corporation USB / Bluetooth Vendor ID (Xbox controllers).
pub const MICROSOFT_VID: u16 = 0x045E;

/// DualShock 4 v1 (CUH-ZCT1) Product ID.
pub const PID_DS4_V1: u16 = 0x05C4;
/// DualShock 4 v2 (CUH-ZCT2) Product ID.
pub const PID_DS4_V2: u16 = 0x09CC;
/// Sony DualShock 4 USB Wireless Adaptor (CUH-ZWA1) Product ID.
pub const PID_DS4_DONGLE: u16 = 0x0BA0;
/// DualSense (CFI-ZCT1W) Product ID.
pub const PID_DUALSENSE: u16 = 0x0CE6;
/// DualSense Edge (CFI-ZCP1) Product ID.
pub const PID_DUALSENSE_EDGE: u16 = 0x0DF2;

/// Physical Microsoft Xbox controller Product IDs (USB / Bluetooth / BLE / Adapter).
pub const PID_XBOX_360_WIRED: u16 = 0x028E;
pub const PID_XBOX_ONE_ORIG: u16 = 0x02D1;
pub const PID_XBOX_ONE_2015: u16 = 0x02DD;
pub const PID_XBOX_ONE_BT_ORIG: u16 = 0x02E0;
pub const PID_XBOX_ELITE_V1: u16 = 0x02E3;
/// Official Microsoft Xbox Wireless Adapter for Windows (v1 & v2).
pub const PID_XBOX_WIRELESS_ADAPTER_V1: u16 = 0x02E6;
pub const PID_XBOX_ONE_S_USB: u16 = 0x02EA;
pub const PID_XBOX_ONE_S_BT: u16 = 0x02FD;
pub const PID_XBOX_WIRELESS_ADAPTER_V2: u16 = 0x02FE;
pub const PID_XBOX_ELITE_V2_USB: u16 = 0x0B00;
pub const PID_XBOX_ELITE_V2_BT: u16 = 0x0B05;
pub const PID_XBOX_SERIES_USB: u16 = 0x0B12;
pub const PID_XBOX_SERIES_BT: u16 = 0x0B13;
pub const PID_XBOX_ONE_BT_BLE: u16 = 0x0B20;
pub const PID_XBOX_ELITE_V2_BLE: u16 = 0x0B22;

/// Monotonic connection generation generator. Every physical attach increments this value;
/// stale writes or callbacks carrying retired generations are rejected cleanly.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Generation token fencing a single physical controller session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ControllerGeneration(pub u64);

impl ControllerGeneration {
    /// Allocate a brand-new unique positive generation ID.
    pub fn next() -> Self {
        Self(NEXT_GENERATION.fetch_add(1, Ordering::Relaxed))
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Supported physical controller families (ABI v4 discriminants).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ControllerModel {
    Unknown = 0,
    DualShock4V1 = 1,
    DualShock4V2 = 2,
    DualShock4Dongle = 3,
    DualSense = 4,
    DualSenseEdge = 5,
    XboxOne = 6,
    XboxSeries = 7,
    Xbox360 = 8,
}

impl ControllerModel {
    pub const fn from_vid_pid(vid: u16, pid: u16) -> Self {
        if vid == SONY_VID {
            return match pid {
                PID_DS4_V1 => Self::DualShock4V1,
                PID_DS4_V2 => Self::DualShock4V2,
                PID_DS4_DONGLE => Self::DualShock4Dongle,
                PID_DUALSENSE => Self::DualSense,
                PID_DUALSENSE_EDGE => Self::DualSenseEdge,
                _ => Self::Unknown,
            };
        }
        if vid == MICROSOFT_VID {
            return match pid {
                PID_XBOX_360_WIRED => Self::Xbox360,
                PID_XBOX_ONE_ORIG
                | PID_XBOX_ONE_2015
                | PID_XBOX_ONE_BT_ORIG
                | PID_XBOX_ELITE_V1
                | PID_XBOX_WIRELESS_ADAPTER_V1
                | PID_XBOX_ONE_S_USB
                | PID_XBOX_ONE_S_BT
                | PID_XBOX_WIRELESS_ADAPTER_V2
                | PID_XBOX_ELITE_V2_USB
                | PID_XBOX_ELITE_V2_BT
                | PID_XBOX_ONE_BT_BLE
                | PID_XBOX_ELITE_V2_BLE => Self::XboxOne,
                PID_XBOX_SERIES_USB | PID_XBOX_SERIES_BT => Self::XboxSeries,
                _ => Self::Unknown,
            };
        }
        Self::Unknown
    }

    pub const fn is_ds4(self) -> bool {
        matches!(
            self,
            Self::DualShock4V1 | Self::DualShock4V2 | Self::DualShock4Dongle
        )
    }

    pub const fn is_dualsense(self) -> bool {
        matches!(self, Self::DualSense | Self::DualSenseEdge)
    }

    pub const fn is_sony(self) -> bool {
        self.is_ds4() || self.is_dualsense()
    }

    pub const fn is_xbox(self) -> bool {
        matches!(self, Self::XboxOne | Self::XboxSeries | Self::Xbox360)
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown Controller",
            Self::DualShock4V1 => "DualShock 4 (v1)",
            Self::DualShock4V2 => "DualShock 4 (v2)",
            Self::DualShock4Dongle => "DualShock 4 (Sony Dongle)",
            Self::DualSense => "DualSense Wireless Controller",
            Self::DualSenseEdge => "DualSense Edge",
            Self::XboxOne => "Xbox One Wireless Controller",
            Self::XboxSeries => "Xbox Series X|S Controller",
            Self::Xbox360 => "Xbox 360 Controller",
        }
    }

    /// Touchpad horizontal maximum coordinate (inclusive), or `0` when no touchpad exists.
    pub const fn touchpad_max_x(self) -> u16 {
        if self.is_sony() { 1919 } else { 0 }
    }

    /// Touchpad vertical maximum coordinate (inclusive): 942 for DS4, 1079 for DualSense, 0 otherwise.
    pub const fn touchpad_max_y(self) -> u16 {
        if self.is_ds4() {
            942
        } else if self.is_dualsense() {
            1079
        } else {
            0
        }
    }
}

/// Physical connection transport.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ControllerTransport {
    Unknown = 0,
    Usb = 1,
    Bluetooth = 2,
}

/// Indicates whether a Bluetooth controller has been switched to full extended reports.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReportCompleteness {
    Basic = 0,
    Full = 1,
}

/// Per-slot live audio & output-bus status error code exposed in ABI v4 (`audio_error_code`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioErrorCode {
    #[default]
    Ok = 0,
    EndpointLost = 1,
    TargetPidExited = 2,
    InitFailed = 3,
    HidWriteError = 4,
    FeedbackLoopBlocked = 5,
    /// Bluetooth radio stream slot budget reached (reserved ABI v4 error code).
    BtRadioBudgetFull = 6,
    /// Windows XInput bus full (all 4 OS XInput lanes X1..X4 are already occupied).
    XInputBusFull = 7,
}

impl AudioErrorCode {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::EndpointLost,
            2 => Self::TargetPidExited,
            3 => Self::InitFailed,
            4 => Self::HidWriteError,
            5 => Self::FeedbackLoopBlocked,
            6 => Self::BtRadioBudgetFull,
            7 => Self::XInputBusFull,
            _ => Self::Ok,
        }
    }
}

/// Audio routing target selected by the user.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioRouteTarget {
    #[default]
    Off = 0,
    AutoFollowJack = 1,
    ForceSpeaker = 2,
    ForceHeadsetJack = 3,
    /// DualSense USB split (`0x20`: Left -> Headphones, Right -> Speaker) or DS4 v2 USB dual volume.
    UsbSplitBoth = 4,
}

impl AudioRouteTarget {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::AutoFollowJack,
            2 => Self::ForceSpeaker,
            3 => Self::ForceHeadsetJack,
            4 => Self::UsbSplitBoth,
            _ => Self::Off,
        }
    }
}

/// Wire destination tag used by Bluetooth audio reports.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BluetoothAudioDestination {
    DualShock4Speaker = 0x02,
    DualShock4Headset = 0x24,
    DualSenseSpeaker = 0x93,
    DualSenseHeadset = 0x96,
}

/// DualSense BT 0x36 cadence synchronization mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DualSenseCadenceMode {
    /// Exact 10.6667 ms cadence: 512 host frames @ 48 kHz -> 480 Opus samples + 32 haptic frames (1:16).
    #[default]
    Cadence10667Us = 0,
    /// Bresenham 15:16 cadence at 10.000 ms master Opus clock: 15x `0x36` + 1x `0x35` per 160 ms.
    Bresenham15Of16 = 1,
    /// 1:15 decimation (3,200 Hz lockstep) at 10.000 ms if firmware clocks `0x92` at 3.2 kHz.
    Lockstep3200Hz = 2,
}

/// DualSense BT audio-control parameter profile.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DualSenseAudioContract {
    /// DualSenseClient profile: AudioControl `0x30` (Spk) / `0x00` (HP), AudioControl2 `0x02`, `0x36[5..9]=0x40`.
    #[default]
    DualSenseClient = 0,
    /// DS4Windows-hbashton V5 profile: AudioControl `0x09` (Spk) / `0x00` (HP), AudioControl2 `0x0A`, `0x36[5..9]=0x80`.
    Ds4WindowsV5 = 1,
}

/// Policy for blending Audio-to-Haptics bass DSP with game-authored haptics.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HapticsMixPolicy {
    Off = 0,
    #[default]
    MixPreserveNative = 1,
    ReplaceWithBassDsp = 2,
}

/// DualSense physical mute button behavior.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MuteButtonBehavior {
    /// Short press toggles mic mute (solid orange LED); long press (0.9s) mutes all controller audio (breathing LED).
    #[default]
    Ps5DefaultShortLong = 0,
    /// Also syncs Windows default capture endpoint mute on short press (explicitly opt-in).
    SyncWindowsDefaultMic = 1,
    /// Short press toggles Speaker <-> 3.5 mm Jack routing (disabled while mic is actively armed).
    ToggleAudioDestination = 2,
}

/// DualSense hardware orange mute LED state.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MuteLedMode {
    #[default]
    Off = 0x00,
    Solid = 0x01,
    Breathing = 0x02,
}

/// DualSense lightbar brightness level.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightBrightness {
    #[default]
    High = 0x00,
    Medium = 0x01,
    Low = 0x02,
}

/// Normalized bitmask of common PlayStation & Xbox controller buttons.
pub mod buttons {
    pub const DPAD_UP: u32 = 1 << 0;
    pub const DPAD_DOWN: u32 = 1 << 1;
    pub const DPAD_LEFT: u32 = 1 << 2;
    pub const DPAD_RIGHT: u32 = 1 << 3;
    pub const SQUARE: u32 = 1 << 4;
    pub const CROSS: u32 = 1 << 5;
    pub const CIRCLE: u32 = 1 << 6;
    pub const TRIANGLE: u32 = 1 << 7;
    pub const L1: u32 = 1 << 8;
    pub const R1: u32 = 1 << 9;
    pub const L2_DIGITAL: u32 = 1 << 10;
    pub const R2_DIGITAL: u32 = 1 << 11;
    pub const SHARE_CREATE: u32 = 1 << 12;
    pub const OPTIONS: u32 = 1 << 13;
    pub const L3: u32 = 1 << 14;
    pub const R3: u32 = 1 << 15;
    pub const PS: u32 = 1 << 16;
    pub const TOUCHPAD_CLICK: u32 = 1 << 17;
    pub const MUTE_BUTTON: u32 = 1 << 18;
    pub const EDGE_FN_L: u32 = 1 << 19;
    pub const EDGE_FN_R: u32 = 1 << 20;
    pub const EDGE_BLP: u32 = 1 << 21;
    pub const EDGE_BRP: u32 = 1 << 22;
    pub const XBOX_SHARE: u32 = 1 << 23;
}

/// Bitmask for peripheral jack/cable status in normalized snapshots.
pub mod jack_flags {
    pub const HEADPHONES_PLUGGED: u8 = 1 << 0;
    pub const EXTERNAL_MIC_PLUGGED: u8 = 1 << 1;
    pub const USB_CABLE_POWER: u8 = 1 << 2;
    pub const EXT_PORT_CONNECTED: u8 = 1 << 3;
    pub const HW_MUTE_LATCHED: u8 = 1 << 4;
}

/// Single capacitive touchpad contact point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TouchContact {
    pub active: bool,
    pub tracking_id: u8,
    pub x: u16,
    pub y: u16,
}

/// Factory IMU calibration extracted from Feature Report `0x05` (DualSense / DS4 BT) or `0x02` (DS4 USB).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImuCalibration {
    pub valid: bool,
    pub gyro_bias: [i16; 3],
    pub gyro_scale: [f32; 3],
    pub accel_bias: [f32; 3],
    pub accel_scale: [f32; 3],
}

impl Default for ImuCalibration {
    fn default() -> Self {
        // Default nominal scaling when factory calibration is unavailable:
        // ~16.384 LSB/(deg/s) for gyro and ~8192 LSB/g for accel.
        Self {
            valid: false,
            gyro_bias: [0; 3],
            gyro_scale: [1.0 / 16.384; 3],
            accel_bias: [0.0; 3],
            accel_scale: [1.0 / 8192.0; 3],
        }
    }
}

impl ImuCalibration {
    /// Convert raw signed 16-bit gyro axes [pitch, yaw, roll] into deg/s.
    pub fn gyro_deg_per_sec(&self, raw: [i16; 3]) -> [f32; 3] {
        [
            (raw[0] as f32 - self.gyro_bias[0] as f32) * self.gyro_scale[0],
            (raw[1] as f32 - self.gyro_bias[1] as f32) * self.gyro_scale[1],
            (raw[2] as f32 - self.gyro_bias[2] as f32) * self.gyro_scale[2],
        ]
    }

    /// Convert raw signed 16-bit accelerometer axes [x, y, z] into g.
    pub fn accel_g(&self, raw: [i16; 3]) -> [f32; 3] {
        [
            (raw[0] as f32 - self.accel_bias[0]) * self.accel_scale[0],
            (raw[1] as f32 - self.accel_bias[1]) * self.accel_scale[1],
            (raw[2] as f32 - self.accel_bias[2]) * self.accel_scale[2],
        ]
    }
}

/// Normalized physical controller input snapshot produced by strict protocol parsers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControllerInputState {
    pub model: ControllerModel,
    pub transport: ControllerTransport,
    pub generation: ControllerGeneration,
    pub completeness: ReportCompleteness,
    pub buttons: u32,
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub l2: u8,
    pub r2: u8,
    pub gyro: [i16; 3],
    pub accel: [i16; 3],
    pub sensor_timestamp: u32,
    pub temperature_raw: i8,
    pub battery_percent: u8,
    pub charging_state: u8, // 0 = discharging, 1 = charging, 2 = full, 3 = fault/unknown
    pub jack_status: u8,    // bitmask from `jack_flags`
    pub trigger_status_l: u8,
    pub trigger_status_r: u8,
    pub touches: [TouchContact; 2],
}

impl ControllerInputState {
    pub const fn neutral(
        model: ControllerModel,
        transport: ControllerTransport,
        generation: ControllerGeneration,
    ) -> Self {
        Self {
            model,
            transport,
            generation,
            completeness: ReportCompleteness::Full,
            buttons: 0,
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            l2: 0,
            r2: 0,
            gyro: [0; 3],
            accel: [0; 3],
            sensor_timestamp: 0,
            temperature_raw: 0,
            battery_percent: 100,
            charging_state: 0,
            jack_status: 0,
            trigger_status_l: 0,
            trigger_status_r: 0,
            touches: [
                TouchContact {
                    active: false,
                    tracking_id: 0,
                    x: 0,
                    y: 0,
                },
                TouchContact {
                    active: false,
                    tracking_id: 0,
                    x: 0,
                    y: 0,
                },
            ],
        }
    }
}

/// Supported DualSense adaptive trigger effect presets (covering all verified firmware opcodes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TriggerEffectConfig {
    /// Opcode `0x05` (Reset/Off).
    #[default]
    Off,
    /// Opcode `0x01`: constant resistance starting at `start` (0..=255) with `force` (0..=255).
    Continuous { start: u8, force: u8 },
    /// Opcode `0x02`: section resistance between `start` and `end` (0..=255) with `force` (0..=255).
    Section { start: u8, end: u8, force: u8 },
    /// Opcode `0x06`: automatic vibration (`frequency` 0..=255, `force` 0..=255, `start` 0..=255).
    Vibration { frequency: u8, force: u8, start: u8 },
    /// Opcode `0x21`: 10-zone multi-position feedback (`zones[0..10]`, each 0..=8 where 0=off, 1..=8=strength).
    MultiZoneFeedback { zones: [u8; 10] },
    /// Computed 10-zone linear ramp encoded as Opcode `0x21` (Slope Feedback has no separate opcode).
    SlopeFeedback {
        start_zone: u8,
        end_zone: u8,
        start_strength: u8,
        end_strength: u8,
    },
    /// Opcode `0x22`: Bow tension + snap-back (`start_zone` 0..=8, `end_zone` 1..=8, `strength` 1..=8, `snap_force` 1..=8).
    Bow {
        start_zone: u8,
        end_zone: u8,
        strength: u8,
        snap_force: u8,
    },
    /// Opcode `0x23`: Galloping ONLY (rhythmic 2-impulse pulse between zones).
    Galloping {
        start_zone: u8,
        end_zone: u8,
        first_foot: u8,
        second_foot: u8,
        frequency: u8,
    },
    /// Opcode `0x25`: Weapon crisp resistance wall & breakpoint.
    Weapon {
        start_zone: u8,
        end_zone: u8,
        strength: u8,
    },
    /// Opcode `0x26`: 10-zone multi-position vibration (`amplitudes[0..10]` each 0..=8, `frequency` 1..=255).
    MultiZoneVibration { amplitudes: [u8; 10], frequency: u8 },
    /// Opcode `0x27`: Machine (dual-amplitude oscillation).
    Machine {
        start_zone: u8,
        end_zone: u8,
        amplitude_a: u8,
        amplitude_b: u8,
        frequency: u8,
        period: u8,
    },
}

/// Dynamic lightbar animation effect supported across BOTH DualSense/Edge and DualShock 4.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightbarEffect {
    /// Static RGB color (0 Hz idle, zero extra HID traffic).
    #[default]
    Solid = 0,
    /// Blink with custom On / Off durations (hardware MCU timer on DS4; monotonic host blinker on DualSense).
    Flash = 1,
    /// Smooth cosine breathing pulse of the selected RGB color.
    Breathe = 2,
    /// Continuous HSV color spectrum cycle.
    Rainbow = 3,
    /// Live hardware battery level color (Emerald -> Cyan -> Amber -> Pulsing Red; pulses while charging).
    BatteryMeter = 4,
    /// Live bass/audio-reactive lightbar pulse synced to the controller's real-time audio/haptics energy.
    AudioReactive = 5,
}

/// Complete LED & lighting control state for DS4 and DualSense / DualSense Edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LedConfig {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// Unified lightbar effect mode (works on BOTH DualSense/Edge and DualShock 4).
    pub effect: LightbarEffect,
    /// Animation speed for Breathe / Rainbow effects (`1..=10`, default `5`).
    pub effect_speed: u8,
    /// Allow games running on Virtual DualShock 4 mode to dynamically override the physical lightbar RGB.
    #[serde(default = "default_true_core")]
    pub allow_game_lightbar: bool,
    /// Lightbar flash on/off duty cycle (`0..=255`, 10 ms units; hardware timer on DS4, monotonic timer on DualSense).
    pub ds4_flash_on: u8,
    pub ds4_flash_off: u8,
    /// DualSense 3-level brightness.
    pub brightness: LightBrightness,
    /// DualSense 5 individual white player LEDs (bits 0..=4; bit 5 `0x20` = instant snap vs smooth hardware fade).
    pub player_led_mask: u8,
    /// DualSense orange mute LED mode.
    pub mute_led: MuteLedMode,
}

fn default_true_core() -> bool {
    true
}

impl Default for LedConfig {
    fn default() -> Self {
        Self {
            r: 0x00,
            g: 0xB8,
            b: 0xFF,
            effect: LightbarEffect::Solid,
            effect_speed: 5,
            allow_game_lightbar: true,
            ds4_flash_on: 0,
            ds4_flash_off: 0,
            brightness: LightBrightness::High,
            player_led_mask: 0x04, // Center player LED
            mute_led: MuteLedMode::Off,
        }
    }
}

impl LedConfig {
    /// Returns true if the host output worker needs a periodic animation tick (`~20 Hz`) for this effect.
    /// Guarantees `0 Hz` idle overhead for `Solid`, native hardware DS4 `Flash`, and static `BatteryMeter`.
    pub const fn needs_host_animation(
        self,
        is_ds4: bool,
        battery_pct: u8,
        charging: bool,
    ) -> bool {
        match self.effect {
            LightbarEffect::Solid => false,
            LightbarEffect::Flash => !is_ds4 && (self.ds4_flash_on > 0 || self.ds4_flash_off > 0),
            LightbarEffect::Breathe | LightbarEffect::Rainbow | LightbarEffect::AudioReactive => {
                true
            }
            LightbarEffect::BatteryMeter => charging || battery_pct < 20,
        }
    }

    /// Evaluate the effective `(r, g, b)` and DS4 hardware `(flash_on, flash_off)` for the current frame.
    pub fn evaluate_frame(
        self,
        elapsed_ms: u64,
        battery_pct: u8,
        charging: bool,
        audio_rms: f32,
        is_ds4: bool,
    ) -> (u8, u8, u8, u8, u8) {
        let speed = self.effect_speed.clamp(1, 10) as f64;
        match self.effect {
            LightbarEffect::Solid => {
                // Backward compatibility: older DS4 profiles with flash durations set while effect == Solid
                if is_ds4 && (self.ds4_flash_on > 0 || self.ds4_flash_off > 0) {
                    (self.r, self.g, self.b, self.ds4_flash_on, self.ds4_flash_off)
                } else {
                    (self.r, self.g, self.b, 0, 0)
                }
            }
            LightbarEffect::Flash => {
                if is_ds4 {
                    (self.r, self.g, self.b, self.ds4_flash_on, self.ds4_flash_off)
                } else {
                    let on_ms = (self.ds4_flash_on as u64) * 10;
                    let off_ms = (self.ds4_flash_off as u64) * 10;
                    if off_ms == 0 {
                        (self.r, self.g, self.b, 0, 0)
                    } else if on_ms == 0 {
                        (0, 0, 0, 0, 0)
                    } else {
                        let period = on_ms + off_ms;
                        if (elapsed_ms % period) < on_ms {
                            (self.r, self.g, self.b, 0, 0)
                        } else {
                            (0, 0, 0, 0, 0)
                        }
                    }
                }
            }
            LightbarEffect::Breathe => {
                let period_ms = (4400.0 - speed * 360.0).max(600.0);
                let phase = ((elapsed_ms as f64) % period_ms) / period_ms;
                let wave = 0.5 - 0.5 * (phase * std::f64::consts::TAU).cos();
                let scale = 0.08 + 0.92 * wave;
                (
                    ((self.r as f64) * scale).round().clamp(0.0, 255.0) as u8,
                    ((self.g as f64) * scale).round().clamp(0.0, 255.0) as u8,
                    ((self.b as f64) * scale).round().clamp(0.0, 255.0) as u8,
                    0,
                    0,
                )
            }
            LightbarEffect::Rainbow => {
                let period_ms = (11000.0 - speed * 900.0).max(1200.0);
                let hue = (((elapsed_ms as f64) % period_ms) / period_ms) * 360.0;
                let (r, g, b) = hsv_to_rgb(hue, 1.0, 1.0);
                (r, g, b, 0, 0)
            }
            LightbarEffect::BatteryMeter => {
                let (br, bg, bb) = if battery_pct >= 70 {
                    (0u8, 230u8, 118u8) // Emerald
                } else if battery_pct >= 40 {
                    (0u8, 184u8, 255u8) // Cyan
                } else if battery_pct >= 20 {
                    (245u8, 158u8, 11u8) // Amber
                } else {
                    (239u8, 68u8, 68u8) // Critical Red
                };
                if charging || battery_pct < 20 {
                    let period_ms = if battery_pct < 20 { 900.0 } else { 2400.0 };
                    let phase = ((elapsed_ms as f64) % period_ms) / period_ms;
                    let wave = 0.5 - 0.5 * (phase * std::f64::consts::TAU).cos();
                    let scale = 0.20 + 0.80 * wave;
                    (
                        ((br as f64) * scale).round().clamp(0.0, 255.0) as u8,
                        ((bg as f64) * scale).round().clamp(0.0, 255.0) as u8,
                        ((bb as f64) * scale).round().clamp(0.0, 255.0) as u8,
                        0,
                        0,
                    )
                } else {
                    (br, bg, bb, 0, 0)
                }
            }
            LightbarEffect::AudioReactive => {
                let energy = if audio_rms.is_finite() {
                    (audio_rms * 2.2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let scale = (0.12 + 0.88 * energy) as f64;
                (
                    ((self.r as f64) * scale).round().clamp(0.0, 255.0) as u8,
                    ((self.g as f64) * scale).round().clamp(0.0, 255.0) as u8,
                    ((self.b as f64) * scale).round().clamp(0.0, 255.0) as u8,
                    0,
                    0,
                )
            }
        }
    }
}

fn hsv_to_rgb(h_deg: f64, s: f64, v: f64) -> (u8, u8, u8) {
    let h = h_deg.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Audio routing configuration for one controller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioRoutingConfig {
    pub route: AudioRouteTarget,
    /// Speaker volume 0..=100 (mapped to hardware-safe range per model).
    pub speaker_volume_pct: u8,
    /// Headphone jack volume 0..=100.
    pub headphone_volume_pct: u8,
    /// Hardware microphone preamp gain 0..=100 (maps to 0x00..=0x40 on DualSense).
    #[serde(default = "default_mic_vol_pct")]
    pub mic_volume_pct: u8,
    /// DualShock 4 independent 3.5 mm stereo headphone balance (-100 = Full Left, 0 = Center, +100 = Full Right).
    #[serde(default)]
    pub headphone_balance: i8,
    /// DualSense speaker preamp gain 0..=7.
    pub speaker_preamp: u8,
    /// Ephemeral target Windows process PID for Win11 Process Loopback (0 = Render Endpoint Mix).
    /// Deserialized on live commands, NEVER serialized into `profiles.json`.
    #[serde(default, skip_serializing)]
    pub target_pid: u32,
    /// Optional explicit WASAPI render endpoint ID (e.g. a silent virtual/secondary output).
    /// `None` or empty uses Windows' current default console output device.
    #[serde(default)]
    pub source_endpoint_id: Option<String>,
    /// Explicit opt-in USB WASAPI render mirror (default `false` so native Windows USB audio is untouched).
    #[serde(default)]
    pub usb_wasapi_mirror: bool,
    /// DualSense BT cadence strategy.
    pub ds5_cadence: DualSenseCadenceMode,
    /// DualSense BT audio control contract.
    pub ds5_contract: DualSenseAudioContract,
    /// DS4 BT poll interval floor in ms during active SBC streaming (clamped 4..=16).
    pub ds4_audio_poll_ms: u8,
    /// DS4 idle silence auto-disarm seconds (0 = disabled; default 45s saves battery).
    pub ds4_idle_disarm_secs: u16,
    /// Mute button behavior on DualSense.
    pub mute_behavior: MuteButtonBehavior,
}

fn default_mic_vol_pct() -> u8 {
    75
}

fn default_rumble_strength_pct() -> u8 {
    100
}

impl Default for AudioRoutingConfig {
    fn default() -> Self {
        Self {
            route: AudioRouteTarget::Off,
            speaker_volume_pct: 80,
            headphone_volume_pct: 75,
            mic_volume_pct: 75,
            headphone_balance: 0,
            speaker_preamp: 2,
            target_pid: 0,
            source_endpoint_id: None,
            usb_wasapi_mirror: false,
            // Empirically proven 100.0% continuous & exact 440.0 Hz pitch on live DualSense BT silicon:
            ds5_cadence: DualSenseCadenceMode::Cadence10667Us,
            ds5_contract: DualSenseAudioContract::DualSenseClient,
            ds4_audio_poll_ms: 4,
            ds4_idle_disarm_secs: 45,
            mute_behavior: MuteButtonBehavior::Ps5DefaultShortLong,
        }
    }
}

/// Audio-to-Haptics Bass DSP configuration (`0x36` `0x92` lane / DS4 & Xbox ERM fallback).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HapticsDspConfig {
    pub mix_policy: HapticsMixPolicy,
    /// Sub-bass band gain (25–85 Hz), 0.0..=2.0.
    pub sub_bass_gain: f32,
    /// Kick punch band gain (85–160 Hz), 0.0..=2.0.
    pub kick_gain: f32,
    /// Overall intensity safety ceiling (0.0..=1.0).
    pub intensity_ceiling: f32,
    /// Harmonic fold-up mix into DualSense voice-coil resonant band (0.0..=1.0).
    pub harmonic_fold: f32,
    /// Phase-alignment delay in milliseconds (0.0..=80.0) compensating Opus lookahead.
    pub phase_delay_ms: f32,
    /// Enable high-pass shaped 1-LSB TPDF dithering before `i8` quantization.
    pub enable_tpdf_dither: bool,
    /// Master rumble motor strength scale (`0..=100%`, applied cleanly on DS4 & Xbox ERM + game rumble).
    #[serde(default = "default_rumble_strength_pct")]
    pub rumble_strength_pct: u8,
    /// DualSense silicon Byte 36 upper nibble (`0..=7`: 0 = 100% power, 1..=7 = -12.5% per step).
    #[serde(default)]
    pub ds5_haptic_power_reduction: u8,
    /// DualSense silicon Byte 36 lower nibble (`0..=7`: 0 = 100% trigger force, 1..=7 = -12.5% per step).
    #[serde(default)]
    pub ds5_trigger_power_reduction: u8,
    /// DualSense silicon Byte 39 on-chip voice-coil hardware low-pass filter (`ALLOW_HAPTIC_LPF`).
    #[serde(default)]
    pub ds5_haptic_lpf: bool,
    /// DualSense silicon Byte 38 (`ENABLE_IMPROVED_RUMBLE_EMU`): true = HD refined rumble, false = classic heavy rumble.
    #[serde(default = "default_true_core")]
    pub ds5_improved_rumble: bool,
}

impl Default for HapticsDspConfig {
    fn default() -> Self {
        Self {
            mix_policy: HapticsMixPolicy::MixPreserveNative,
            sub_bass_gain: 1.0,
            kick_gain: 0.85,
            intensity_ceiling: 0.80,
            harmonic_fold: 0.35,
            phase_delay_ms: 8.0,
            enable_tpdf_dither: true,
            rumble_strength_pct: 100,
            ds5_haptic_power_reduction: 0,
            ds5_trigger_power_reduction: 0,
            ds5_haptic_lpf: false,
            ds5_improved_rumble: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_vid_pid_classification() {
        assert_eq!(
            ControllerModel::from_vid_pid(SONY_VID, PID_DS4_V1),
            ControllerModel::DualShock4V1
        );
        assert_eq!(
            ControllerModel::from_vid_pid(SONY_VID, PID_DS4_V2),
            ControllerModel::DualShock4V2
        );
        assert_eq!(
            ControllerModel::from_vid_pid(SONY_VID, PID_DS4_DONGLE),
            ControllerModel::DualShock4Dongle
        );
        assert_eq!(
            ControllerModel::from_vid_pid(SONY_VID, PID_DUALSENSE),
            ControllerModel::DualSense
        );
        assert_eq!(
            ControllerModel::from_vid_pid(SONY_VID, PID_DUALSENSE_EDGE),
            ControllerModel::DualSenseEdge
        );
        assert_eq!(
            ControllerModel::from_vid_pid(MICROSOFT_VID, PID_XBOX_360_WIRED),
            ControllerModel::Xbox360
        );
        assert_eq!(
            ControllerModel::from_vid_pid(MICROSOFT_VID, PID_XBOX_ONE_S_BT),
            ControllerModel::XboxOne
        );
        assert_eq!(
            ControllerModel::from_vid_pid(MICROSOFT_VID, PID_XBOX_SERIES_BT),
            ControllerModel::XboxSeries
        );
        assert_eq!(
            ControllerModel::from_vid_pid(0x1234, 0x5678),
            ControllerModel::Unknown
        );
    }

    #[test]
    fn touchpad_ranges_are_zero_for_xbox_and_unknown() {
        assert_eq!(ControllerModel::DualShock4V2.touchpad_max_x(), 1919);
        assert_eq!(ControllerModel::DualShock4V2.touchpad_max_y(), 942);
        assert_eq!(ControllerModel::DualSense.touchpad_max_x(), 1919);
        assert_eq!(ControllerModel::DualSense.touchpad_max_y(), 1079);
        assert_eq!(ControllerModel::XboxSeries.touchpad_max_x(), 0);
        assert_eq!(ControllerModel::XboxSeries.touchpad_max_y(), 0);
        assert_eq!(ControllerModel::Unknown.touchpad_max_x(), 0);
        assert_eq!(ControllerModel::Unknown.touchpad_max_y(), 0);
    }

    #[test]
    fn audio_routing_never_serializes_ephemeral_target_pid_but_deserializes_it() {
        let cfg = AudioRoutingConfig {
            route: AudioRouteTarget::ForceSpeaker,
            target_pid: 12345,
            usb_wasapi_mirror: true,
            ..Default::default()
        };
        let serialized = serde_json::to_string(&cfg).unwrap();
        assert!(!serialized.contains("target_pid"));
        assert!(!serialized.contains("12345"));
        let reloaded: AudioRoutingConfig = serde_json::from_str(&serialized).unwrap();
        assert_eq!(reloaded.target_pid, 0);
        assert!(reloaded.usb_wasapi_mirror);

        // Live command JSON containing target_pid MUST still deserialize cleanly:
        let live: AudioRoutingConfig =
            serde_json::from_str(r#"{"route":"ForceSpeaker","target_pid":9876}"#).unwrap();
        assert_eq!(live.target_pid, 9876);
        assert_eq!(live.route, AudioRouteTarget::ForceSpeaker);
    }

    #[test]
    fn audio_route_and_error_code_from_u8_boundaries() {
        assert_eq!(AudioRouteTarget::from_u8(0), AudioRouteTarget::Off);
        assert_eq!(AudioRouteTarget::from_u8(4), AudioRouteTarget::UsbSplitBoth);
        assert_eq!(AudioRouteTarget::from_u8(5), AudioRouteTarget::Off);
        assert_eq!(AudioRouteTarget::from_u8(255), AudioRouteTarget::Off);
        assert_eq!(AudioErrorCode::from_u8(0), AudioErrorCode::Ok);
        assert_eq!(
            AudioErrorCode::from_u8(5),
            AudioErrorCode::FeedbackLoopBlocked
        );
        assert_eq!(
            AudioErrorCode::from_u8(6),
            AudioErrorCode::BtRadioBudgetFull
        );
        assert_eq!(AudioErrorCode::from_u8(7), AudioErrorCode::XInputBusFull);
        assert_eq!(AudioErrorCode::from_u8(8), AudioErrorCode::Ok);
    }

    #[test]
    fn generations_are_strictly_monotonic() {
        let a = ControllerGeneration::next();
        let b = ControllerGeneration::next();
        assert!(b > a);
        assert!(a.raw() >= 1);
    }

    #[test]
    fn lightbar_effects_support_ds5_and_ds4_with_zero_idle_overhead() {
        // Solid never requires host animation
        let solid = LedConfig::default();
        assert!(!solid.needs_host_animation(false, 80, false));
        assert!(!solid.needs_host_animation(true, 80, false));

        // Flash uses hardware timer on DS4 (0 host anim) and monotonic blinker on DS5!
        let flash = LedConfig {
            r: 255,
            g: 100,
            b: 0,
            effect: LightbarEffect::Flash,
            ds4_flash_on: 10,  // 100 ms on
            ds4_flash_off: 10, // 100 ms off
            ..Default::default()
        };
        assert!(!flash.needs_host_animation(true, 80, false));
        assert!(flash.needs_host_animation(false, 80, false));
        assert_eq!(flash.evaluate_frame(50, 80, false, 0.0, false), (255, 100, 0, 0, 0));
        assert_eq!(flash.evaluate_frame(150, 80, false, 0.0, false), (0, 0, 0, 0, 0));
        assert_eq!(flash.evaluate_frame(150, 80, false, 0.0, true), (255, 100, 0, 10, 10));

        // Rainbow cycles distinct colors
        let rainbow = LedConfig {
            effect: LightbarEffect::Rainbow,
            effect_speed: 5,
            ..Default::default()
        };
        let c0 = rainbow.evaluate_frame(0, 80, false, 0.0, false);
        let c1 = rainbow.evaluate_frame(2000, 80, false, 0.0, false);
        assert_ne!((c0.0, c0.1, c0.2), (c1.0, c1.1, c1.2));

        // BatteryMeter is 0 Hz idle at healthy battery and pulses only when charging or <20%
        let bat = LedConfig {
            effect: LightbarEffect::BatteryMeter,
            ..Default::default()
        };
        assert!(!bat.needs_host_animation(false, 85, false));
        assert!(bat.needs_host_animation(false, 15, false));
        assert!(bat.needs_host_animation(false, 85, true));

        // AudioReactive scales brightness cleanly with RMS energy
        let reactive = LedConfig {
            r: 0,
            g: 200,
            b: 255,
            effect: LightbarEffect::AudioReactive,
            ..Default::default()
        };
        let quiet = reactive.evaluate_frame(0, 80, false, 0.0, false);
        let loud = reactive.evaluate_frame(0, 80, false, 0.5, false);
        assert!(loud.2 > quiet.2);
    }
}
