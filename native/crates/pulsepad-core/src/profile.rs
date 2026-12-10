//! Full Profile Studio domain models, stick/trigger response curve math, button remapping,
//! touchpad-as-mouse, gyro aiming, virtual controller personas, and per-game auto-switching.
//!
//! Strictly 1:1 legitimate controller translation & customization — zero macros, scripts, or aim-assist hacks.

use crate::{AudioRoutingConfig, ControllerModel, HapticsDspConfig, LedConfig, TriggerEffectConfig};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const CURRENT_PROFILE_SCHEMA_VERSION: u32 = 2;
pub const MAX_PROFILES: usize = 64;
pub const MAX_DEVICE_BINDINGS: usize = 32;
pub const MAX_REMAPS: usize = 64;
pub const MAX_LINKED_EXES: usize = 64;
pub const MAX_STR_LEN: usize = 128;
/// Matches ABI v4 `PulsePadSlotSnapshotC::active_profile_id_utf8[32]` (`31` UTF-8 bytes + NUL).
pub const MAX_PROFILE_ID_LEN: usize = 31;
pub const MAX_PROFILE_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Virtual controller persona exposed to Windows games via WHQL ViGEmBus.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VirtualControllerMode {
    /// Native physical controller only (zero virtual controller created; ideal for wired USB DualSense BOCW & physical Xbox).
    #[default]
    NativeOnly = 0,
    /// Virtual wired Xbox 360 (XInput) via ViGEmBus — works in Call of Duty, Game Pass, and all PC games.
    Xbox360 = 1,
    /// Virtual wired USB DualShock 4 via ViGEmBus — native PlayStation button prompts wirelessly.
    DualShock4 = 2,
}

/// Compute the effective virtual controller mode for a given physical hardware model without mutating
/// shared profiles: physical Xbox controllers always run in `NativeOnly` mode because Windows already
/// exposes them natively via XInput (preventing duplicate virtual controllers or unintended persona switches).
pub const fn effective_virtual_mode(
    model: ControllerModel,
    requested: VirtualControllerMode,
) -> VirtualControllerMode {
    if model.is_xbox() {
        VirtualControllerMode::NativeOnly
    } else {
        requested
    }
}

/// Stick response curve shape (pure monotonic single-stick math, zero macros).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StickCurveKind {
    #[default]
    Linear,
    /// Gentler near center for micro-aim precision (power 1.55).
    Precision,
    /// Smooth S-curve: fine center + fast outer turn.
    Dynamic,
    /// Snappier initial response (power 0.72).
    Aggressive,
    /// User-defined exponent `custom_gamma` (0.4..=3.0).
    Custom,
}

/// Per-stick deadzone, outer threshold, anti-deadzone, and response curve tuning.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StickTuning {
    /// Inner radial deadzone fraction (0.0..=0.35).
    pub inner_deadzone: f32,
    /// Outer saturation threshold fraction (0.70..=1.0).
    pub outer_threshold: f32,
    /// Anti-deadzone lift applied outside inner deadzone (0.0..=0.25).
    pub anti_deadzone: f32,
    /// Curve shape.
    pub curve: StickCurveKind,
    /// Exponent used when `curve == StickCurveKind::Custom` (0.4..=3.0).
    pub custom_gamma: f32,
    /// Invert vertical Y axis.
    pub invert_y: bool,
}

impl Default for StickTuning {
    fn default() -> Self {
        Self {
            inner_deadzone: 0.04,
            outer_threshold: 0.98,
            anti_deadzone: 0.0,
            curve: StickCurveKind::Linear,
            custom_gamma: 1.0,
            invert_y: false,
        }
    }
}

impl StickTuning {
    pub fn sanitize(&mut self) {
        self.inner_deadzone = finite_clamp(self.inner_deadzone, 0.04, 0.0, 0.35);
        self.outer_threshold = finite_clamp(
            self.outer_threshold,
            0.98,
            (self.inner_deadzone + 0.05).max(0.70),
            1.0,
        );
        self.anti_deadzone = finite_clamp(self.anti_deadzone, 0.0, 0.0, 0.25);
        self.custom_gamma = finite_clamp(self.custom_gamma, 1.0, 0.4, 3.0);
    }
}

/// Hair-trigger analog actuation mapping for L2 / R2 (works on DS4, DualSense & Xbox).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HairTriggerTuning {
    /// Start deadzone threshold (0.0..=0.50).
    pub start_threshold: f32,
    /// Full-pull ceiling (0.15..=1.0). Values above this immediately report 100% (255).
    pub full_pull_ceiling: f32,
    /// When true, crossing `start_threshold` immediately outputs full 255 digital actuation.
    pub instant_digital: bool,
}

impl Default for HairTriggerTuning {
    fn default() -> Self {
        Self {
            start_threshold: 0.02,
            full_pull_ceiling: 1.0,
            instant_digital: false,
        }
    }
}

