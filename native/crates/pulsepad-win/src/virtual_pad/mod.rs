//! Unified virtual gamepad facade (`VirtualGamepadSession`) backed by our clean-room
//! WHQL **ViGEmBus** overlapped IOCTL client (`Xbox 360` + `USB DualShock 4`, both with
//! bidirectional game rumble callbacks).
//!
//! Strictly 1:1 input translation (ZERO macros, ZERO rapid-fire, ZERO recoil/aim scripts),
//! zero heap allocations on the 250+ Hz input hot path, and full analog trigger suppression
//! whenever `L2Digital`/`R2Digital` is remapped or disabled.

pub mod vigem;

pub use vigem::{
    Ds4Report, Ds4ReportEx, SubmitOutcome, XusbReport, is_xinput_bus_full_error,
    probe_vigem_installed,
};

use pulsepad_core::{
    ControllerInputState, ControllerProfile, RemapAction, RemappableInput, VirtualControllerMode,
    apply_hair_trigger, apply_stick_tuning, buttons,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use vigem::{FeedbackAtomics, ViGEmDs4Target, ViGEmX360Target};

/// Latest bidirectional force-feedback packet pushed by a PC game to our virtual controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtualGameFeedback {
    pub rumble_left: u8,
    pub rumble_right: u8,
    /// Optional DS4 game lightbar RGB override when emulating Virtual DualShock 4.
    pub lightbar_rgb: Option<[u8; 3]>,
}

/// Active virtual gamepad plugged into ViGEmBus for one physical controller slot.
pub struct VirtualGamepadSession {
    mode: VirtualControllerMode,
    target: ActiveTarget,
    feedback: Arc<FeedbackAtomics>,
    last_xusb: Option<XusbReport>,
    last_ds4_ex: Option<Ds4ReportEx>,
    ds4_frame_counter: u8,
    ds4_touch_packet_counter: u8,
    last_submit_at: Option<Instant>,
}

enum ActiveTarget {
    Off,
    ViGEmX360(ViGEmX360Target),
    ViGEmDs4(ViGEmDs4Target),
}

impl VirtualGamepadSession {
    pub fn new_off() -> Self {
        Self {
            mode: VirtualControllerMode::NativeOnly,
            target: ActiveTarget::Off,
            feedback: Arc::new(FeedbackAtomics::default()),
            last_xusb: None,
            last_ds4_ex: None,
            ds4_frame_counter: 0,
            ds4_touch_packet_counter: 0,
            last_submit_at: None,
        }
    }

    pub fn active_mode(&self) -> VirtualControllerMode {
        self.mode
    }

    pub fn is_plugged(&self) -> bool {
        !matches!(self.target, ActiveTarget::Off)
    }

    /// 1-based OS output bus lane (`1..=4` for Xbox 360 `X1..X4`, `1..=8` for DualShock 4 `DS1..DS8`, `0` when Native/Off).
    pub fn bus_slot_number(&self) -> u8 {
        match &self.target {
            ActiveTarget::Off => 0,
            ActiveTarget::ViGEmX360(pad) => pad.bus_slot_number(),
            ActiveTarget::ViGEmDs4(pad) => pad.bus_slot_number(),
        }
    }

    /// True if a plugged Virtual DualShock 4 target is delivering 71-byte extended IMU/touchpad reports.
    pub fn is_ds4_extended_active(&self) -> bool {
        match &self.target {
            ActiveTarget::ViGEmDs4(pad) => pad.is_extended_mode_active(),
            _ => false,
        }
    }

    /// Switch the virtual controller target cleanly (unplugging any prior target before plugging the new one).
    pub fn ensure_mode(&mut self, desired: VirtualControllerMode) -> Result<(), String> {
        if self.mode == desired {
            return Ok(());
        }
        self.unplug();
        if desired == VirtualControllerMode::NativeOnly {
            return Ok(());
        }
        self.feedback.store(0, 0);
        self.feedback.clear_lightbar();

        match desired {
            VirtualControllerMode::NativeOnly => Ok(()),
            VirtualControllerMode::Xbox360 => {
                let target = ViGEmX360Target::plugin(Arc::clone(&self.feedback))?;
                self.target = ActiveTarget::ViGEmX360(target);
                self.mode = VirtualControllerMode::Xbox360;
                Ok(())
            }
            VirtualControllerMode::DualShock4 => {
                let target = ViGEmDs4Target::plugin(Arc::clone(&self.feedback))?;
                self.target = ActiveTarget::ViGEmDs4(target);
                self.mode = VirtualControllerMode::DualShock4;
                Ok(())
            }
        }
    }

    /// Push one physical controller input frame (transformed by `profile` + optional gyro right-stick delta)
    /// into the plugged virtual gamepad. Zero heap allocations.
    pub fn update_from_input(
        &mut self,
        input: &ControllerInputState,
        profile: &ControllerProfile,
        gyro_rs_delta: (f32, f32),
    ) -> Result<(), String> {
        if matches!(self.target, ActiveTarget::Off) {
            return Ok(());
        }
        let mapped = evaluate_virtual_state(input, profile, gyro_rs_delta);
        self.submit_evaluated(&mapped, Some(input), false)
    }

    /// Immediately zero all buttons, sticks, and triggers on the active virtual gamepad (used on E-STOP).
    pub fn reset_neutral(&mut self) {
        let neutral = EvaluatedVirtualState::default();
        let _ = self.submit_evaluated(&neutral, None, true);
    }

    fn submit_evaluated(
        &mut self,
        mapped: &EvaluatedVirtualState,
        raw_input: Option<&ControllerInputState>,
        force: bool,
    ) -> Result<(), String> {
        let heartbeat_due = self
            .last_submit_at
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
        match &mut self.target {
            ActiveTarget::Off => Ok(()),
            ActiveTarget::ViGEmX360(pad) => {
                let rep = build_xbox360_report(mapped);
                if !force && !heartbeat_due && self.last_xusb == Some(rep) {
                    return Ok(());
                }
                if pad.submit(rep)? == SubmitOutcome::Delivered {
                    self.last_xusb = Some(rep);
                    self.last_submit_at = Some(Instant::now());
                }
                Ok(())
            }
            ActiveTarget::ViGEmDs4(pad) => {
                let rep = build_ds4_report_ex(
                    mapped,
                    raw_input,
                    self.ds4_frame_counter,
                    self.ds4_touch_packet_counter,
                );
                // Compare ignoring the 6-bit frame counter & timestamp so idle pads skip redundant submits.
                let same_as_last = self.last_ds4_ex.is_some_and(|prev| {
                    prev.thumb_lx == rep.thumb_lx
                        && prev.thumb_ly == rep.thumb_ly
                        && prev.thumb_rx == rep.thumb_rx
                        && prev.thumb_ry == rep.thumb_ry
                        && prev.buttons_le == rep.buttons_le
                        && (prev.special & 0x03) == (rep.special & 0x03)
                        && prev.trigger_l == rep.trigger_l
                        && prev.trigger_r == rep.trigger_r
                        && prev.gyro_x_le == rep.gyro_x_le
                        && prev.gyro_y_le == rep.gyro_y_le
                        && prev.gyro_z_le == rep.gyro_z_le
                        && prev.accel_x_le == rep.accel_x_le
                        && prev.accel_y_le == rep.accel_y_le
                        && prev.accel_z_le == rep.accel_z_le
                        && prev.current_touch[1..] == rep.current_touch[1..]
                });
                if !force && !heartbeat_due && same_as_last {
                    return Ok(());
                }
                if pad.submit_ex(rep)? == SubmitOutcome::Delivered {
                    self.ds4_frame_counter = self.ds4_frame_counter.wrapping_add(1) & 0x3F;
                    if raw_input.is_some_and(|r| r.touches.iter().any(|t| t.active)) {
                        self.ds4_touch_packet_counter =
                            self.ds4_touch_packet_counter.wrapping_add(1);
                    }
                    self.last_ds4_ex = Some(rep);
                    self.last_submit_at = Some(Instant::now());
                }
                Ok(())
            }
        }
    }