impl HairTriggerTuning {
    pub fn sanitize(&mut self) {
        self.start_threshold = finite_clamp(self.start_threshold, 0.02, 0.0, 0.50);
        self.full_pull_ceiling = finite_clamp(
            self.full_pull_ceiling,
            1.0,
            (self.start_threshold + 0.05).max(0.15),
            1.0,
        );
    }
}

/// Touchpad operating mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TouchpadMode {
    /// Standard PlayStation touchpad (passes click/touches directly to Virtual DS4 / games).
    #[default]
    StandardController,
    /// Desktop mouse trackpad (1-finger move, tap left-click, 2-finger right-click & scroll).
    MouseTrackpad,
    /// Split touchpad left half / right half into two independent remappable buttons.
    SplitButtons,
}

/// Touchpad-as-mouse settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TouchpadMouseConfig {
    pub mode: TouchpadMode,
    /// Cursor speed multiplier (0.2..=4.0).
    pub sensitivity: f32,
    pub tap_to_click: bool,
    pub two_finger_right_click: bool,
    pub two_finger_scroll: bool,
}

impl Default for TouchpadMouseConfig {
    fn default() -> Self {
        Self {
            mode: TouchpadMode::StandardController,
            sensitivity: 1.25,
            tap_to_click: true,
            two_finger_right_click: true,
            two_finger_scroll: true,
        }
    }
}

impl TouchpadMouseConfig {
    pub fn sanitize(&mut self) {
        self.sensitivity = finite_clamp(self.sensitivity, 1.25, 0.2, 4.0);
    }
}

/// Calibrated 6-axis gyro aiming output mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GyroAimMode {
    #[default]
    Off,
    Mouse,
    RightStick,
}

/// Condition activating gyro aiming.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GyroActivation {
    AlwaysOn,
    #[default]
    HoldL2,
    TouchpadTouch,
    HoldMuteButton,
}

/// Calibrated gyro-to-mouse / gyro-to-stick settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GyroAimConfig {
    pub mode: GyroAimMode,
    pub activation: GyroActivation,
    /// Sensitivity multiplier (0.1..=5.0).
    pub sensitivity_x: f32,
    pub sensitivity_y: f32,
    /// Smoothing factor (0.0 = raw, 0.85 = heavy smoothing).
    pub smoothing: f32,
    pub invert_y: bool,
}

impl Default for GyroAimConfig {
    fn default() -> Self {
        Self {
            mode: GyroAimMode::Off,
            activation: GyroActivation::HoldL2,
            sensitivity_x: 1.2,
            sensitivity_y: 1.0,
            smoothing: 0.15,
            invert_y: false,
        }
    }
}

impl GyroAimConfig {
    pub fn sanitize(&mut self) {
        self.sensitivity_x = finite_clamp(self.sensitivity_x, 1.2, 0.1, 5.0);
        self.sensitivity_y = finite_clamp(self.sensitivity_y, 1.0, 0.1, 5.0);
        self.smoothing = finite_clamp(self.smoothing, 0.15, 0.0, 0.85);
    }
}

/// Physical controller inputs that can be custom-remapped (1:1 single-action bindings).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RemappableInput {
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    Square,
    Cross,
    Circle,
    Triangle,
    L1,
    R1,
    L2Digital,
    R2Digital,
    CreateShare,
    Options,
    L3,
    R3,
    PsButton,
    TouchpadClick,
    TouchpadLeft,
    TouchpadRight,
    MuteButton,
    EdgeFnL,
    EdgeFnR,
    EdgeBlp,
    EdgeBrp,
    XboxShare,
}

/// Legitimate 1:1 output action for a remapped button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemapAction {
    /// Keep default gamepad button behavior.
    Default,
    /// Disable button completely.
    Disabled,
    /// Remap to another gamepad button (1:1 swap, e.g., Mute -> L3 or R1 <-> R2).
    GamepadButton(RemappableInput),
    /// Single Windows Virtual-Key press/release (`0x08..=0xFE`, e.g., `0x7C` = F13 Push-to-Talk).
    KeyboardVk(u16),
    /// Single mouse button (0 = Left, 1 = Right, 2 = Middle, 3 = X1, 4 = X2).
    MouseButton(u8),
    /// Media / system action (0 = Volume Up, 1 = Volume Down, 2 = Play/Pause, 3 = Mic Mute Toggle).
    MediaKey(u8),
}

impl RemapAction {
    pub fn is_valid(self) -> bool {
        match self {
            Self::Default | Self::Disabled | Self::GamepadButton(_) => true,
            Self::KeyboardVk(vk) => (0x08..=0xFE).contains(&vk),
            Self::MouseButton(btn) => btn <= 4,
            Self::MediaKey(key) => key <= 3,
        }
    }
}

/// One custom button binding entry in a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonRemapEntry {
    pub input: RemappableInput,
    pub action: RemapAction,
}