    /// Latest rumble + optional DS4 lightbar pushed by the running PC game via ViGEmBus.
    pub fn latest_game_feedback(&self) -> VirtualGameFeedback {
        let (left, right) = self.feedback.load();
        VirtualGameFeedback {
            rumble_left: left,
            rumble_right: right,
            lightbar_rgb: self.feedback.load_lightbar(),
        }
    }

    /// Clear any latched Virtual DS4 game lightbar color so an explicit user LED edit takes effect immediately.
    pub fn clear_game_lightbar(&self) {
        self.feedback.clear_lightbar();
    }

    pub fn unplug(&mut self) {
        let old = std::mem::replace(&mut self.target, ActiveTarget::Off);
        match old {
            ActiveTarget::Off => {}
            ActiveTarget::ViGEmX360(mut pad) => pad.unplug(),
            ActiveTarget::ViGEmDs4(mut pad) => pad.unplug(),
        }
        self.mode = VirtualControllerMode::NativeOnly;
        self.feedback.store(0, 0);
        self.feedback.clear_lightbar();
        self.last_xusb = None;
        self.last_ds4_ex = None;
        self.last_submit_at = None;
    }
}

impl Drop for VirtualGamepadSession {
    fn drop(&mut self) {
        self.unplug();
    }
}

/// Intermediate normalized virtual gamepad state after deadzones, curves, hair-triggers,
/// gyro-to-stick blend, and 1:1 button remapping.
#[derive(Clone, Copy, Debug, Default)]
pub struct EvaluatedVirtualState {
    pub buttons: u32,
    pub lx: f32,
    pub ly: f32,
    pub rx: f32,
    pub ry: f32,
    pub l2: u8,
    pub r2: u8,
}

fn find_remap(profile: &ControllerProfile, phys: RemappableInput) -> RemapAction {
    profile
        .remaps
        .iter()
        .find(|r| r.input == phys)
        .map(|r| r.action)
        .unwrap_or(RemapAction::Default)
}

/// Pure, zero-allocation 1:1 input evaluator.
pub fn evaluate_virtual_state(
    input: &ControllerInputState,
    profile: &ControllerProfile,
    gyro_rs_delta: (f32, f32),
) -> EvaluatedVirtualState {
    let (lx, ly) = apply_stick_tuning(input.lx, input.ly, &profile.left_stick);
    let (mut rx, mut ry) = apply_stick_tuning(input.rx, input.ry, &profile.right_stick);
    let gx = if gyro_rs_delta.0.is_finite() {
        gyro_rs_delta.0
    } else {
        0.0
    };
    let gy = if gyro_rs_delta.1.is_finite() {
        gyro_rs_delta.1
    } else {
        0.0
    };
    rx = (rx + gx).clamp(-1.0, 1.0);
    ry = (ry + gy).clamp(-1.0, 1.0);

    let l2_remap = find_remap(profile, RemappableInput::L2Digital);
    let r2_remap = find_remap(profile, RemappableInput::R2Digital);

    let suppress_analog_l2 = !matches!(
        l2_remap,
        RemapAction::Default | RemapAction::GamepadButton(RemappableInput::L2Digital)
    );
    let suppress_analog_r2 = !matches!(
        r2_remap,
        RemapAction::Default | RemapAction::GamepadButton(RemappableInput::R2Digital)
    );

    let mut l2 = if suppress_analog_l2 {
        0
    } else {
        apply_hair_trigger(input.l2, &profile.left_hair_trigger)
    };
    let mut r2 = if suppress_analog_r2 {
        0
    } else {
        apply_hair_trigger(input.r2, &profile.right_hair_trigger)
    };

    let mut out_buttons = 0u32;
    let mut stack_buf = [RemappableInput::Cross; 26];
    let count = collect_pressed_physical(input, &mut stack_buf);

    for &phys in &stack_buf[..count] {
        let action = find_remap(profile, phys);
        match action {
            RemapAction::Default => {
                out_buttons |= remappable_to_bit(phys);
            }
            RemapAction::GamepadButton(dst) => {
                if dst == RemappableInput::L2Digital {
                    l2 = 255;
                } else if dst == RemappableInput::R2Digital {
                    r2 = 255;
                }
                out_buttons |= remappable_to_bit(dst);
            }
            RemapAction::Disabled
            | RemapAction::KeyboardVk(_)
            | RemapAction::MouseButton(_)
            | RemapAction::MediaKey(_) => {}
        }
    }

    if l2 > 20 {
        out_buttons |= buttons::L2_DIGITAL;
    }
    if r2 > 20 {
        out_buttons |= buttons::R2_DIGITAL;
    }

    EvaluatedVirtualState {
        buttons: out_buttons,
        lx,
        ly,
        rx,
        ry,
        l2,
        r2,
    }
}

fn collect_pressed_physical(
    input: &ControllerInputState,
    out: &mut [RemappableInput; 26],
) -> usize {
    let b = input.buttons;
    let checks: [(u32, RemappableInput); 21] = [
        (buttons::CROSS, RemappableInput::Cross),
        (buttons::CIRCLE, RemappableInput::Circle),
        (buttons::SQUARE, RemappableInput::Square),
        (buttons::TRIANGLE, RemappableInput::Triangle),
        (buttons::L1, RemappableInput::L1),
        (buttons::R1, RemappableInput::R1),
        (buttons::L3, RemappableInput::L3),
        (buttons::R3, RemappableInput::R3),
        (buttons::SHARE_CREATE, RemappableInput::CreateShare),
        (buttons::OPTIONS, RemappableInput::Options),
        (buttons::PS, RemappableInput::PsButton),
        (buttons::MUTE_BUTTON, RemappableInput::MuteButton),
        (buttons::DPAD_UP, RemappableInput::DpadUp),
        (buttons::DPAD_DOWN, RemappableInput::DpadDown),
        (buttons::DPAD_LEFT, RemappableInput::DpadLeft),
        (buttons::DPAD_RIGHT, RemappableInput::DpadRight),
        (buttons::EDGE_FN_L, RemappableInput::EdgeFnL),
        (buttons::EDGE_FN_R, RemappableInput::EdgeFnR),
        (buttons::EDGE_BLP, RemappableInput::EdgeBlp),
        (buttons::EDGE_BRP, RemappableInput::EdgeBrp),
        (buttons::XBOX_SHARE, RemappableInput::XboxShare),
    ];
    let mut n = 0usize;
    for (mask, btn) in checks {
        if (b & mask) != 0 && n < out.len() {
            out[n] = btn;
            n += 1;
        }
    }
    if (input.l2 > 32 || (b & buttons::L2_DIGITAL) != 0) && n < out.len() {
        out[n] = RemappableInput::L2Digital;
        n += 1;
    }
    if (input.r2 > 32 || (b & buttons::R2_DIGITAL) != 0) && n < out.len() {
        out[n] = RemappableInput::R2Digital;
        n += 1;
    }
    if (b & buttons::TOUCHPAD_CLICK) != 0 && n < out.len() {
        out[n] = RemappableInput::TouchpadClick;
        n += 1;
        if let Some(t) = input.touches.iter().find(|t| t.active)
            && n < out.len()
        {
            out[n] = if t.x < 960 {
                RemappableInput::TouchpadLeft
            } else {
                RemappableInput::TouchpadRight
            };
            n += 1;
        }
    }
    n
}