/// Complete user-editable controller profile persisted in `%LOCALAPPDATA%\PulsePadStudio\profiles.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControllerProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub built_in: bool,
    /// Lowercase executable names triggering auto-switch (e.g. `["cod.exe", "sp24-cod.exe"]`).
    pub linked_executables: Vec<String>,
    pub virtual_mode: VirtualControllerMode,
    /// Pass game rumble callbacks from ViGEmBus back to the physical controller.
    #[serde(default = "default_true")]
    pub virtual_rumble_passthrough: bool,
    /// Competitive mode suppresses idle audio/RGB churn while active.
    pub competitive_low_latency: bool,
    pub left_stick: StickTuning,
    pub right_stick: StickTuning,
    pub left_hair_trigger: HairTriggerTuning,
    pub right_hair_trigger: HairTriggerTuning,
    pub trigger_left: TriggerEffectConfig,
    pub trigger_right: TriggerEffectConfig,
    pub touchpad: TouchpadMouseConfig,
    pub gyro: GyroAimConfig,
    pub remaps: Vec<ButtonRemapEntry>,
    pub leds: LedConfig,
    pub audio: AudioRoutingConfig,
    pub haptics_dsp: HapticsDspConfig,
}

fn default_true() -> bool {
    true
}

fn default_schema_v1() -> u32 {
    1
}

impl Default for ControllerProfile {
    fn default() -> Self {
        Self::preset_default()
    }
}

impl ControllerProfile {
    /// Clean everyday default profile (Virtual Xbox 360 for Sony pads; NativeOnly for physical Xbox).
    pub fn preset_default() -> Self {
        Self {
            id: "default".into(),
            name: "Default Studio".into(),
            description:
                "Balanced wireless Xbox 360 output with clean lighting and default controls.".into(),
            built_in: true,
            linked_executables: Vec::new(),
            virtual_mode: VirtualControllerMode::Xbox360,
            virtual_rumble_passthrough: true,
            competitive_low_latency: false,
            left_stick: StickTuning::default(),
            right_stick: StickTuning::default(),
            left_hair_trigger: HairTriggerTuning::default(),
            right_hair_trigger: HairTriggerTuning::default(),
            trigger_left: TriggerEffectConfig::Off,
            trigger_right: TriggerEffectConfig::Off,
            touchpad: TouchpadMouseConfig::default(),
            gyro: GyroAimConfig::default(),
            remaps: Vec::new(),
            leds: LedConfig::default(),
            audio: AudioRoutingConfig::default(),
            haptics_dsp: HapticsDspConfig::default(),
        }
    }

    /// Legit Competitive FPS profile tailored for Call of Duty / Apex / Halo.
    pub fn preset_competitive_fps() -> Self {
        Self {
            id: "competitive-fps".into(),
            name: "Call of Duty Competitive".into(),
            description: "Minimum-latency wireless Xbox 360 mode, instant hair-triggers, dynamic aim curve, and zero BT audio contention.".into(),
            built_in: true,
            linked_executables: vec![
                "cod.exe".into(),
                "modernwarfare.exe".into(),
                "blackops6.exe".into(),
                "r5apex.exe".into(),
            ],
            virtual_mode: VirtualControllerMode::Xbox360,
            virtual_rumble_passthrough: false,
            competitive_low_latency: true,
            left_stick: StickTuning {
                inner_deadzone: 0.03,
                outer_threshold: 0.96,
                anti_deadzone: 0.0,
                curve: StickCurveKind::Linear,
                custom_gamma: 1.0,
                invert_y: false,
            },
            right_stick: StickTuning {
                inner_deadzone: 0.03,
                outer_threshold: 0.98,
                anti_deadzone: 0.0,
                curve: StickCurveKind::Dynamic,
                custom_gamma: 1.0,
                invert_y: false,
            },
            left_hair_trigger: HairTriggerTuning {
                start_threshold: 0.05,
                full_pull_ceiling: 0.25,
                instant_digital: true,
            },
            right_hair_trigger: HairTriggerTuning {
                start_threshold: 0.05,
                full_pull_ceiling: 0.25,
                instant_digital: true,
            },
            trigger_left: TriggerEffectConfig::Off,
            trigger_right: TriggerEffectConfig::Off,
            touchpad: TouchpadMouseConfig::default(),
            gyro: GyroAimConfig::default(),
            remaps: vec![ButtonRemapEntry {
                input: RemappableInput::MuteButton,
                action: RemapAction::KeyboardVk(0x7C), // F13 Push-to-Talk
            }],
            leds: LedConfig {
                r: 0,
                g: 230,
                b: 118,
                brightness: crate::LightBrightness::Low,
                player_led_mask: 0x04,
                ..Default::default()
            },
            audio: AudioRoutingConfig::default(), // Off for minimum BT radio latency
            haptics_dsp: HapticsDspConfig {
                mix_policy: crate::HapticsMixPolicy::Off,
                ..Default::default()
            },
        }
    }