fn remappable_to_bit(p: RemappableInput) -> u32 {
    match p {
        RemappableInput::Cross => buttons::CROSS,
        RemappableInput::Circle => buttons::CIRCLE,
        RemappableInput::Square => buttons::SQUARE,
        RemappableInput::Triangle => buttons::TRIANGLE,
        RemappableInput::L1 => buttons::L1,
        RemappableInput::R1 => buttons::R1,
        RemappableInput::L2Digital => buttons::L2_DIGITAL,
        RemappableInput::R2Digital => buttons::R2_DIGITAL,
        RemappableInput::L3 => buttons::L3,
        RemappableInput::R3 => buttons::R3,
        RemappableInput::CreateShare => buttons::SHARE_CREATE,
        RemappableInput::Options => buttons::OPTIONS,
        RemappableInput::PsButton => buttons::PS,
        RemappableInput::TouchpadClick
        | RemappableInput::TouchpadLeft
        | RemappableInput::TouchpadRight => buttons::TOUCHPAD_CLICK,
        RemappableInput::MuteButton => buttons::MUTE_BUTTON,
        RemappableInput::DpadUp => buttons::DPAD_UP,
        RemappableInput::DpadDown => buttons::DPAD_DOWN,
        RemappableInput::DpadLeft => buttons::DPAD_LEFT,
        RemappableInput::DpadRight => buttons::DPAD_RIGHT,
        RemappableInput::EdgeFnL => buttons::EDGE_FN_L,
        RemappableInput::EdgeFnR => buttons::EDGE_FN_R,
        RemappableInput::EdgeBlp => buttons::EDGE_BLP,
        RemappableInput::EdgeBrp => buttons::EDGE_BRP,
        RemappableInput::XboxShare => buttons::XBOX_SHARE,
    }
}

pub fn build_xbox360_report(st: &EvaluatedVirtualState) -> XusbReport {
    let b = st.buttons;
    let mut xb = 0u16;
    if (b & buttons::DPAD_UP) != 0 { xb |= 0x0001; }
    if (b & buttons::DPAD_DOWN) != 0 { xb |= 0x0002; }
    if (b & buttons::DPAD_LEFT) != 0 { xb |= 0x0004; }
    if (b & buttons::DPAD_RIGHT) != 0 { xb |= 0x0008; }
    if (b & buttons::OPTIONS) != 0 { xb |= 0x0010; }
    if (b & buttons::SHARE_CREATE) != 0 { xb |= 0x0020; }
    if (b & buttons::L3) != 0 { xb |= 0x0040; }
    if (b & buttons::R3) != 0 { xb |= 0x0080; }
    if (b & buttons::L1) != 0 { xb |= 0x0100; }
    if (b & buttons::R1) != 0 { xb |= 0x0200; }
    if (b & buttons::PS) != 0 { xb |= 0x0400; }
    if (b & buttons::CROSS) != 0 { xb |= 0x1000; }
    if (b & buttons::CIRCLE) != 0 { xb |= 0x2000; }
    if (b & buttons::SQUARE) != 0 { xb |= 0x4000; }
    if (b & buttons::TRIANGLE) != 0 { xb |= 0x8000; }

    let to_i16 = |v: f32| {
        (v.clamp(-1.0, 1.0) * 32767.0)
            .round()
            .clamp(-32768.0, 32767.0) as i16
    };
    XusbReport {
        buttons: xb,
        left_trigger: st.l2,
        right_trigger: st.r2,
        thumb_lx: to_i16(st.lx),
        thumb_ly: to_i16(-st.ly), // XInput +Y is UP (inverse of HID +DOWN)
        thumb_rx: to_i16(st.rx),
        thumb_ry: to_i16(-st.ry),
    }
}

pub fn build_ds4_report(st: &EvaluatedVirtualState) -> Ds4Report {
    let b = st.buttons;
    let dpad_nibble: u16 = match (
        (b & buttons::DPAD_UP) != 0,
        (b & buttons::DPAD_RIGHT) != 0,
        (b & buttons::DPAD_DOWN) != 0,
        (b & buttons::DPAD_LEFT) != 0,
    ) {
        (true, false, false, false) => 0,
        (true, true, false, false) => 1,
        (false, true, false, false) => 2,
        (false, true, true, false) => 3,
        (false, false, true, false) => 4,
        (false, false, true, true) => 5,
        (false, false, false, true) => 6,
        (true, false, false, true) => 7,
        _ => 8,
    };

    let mut raw = dpad_nibble;
    if (b & buttons::SQUARE) != 0 { raw |= 1 << 4; }
    if (b & buttons::CROSS) != 0 { raw |= 1 << 5; }
    if (b & buttons::CIRCLE) != 0 { raw |= 1 << 6; }
    if (b & buttons::TRIANGLE) != 0 { raw |= 1 << 7; }
    if (b & buttons::L1) != 0 { raw |= 1 << 8; }
    if (b & buttons::R1) != 0 { raw |= 1 << 9; }
    if (b & buttons::L2_DIGITAL) != 0 { raw |= 1 << 10; }
    if (b & buttons::R2_DIGITAL) != 0 { raw |= 1 << 11; }
    if (b & buttons::SHARE_CREATE) != 0 { raw |= 1 << 12; }
    if (b & buttons::OPTIONS) != 0 { raw |= 1 << 13; }
    if (b & buttons::L3) != 0 { raw |= 1 << 14; }
    if (b & buttons::R3) != 0 { raw |= 1 << 15; }

    let mut special = 0u8;
    if (b & buttons::PS) != 0 { special |= 0x01; }
    if (b & buttons::TOUCHPAD_CLICK) != 0 { special |= 0x02; }

    let to_u8 = |v: f32| ((v.clamp(-1.0, 1.0) * 127.5) + 127.5).round().clamp(0.0, 255.0) as u8;
    Ds4Report {
        thumb_lx: to_u8(st.lx),
        thumb_ly: to_u8(st.ly),
        thumb_rx: to_u8(st.rx),
        thumb_ry: to_u8(st.ry),
        buttons: raw,
        special,
        trigger_l: st.l2,
        trigger_r: st.r2,
    }
}