    /// Immersive Single-Player & Sony Story profile: Virtual DS4 + Adaptive Triggers + Wireless Speaker/Haptics.
    pub fn preset_immersive_story() -> Self {
        Self {
            id: "story-immersive".into(),
            name: "Story & Haptics".into(),
            description:
                "PlayStation 4 wireless persona with weapon triggers and phase-aligned bass haptics."
                    .into(),
            built_in: true,
            linked_executables: Vec::new(),
            virtual_mode: VirtualControllerMode::DualShock4,
            virtual_rumble_passthrough: true,
            competitive_low_latency: false,
            left_stick: StickTuning::default(),
            right_stick: StickTuning::default(),
            left_hair_trigger: HairTriggerTuning::default(),
            right_hair_trigger: HairTriggerTuning::default(),
            trigger_left: TriggerEffectConfig::Continuous {
                start: 35,
                force: 140,
            },
            trigger_right: TriggerEffectConfig::Weapon {
                start_zone: 2,
                end_zone: 6,
                strength: 7,
            },
            touchpad: TouchpadMouseConfig::default(),
            gyro: GyroAimConfig::default(),
            remaps: Vec::new(),
            leds: LedConfig {
                r: 59,
                g: 130,
                b: 246,
                brightness: crate::LightBrightness::High,
                player_led_mask: 0x04,
                ..Default::default()
            },
            audio: AudioRoutingConfig {
                route: crate::AudioRouteTarget::AutoFollowJack,
                ..Default::default()
            },
            haptics_dsp: HapticsDspConfig::default(),
        }
    }

    /// Couch Desktop & Media profile: Touchpad-as-Mouse + media Mute button + Speaker/Headset Auto-Follow.
    pub fn preset_desktop_media() -> Self {
        Self {
            id: "desktop-media".into(),
            name: "Desktop & Media".into(),
            description:
                "Use your controller touchpad as a wireless Windows trackpad with media shortcuts."
                    .into(),
            built_in: true,
            linked_executables: Vec::new(),
            virtual_mode: VirtualControllerMode::NativeOnly,
            virtual_rumble_passthrough: false,
            competitive_low_latency: false,
            left_stick: StickTuning::default(),
            right_stick: StickTuning::default(),
            left_hair_trigger: HairTriggerTuning::default(),
            right_hair_trigger: HairTriggerTuning::default(),
            trigger_left: TriggerEffectConfig::Off,
            trigger_right: TriggerEffectConfig::Off,
            touchpad: TouchpadMouseConfig {
                mode: TouchpadMode::MouseTrackpad,
                sensitivity: 1.4,
                tap_to_click: true,
                two_finger_right_click: true,
                two_finger_scroll: true,
            },
            gyro: GyroAimConfig::default(),
            remaps: vec![ButtonRemapEntry {
                input: RemappableInput::MuteButton,
                action: RemapAction::MediaKey(2), // Play/Pause
            }],
            leds: LedConfig {
                r: 168,
                g: 85,
                b: 247,
                brightness: crate::LightBrightness::Medium,
                player_led_mask: 0x04,
                ..Default::default()
            },
            audio: AudioRoutingConfig {
                route: crate::AudioRouteTarget::AutoFollowJack,
                ..Default::default()
            },
            haptics_dsp: HapticsDspConfig::default(),
        }
    }

    pub fn default_catalog() -> Vec<Self> {
        vec![
            Self::preset_default(),
            Self::preset_competitive_fps(),
            Self::preset_immersive_story(),
            Self::preset_desktop_media(),
        ]
    }