/// Build an extended 63-byte DualShock 4 report carrying real multitouch contacts, 6-axis IMU
/// gyro/accelerometer, and battery level for ViGEmBus `IOCTL_DS4_SUBMIT_REPORT_EX`.
pub fn build_ds4_report_ex(
    st: &EvaluatedVirtualState,
    raw_input: Option<&ControllerInputState>,
    frame_counter: u8,
    touch_packet_counter: u8,
) -> Ds4ReportEx {
    let basic = build_ds4_report(st);
    let mut ex = Ds4ReportEx {
        thumb_lx: basic.thumb_lx,
        thumb_ly: basic.thumb_ly,
        thumb_rx: basic.thumb_rx,
        thumb_ry: basic.thumb_ry,
        buttons_le: basic.buttons.to_le_bytes(),
        special: (basic.special & 0x03) | ((frame_counter & 0x3F) << 2),
        trigger_l: basic.trigger_l,
        trigger_r: basic.trigger_r,
        ..Default::default()
    };

    if let Some(inp) = raw_input {
        let ts16 = (inp.sensor_timestamp & 0xFFFF) as u16;
        ex.timestamp_le = ts16.to_le_bytes();
        let lvl_0_10 = ((inp.battery_percent as u16 + 5) / 10).min(10) as u8;
        ex.battery_lvl = inp.battery_percent;
        ex.battery_lvl_special = 0x10 | lvl_0_10; // USB-wired virtual DS4 + real battery level
        ex.gyro_x_le = inp.gyro[0].to_le_bytes();
        ex.gyro_y_le = inp.gyro[1].to_le_bytes();
        ex.gyro_z_le = inp.gyro[2].to_le_bytes();
        ex.accel_x_le = inp.accel[0].to_le_bytes();
        ex.accel_y_le = inp.accel[1].to_le_bytes();
        ex.accel_z_le = inp.accel[2].to_le_bytes();

        let is_ds5 = inp.model.is_dualsense();
        let pack_touch = |t: pulsepad_core::TouchContact| -> [u8; 4] {
            let id_byte = if t.active {
                t.tracking_id & 0x7F
            } else {
                0x80 | (t.tracking_id & 0x7F)
            };
            let x = t.x.min(1919);
            // DS4 touchpad Y coordinate range is 0..=942 (DualSense is 0..=1079 -> scale proportionally).
            let y = if is_ds5 {
                (((t.y.min(1079) as u32) * 942) / 1079) as u16
            } else {
                t.y.min(942)
            };
            [
                id_byte,
                (x & 0xFF) as u8,
                (((x >> 8) & 0x0F) as u8) | (((y & 0x0F) as u8) << 4),
                ((y >> 4) & 0xFF) as u8,
            ]
        };
        let t0 = pack_touch(inp.touches[0]);
        let t1 = pack_touch(inp.touches[1]);
        ex.touch_packets_n = 1;
        ex.current_touch = [
            touch_packet_counter,
            t0[0],
            t0[1],
            t0[2],
            t0[3],
            t1[0],
            t1[1],
            t1[2],
            t1[3],
        ];
    }
    ex
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulsepad_core::{
        ButtonRemapEntry, ControllerGeneration, ControllerModel, ControllerTransport,
    };

    #[test]
    fn xbox360_mapping_inverts_y_axis_and_maps_buttons_1_to_1() {
        let mut input = ControllerInputState::neutral(
            ControllerModel::DualSense,
            ControllerTransport::Bluetooth,
            ControllerGeneration(1),
        );
        input.buttons = buttons::CROSS | buttons::L1 | buttons::DPAD_UP;
        input.ly = 0;
        input.r2 = 200;

        let profile = ControllerProfile::preset_default();
        let eval = evaluate_virtual_state(&input, &profile, (0.0, 0.0));
        let xb = build_xbox360_report(&eval);
        assert_ne!(xb.buttons & 0x1000, 0); // A
        assert_ne!(xb.buttons & 0x0100, 0); // LB
        assert_ne!(xb.buttons & 0x0001, 0); // UP
        assert!(xb.thumb_ly > 30_000, "Expected +Y UP, got {}", xb.thumb_ly);
        assert!((198..=200).contains(&xb.right_trigger));
    }

    #[test]
    fn l2_r2_remaps_suppress_analog_triggers_and_edge_paddles_remap() {
        let mut input = ControllerInputState::neutral(
            ControllerModel::DualSenseEdge,
            ControllerTransport::Bluetooth,
            ControllerGeneration(1),
        );
        input.l2 = 220;
        input.buttons = buttons::EDGE_BLP;

        let mut profile = ControllerProfile::preset_default();
        profile.remaps = vec![
            ButtonRemapEntry {
                input: RemappableInput::L2Digital,
                action: RemapAction::GamepadButton(RemappableInput::L1),
            },
            ButtonRemapEntry {
                input: RemappableInput::EdgeBlp,
                action: RemapAction::GamepadButton(RemappableInput::Cross),
            },
        ];

        let eval = evaluate_virtual_state(&input, &profile, (0.0, 0.0));
        assert_eq!(eval.l2, 0, "Remapped L2 must suppress analog L2 trigger");
        assert_eq!(eval.buttons & buttons::L2_DIGITAL, 0);
        assert_ne!(eval.buttons & buttons::L1, 0);
        assert_ne!(eval.buttons & buttons::CROSS, 0);
    }

    #[test]
    fn cod_preset_applies_hair_trigger() {
        let mut input = ControllerInputState::neutral(
            ControllerModel::DualSense,
            ControllerTransport::Bluetooth,
            ControllerGeneration(1),
        );
        input.r2 = 55;
        let profile = ControllerProfile::preset_competitive_fps();
        let eval = evaluate_virtual_state(&input, &profile, (0.0, 0.0));
        assert_eq!(eval.r2, 255);
    }
}