    /// Sanitize all numeric ranges, string caps, deduplicated remaps, and clear ephemeral PIDs.
    pub fn sanitize(&mut self) {
        self.id = truncate_utf8(self.id.trim(), MAX_PROFILE_ID_LEN);
        self.name = truncate_utf8(self.name.trim(), MAX_STR_LEN);
        if self.name.is_empty() {
            self.name = if self.id.is_empty() {
                "Custom Profile".into()
            } else {
                self.id.clone()
            };
        }
        self.description = truncate_utf8(self.description.trim(), MAX_STR_LEN * 2);

        // Normalize, deduplicate, and bound linked executables.
        let mut seen_exes = HashSet::new();
        self.linked_executables.retain_mut(|exe| {
            let trimmed = truncate_utf8(exe.trim(), MAX_STR_LEN).to_ascii_lowercase();
            if trimmed.is_empty() || !seen_exes.insert(trimmed.clone()) {
                return false;
            }
            *exe = trimmed;
            true
        });
        self.linked_executables.truncate(MAX_LINKED_EXES);

        self.left_stick.sanitize();
        self.right_stick.sanitize();
        self.left_hair_trigger.sanitize();
        self.right_hair_trigger.sanitize();
        self.touchpad.sanitize();
        self.gyro.sanitize();

        // Deduplicate remaps (last wins) and drop invalid action discriminants.
        let mut deduped: Vec<ButtonRemapEntry> = Vec::with_capacity(self.remaps.len().min(MAX_REMAPS));
        for entry in self.remaps.iter().copied() {
            if !entry.action.is_valid() {
                continue;
            }
            if let Some(slot) = deduped.iter_mut().find(|e| e.input == entry.input) {
                *slot = entry;
            } else if deduped.len() < MAX_REMAPS {
                deduped.push(entry);
            }
        }
        self.remaps = deduped;

        // Sanitize LED, audio & haptics ranges; never retain ephemeral target_pid in persisted profiles.
        self.leds.effect_speed = self.leds.effect_speed.clamp(1, 10);
        self.audio.speaker_volume_pct = self.audio.speaker_volume_pct.min(100);
        self.audio.headphone_volume_pct = self.audio.headphone_volume_pct.min(100);
        self.audio.mic_volume_pct = self.audio.mic_volume_pct.min(100);
        self.audio.headphone_balance = self.audio.headphone_balance.clamp(-100, 100);
        self.audio.speaker_preamp = self.audio.speaker_preamp.min(7);
        self.audio.ds4_audio_poll_ms = self.audio.ds4_audio_poll_ms.clamp(4, 16);
        self.audio.ds4_idle_disarm_secs = self.audio.ds4_idle_disarm_secs.min(3600);
        self.audio.target_pid = 0;
        if let Some(ref mut ep) = self.audio.source_endpoint_id {
            let trimmed = ep.trim();
            if trimmed.is_empty() {
                self.audio.source_endpoint_id = None;
            } else if trimmed.len() > 256 {
                *ep = truncate_utf8(trimmed, 256);
            } else if trimmed.len() != ep.len() {
                *ep = trimmed.to_string();
            }
        }

        self.haptics_dsp.sub_bass_gain =
            finite_clamp(self.haptics_dsp.sub_bass_gain, 1.0, 0.0, 2.0);
        self.haptics_dsp.kick_gain = finite_clamp(self.haptics_dsp.kick_gain, 0.85, 0.0, 2.0);
        self.haptics_dsp.intensity_ceiling =
            finite_clamp(self.haptics_dsp.intensity_ceiling, 0.80, 0.0, 1.0);
        self.haptics_dsp.harmonic_fold =
            finite_clamp(self.haptics_dsp.harmonic_fold, 0.35, 0.0, 1.0);
        self.haptics_dsp.phase_delay_ms =
            finite_clamp(self.haptics_dsp.phase_delay_ms, 8.0, 0.0, 80.0);
        self.haptics_dsp.rumble_strength_pct = self.haptics_dsp.rumble_strength_pct.min(100);
        self.haptics_dsp.ds5_haptic_power_reduction =
            self.haptics_dsp.ds5_haptic_power_reduction.min(7);
        self.haptics_dsp.ds5_trigger_power_reduction =
            self.haptics_dsp.ds5_trigger_power_reduction.min(7);
    }
}

/// Persistent collection of all user + built-in profiles and auto-switch rules.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileStore {
    /// Persisted schema version (`1` on legacy v2.0 files; upgraded to `2` in `sanitize_and_validate`).
    #[serde(default = "default_schema_v1")]
    pub schema_version: u32,
    pub active_profile_id: String,
    #[serde(default = "default_true")]
    pub auto_switch_enabled: bool,
    /// Persistent per-controller profile bindings (`device_key -> profile_id`) so each connected
    /// pad retains its own independent profile, audio route, haptics, lighting, and output mode.
    #[serde(default)]
    pub device_profiles: BTreeMap<String, String>,
    pub profiles: Vec<ControllerProfile>,
}

impl ProfileStore {
    pub fn with_builtin_presets() -> Self {
        Self {
            schema_version: CURRENT_PROFILE_SCHEMA_VERSION,
            active_profile_id: "default".into(),
            auto_switch_enabled: true,
            device_profiles: BTreeMap::new(),
            profiles: ControllerProfile::default_catalog(),
        }
    }

    /// Resolve the profile bound to a specific physical controller key, falling back to `active_profile_id`.
    pub fn profile_for_device(&self, device_key: &str) -> &ControllerProfile {
        if !device_key.is_empty()
            && let Some(pid) = self.device_profiles.get(device_key)
            && let Some(prof) = self.by_id(pid)
        {
            return prof;
        }
        self.by_id(&self.active_profile_id)
            .or_else(|| self.profiles.first())
            .expect("ProfileStore always contains at least default profile")
    }

    /// Upgrade schema `v1 -> v2`, enforce collection/string bounds, guarantee unique non-empty IDs,
    /// ensure `"default"` exists, prune dangling per-device bindings, and guarantee `active_profile_id` resolves.
    pub fn sanitize_and_validate(&mut self) {
        self.schema_version = CURRENT_PROFILE_SCHEMA_VERSION;
        let mut seen_ids = HashSet::new();
        let mut clean = Vec::with_capacity(self.profiles.len().min(MAX_PROFILES));
        for mut p in std::mem::take(&mut self.profiles) {
            p.sanitize();
            if p.id.is_empty() || !seen_ids.insert(p.id.clone()) {
                continue;
            }
            if clean.len() < MAX_PROFILES {
                clean.push(p);
            }
        }
        if !clean.iter().any(|p| p.id == "default") {
            let mut def = ControllerProfile::preset_default();
            def.sanitize();
            if clean.len() >= MAX_PROFILES {
                clean.pop();
            }
            clean.insert(0, def);
        }
        self.profiles = clean;
        self.active_profile_id = truncate_utf8(self.active_profile_id.trim(), MAX_PROFILE_ID_LEN);
        if !self.profiles.iter().any(|p| p.id == self.active_profile_id) {
            self.active_profile_id = "default".into();
        }
        let valid_ids: HashSet<&str> = self.profiles.iter().map(|p| p.id.as_str()).collect();
        let mut clean_bindings = BTreeMap::new();
        for (raw_k, raw_v) in std::mem::take(&mut self.device_profiles) {
            if clean_bindings.len() >= MAX_DEVICE_BINDINGS {
                break;
            }
            let k = truncate_utf8(raw_k.trim(), 64);
            let v = truncate_utf8(raw_v.trim(), MAX_PROFILE_ID_LEN);
            if !k.is_empty() && valid_ids.contains(v.as_str()) {
                clean_bindings.insert(k, v);
            }
        }
        self.device_profiles = clean_bindings;
    }

    pub fn by_id(&self, id: &str) -> Option<&ControllerProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// Match a lowercase foreground `.exe` name (e.g. `"cod.exe"`) against any profile's linked apps.
    /// Custom user profiles (`!built_in`) ALWAYS take priority over built-in presets.
    pub fn match_process(&self, exe_lower: &str) -> Option<&ControllerProfile> {
        if exe_lower.is_empty() {
            return None;
        }
        self.profiles
            .iter()
            .find(|p| {
                !p.built_in
                    && p.linked_executables
                        .iter()
                        .any(|e| e.eq_ignore_ascii_case(exe_lower))
            })
            .or_else(|| {
                self.profiles.iter().find(|p| {
                    p.built_in
                        && p.linked_executables
                            .iter()
                            .any(|e| e.eq_ignore_ascii_case(exe_lower))
                })
            })
    }
}

impl Default for ProfileStore {
    fn default() -> Self {
        Self::with_builtin_presets()
    }
}

#[inline]
fn finite_clamp(v: f32, fallback: f32, min: f32, max: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        fallback.clamp(min, max)
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Apply radial deadzone, outer ceiling, anti-deadzone, and monotonic response curve to a raw `0..=255` stick pair.
/// Returns normalized `(-1.0..=1.0, -1.0..=1.0)` where `+Y` is down (matching Sony HID convention) unless `invert_y`.
/// Panic-free on all `NaN`/`±Inf` tuning fields; exact Sony neutral `(127..=128, 127..=128)` snaps to `(0.0, 0.0)`.
pub fn apply_stick_tuning(raw_x: u8, raw_y: u8, tuning: &StickTuning) -> (f32, f32) {
    let dz = finite_clamp(tuning.inner_deadzone, 0.04, 0.0, 0.35);
    let outer = finite_clamp(tuning.outer_threshold, 0.98, (dz + 0.05).max(0.70), 1.0);
    // Exact Sony neutral byte (127 or 128) must never drift when inner_deadzone == 0.0 & anti_deadzone > 0.0.
    if (127..=128).contains(&raw_x) && (127..=128).contains(&raw_y) {
        return (0.0, 0.0);
    }

    let nx = (raw_x as f32 - 127.5) / 127.5;
    let mut ny = (raw_y as f32 - 127.5) / 127.5;
    if tuning.invert_y {
        ny = -ny;
    }
    let mag = (nx * nx + ny * ny).sqrt();
    if !mag.is_finite() || mag <= dz || mag < 1e-6 {
        return (0.0, 0.0);
    }

    let norm_r = ((mag - dz) / (outer - dz)).clamp(0.0, 1.0);
    let curved = match tuning.curve {
        StickCurveKind::Linear => norm_r,
        StickCurveKind::Precision => norm_r.powf(1.55),
        StickCurveKind::Dynamic => {
            // Smooth S-curve: gentle micro-aim below 0.5, crisp ramp above 0.5
            let sq = norm_r * norm_r;
            (0.45 * norm_r + 0.55 * (3.0 * sq - 2.0 * sq * norm_r)).clamp(0.0, 1.0)
        }
        StickCurveKind::Aggressive => norm_r.powf(0.72),
        StickCurveKind::Custom => {
            let g = finite_clamp(tuning.custom_gamma, 1.0, 0.4, 3.0);
            norm_r.powf(g)
        }
    };
    let anti = finite_clamp(tuning.anti_deadzone, 0.0, 0.0, 0.25);
    let final_r = (anti + (1.0 - anti) * curved).clamp(0.0, 1.0);
    let scale = final_r / mag;
    let ox = (nx * scale).clamp(-1.0, 1.0);
    let oy = (ny * scale).clamp(-1.0, 1.0);
    (
        if ox.is_finite() { ox } else { 0.0 },
        if oy.is_finite() { oy } else { 0.0 },
    )
}

/// Apply hair-trigger actuation thresholds to raw `0..=255` L2/R2 trigger pull.
/// Panic-free on `NaN`/`±Inf` tuning fields; released rest (`raw == 0`) ALWAYS returns `0`.
pub fn apply_hair_trigger(raw: u8, tuning: &HairTriggerTuning) -> u8 {
    if raw == 0 {
        return 0;
    }
    let t = raw as f32 / 255.0;
    let start = finite_clamp(tuning.start_threshold, 0.02, 0.0, 0.50);
    let ceil = finite_clamp(tuning.full_pull_ceiling, 1.0, (start + 0.05).max(0.15), 1.0);
    if t < start {
        return 0;
    }
    if tuning.instant_digital {
        return 255;
    }
    let mapped = ((t - start) / (ceil - start)).clamp(0.0, 1.0);
    (mapped * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_tuning_respects_deadzone_curves_and_neutral_snap() {
        let tuning = StickTuning {
            inner_deadzone: 0.10,
            outer_threshold: 0.95,
            anti_deadzone: 0.05,
            curve: StickCurveKind::Dynamic,
            custom_gamma: 1.0,
            invert_y: false,
        };
        assert_eq!(apply_stick_tuning(128, 128, &tuning), (0.0, 0.0));
        assert_eq!(apply_stick_tuning(135, 128, &tuning), (0.0, 0.0));
        let (x_mid, _) = apply_stick_tuning(190, 128, &tuning);
        let (x_max, _) = apply_stick_tuning(255, 128, &tuning);
        assert!(x_mid > 0.1 && x_mid < x_max);
        assert!((x_max - 1.0).abs() < 1e-4);

        // Regression: neutral (128, 128) with inner_deadzone=0.0 & anti_deadzone=0.20 must NOT drift!
        let zero_dz = StickTuning {
            inner_deadzone: 0.0,
            outer_threshold: 1.0,
            anti_deadzone: 0.20,
            curve: StickCurveKind::Linear,
            custom_gamma: 1.0,
            invert_y: false,
        };
        assert_eq!(apply_stick_tuning(128, 128, &zero_dz), (0.0, 0.0));
        assert_eq!(apply_stick_tuning(127, 128, &zero_dz), (0.0, 0.0));

        // Invert Y flips vertical axis cleanly:
        let inv = StickTuning {
            invert_y: true,
            ..StickTuning::default()
        };
        let (_, y_up) = apply_stick_tuning(128, 0, &inv);
        assert!(y_up > 0.9);
    }

    #[test]
    fn stick_and_trigger_math_never_panics_on_nan_or_inf() {
        let bad_stick = StickTuning {
            inner_deadzone: f32::NAN,
            outer_threshold: f32::NAN,
            anti_deadzone: f32::INFINITY,
            curve: StickCurveKind::Custom,
            custom_gamma: f32::NEG_INFINITY,
            invert_y: false,
        };
        for raw in [0u8, 1, 127, 128, 254, 255] {
            let (ox, oy) = apply_stick_tuning(raw, raw, &bad_stick);
            assert!(ox.is_finite() && (-1.0..=1.0).contains(&ox));
            assert!(oy.is_finite() && (-1.0..=1.0).contains(&oy));
        }

        let bad_trig = HairTriggerTuning {
            start_threshold: f32::NAN,
            full_pull_ceiling: f32::NAN,
            instant_digital: false,
        };
        assert_eq!(apply_hair_trigger(0, &bad_trig), 0);
        assert_eq!(apply_hair_trigger(255, &bad_trig), 255);
    }

    #[test]
    fn hair_trigger_zero_rest_never_fires_even_at_zero_threshold() {
        let zero_digital = HairTriggerTuning {
            start_threshold: 0.0,
            full_pull_ceiling: 0.20,
            instant_digital: true,
        };
        assert_eq!(apply_hair_trigger(0, &zero_digital), 0);
        assert_eq!(apply_hair_trigger(1, &zero_digital), 255);

        let linear = HairTriggerTuning {
            start_threshold: 0.10,
            full_pull_ceiling: 0.50,
            instant_digital: false,
        };
        assert_eq!(apply_hair_trigger(20, &linear), 0);
        assert_eq!(apply_hair_trigger(130, &linear), 255);
    }

    #[test]
    fn custom_profile_beats_builtin_in_match_process_and_enforces_bounds() {
        let mut store = ProfileStore::with_builtin_presets();
        let mut custom = ControllerProfile::preset_default();
        custom.id = "my-custom-cod-profile-with-a-very-long-identifier-exceeding-31-bytes".into();
        custom.built_in = false;
        custom.linked_executables = vec!["COD.EXE".into(), "cod.exe".into()];
        custom.remaps = vec![
            ButtonRemapEntry {
                input: RemappableInput::EdgeBlp,
                action: RemapAction::KeyboardVk(0x01), // invalid mouse VK -> stripped
            },
            ButtonRemapEntry {
                input: RemappableInput::EdgeBrp,
                action: RemapAction::KeyboardVk(0x7C), // valid F13
            },
        ];
        store.profiles.push(custom);
        store.sanitize_and_validate();

        assert_eq!(store.schema_version, CURRENT_PROFILE_SCHEMA_VERSION);
        let matched = store.match_process("cod.exe").expect("must match cod.exe");
        assert!(!matched.built_in, "custom profile must beat built-in preset");
        assert!(matched.id.len() <= MAX_PROFILE_ID_LEN);
        assert_eq!(matched.linked_executables, vec!["cod.exe".to_string()]);
        assert_eq!(matched.remaps.len(), 1);
        assert_eq!(matched.remaps[0].input, RemappableInput::EdgeBrp);
    }

    #[test]
    fn legacy_v1_profile_store_upgrades_cleanly_to_v2() {
        let legacy_json = r#"{
            "active_profile_id": "missing-id",
            "profiles": [
                { "id": "custom1", "name": "Legacy", "built_in": false, "linked_executables": ["game.exe"] }
            ]
        }"#;
        let mut store: ProfileStore = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(store.schema_version, 1);
        store.sanitize_and_validate();
        assert_eq!(store.schema_version, 2);
        assert_eq!(store.active_profile_id, "default");
        assert!(store.by_id("default").is_some());
        assert!(store.by_id("custom1").is_some());
    }

    #[test]
    fn all_11_trigger_variants_roundtrip_json() {
        let variants = [
            TriggerEffectConfig::Off,
            TriggerEffectConfig::Continuous {
                start: 10,
                force: 200,
            },
            TriggerEffectConfig::Section {
                start: 20,
                end: 180,
                force: 220,
            },
            TriggerEffectConfig::Vibration {
                frequency: 40,
                force: 180,
                start: 15,
            },
            TriggerEffectConfig::MultiZoneFeedback {
                zones: [0, 1, 2, 3, 4, 5, 6, 7, 8, 8],
            },
            TriggerEffectConfig::SlopeFeedback {
                start_zone: 1,
                end_zone: 8,
                start_strength: 2,
                end_strength: 8,
            },
            TriggerEffectConfig::Bow {
                start_zone: 1,
                end_zone: 6,
                strength: 5,
                snap_force: 7,
            },
            TriggerEffectConfig::Galloping {
                start_zone: 1,
                end_zone: 7,
                first_foot: 2,
                second_foot: 6,
                frequency: 12,
            },
            TriggerEffectConfig::Weapon {
                start_zone: 2,
                end_zone: 5,
                strength: 8,
            },
            TriggerEffectConfig::MultiZoneVibration {
                amplitudes: [0, 0, 3, 5, 8, 8, 5, 3, 0, 0],
                frequency: 35,
            },
            TriggerEffectConfig::Machine {
                start_zone: 1,
                end_zone: 9,
                amplitude_a: 3,
                amplitude_b: 7,
                frequency: 24,
                period: 4,
            },
        ];
        for v in variants {
            let s = serde_json::to_string(&v).unwrap();
            let parsed: TriggerEffectConfig = serde_json::from_str(&s).unwrap();
            assert_eq!(parsed, v);
        }
    }

    #[test]
    fn physical_xbox_always_uses_native_only() {
        assert_eq!(
            effective_virtual_mode(ControllerModel::XboxSeries, VirtualControllerMode::Xbox360),
            VirtualControllerMode::NativeOnly
        );
        assert_eq!(
            effective_virtual_mode(ControllerModel::XboxOne, VirtualControllerMode::DualShock4),
            VirtualControllerMode::NativeOnly
        );
        assert_eq!(
            effective_virtual_mode(ControllerModel::DualSense, VirtualControllerMode::Xbox360),
            VirtualControllerMode::Xbox360
        );
        assert_eq!(
            effective_virtual_mode(ControllerModel::DualSense, VirtualControllerMode::DualShock4),
            VirtualControllerMode::DualShock4
        );
    }

    #[test]
    fn per_device_bindings_resolve_and_prune_dangling_ids() {
        let mut store = ProfileStore::with_builtin_presets();
        store
            .device_profiles
            .insert("MAC:020000000001".into(), "competitive-fps".into());
        store
            .device_profiles
            .insert("MAC:020000000002".into(), "deleted-profile".into());
        store.sanitize_and_validate();
        assert_eq!(store.profile_for_device("MAC:020000000001").id, "competitive-fps");
        assert_eq!(store.profile_for_device("MAC:020000000002").id, "default");
        assert!(!store.device_profiles.contains_key("MAC:020000000002"));
    }
}
