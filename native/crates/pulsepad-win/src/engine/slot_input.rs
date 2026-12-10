//! Per-slot HID & Physical Xbox Input Worker (`engine/slot_input.rs`).
//!
//! Responsibilities:
//! - Sony HID slots: waits via `OverlappedHidHandle::read_or_wake(slot.wakes.input.0, 250 ms)`
//!   so `E-STOP` or shutdown wakes in `< 1 ms` without waiting for the next packet.
//! - Physical Xbox slots: polls `XInputGetState` at `4 ms` (`250 Hz`) using `HighResPacer`
//!   + `slot.wakes.input.0` (zero wakeups when 0 Xbox controllers are connected).
//! - Drives zero-alloc `DesktopInputProcessor`, clean-room `VirtualGamepadSession`, DSU slot feed,
//!   and wait-free rumble/jack bridges to `slot_output`.
//! - Suppresses Mute-button software toggle whenever `MuteButton` has an explicit profile remap.

use crate::dsu::{DsuSlotData, update_dsu_slot};
use crate::engine::{HighResPacer, PulsePadEngineCore};
use crate::hid::OverlappedHidHandle;
use crate::profiles::DesktopInputProcessor;
use crate::virtual_pad::{VirtualGamepadSession, is_xinput_bus_full_error};
use crate::wasapi::set_windows_default_mic_mute;
use crate::xbox::{poll_xinput_battery, poll_xinput_state};
use parking_lot::Mutex;
use pulsepad_core::{
    AudioRouteTarget, ControllerGeneration, ControllerInputState, ControllerProfile,
    MuteButtonBehavior, RemapAction, RemappableInput, buttons, effective_virtual_mode, jack_flags,
};
use pulsepad_protocol::ds4::{Ds4ParseError, parse_ds4_input};
use pulsepad_protocol::dualsense::{Ds5ParseError, parse_dualsense_input};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::WaitForSingleObject;

pub(crate) fn run_sony_input_worker(
    core: Arc<PulsePadEngineCore>,
    slot_idx: usize,
    generation: ControllerGeneration,
    mut hid_in: OverlappedHidHandle,
    dsu_slots: Arc<Mutex<[DsuSlotData; 4]>>,
    dsu_lane: Option<usize>,
) {
    let _rt_guard = crate::MmcssGuard::enter_games();
    let slot = &core.slots[slot_idx];
    let (model, transport, bt_mac, imu_cal) = {
        let m = slot.meta.read();
        (m.model, m.transport, m.bt_mac, m.imu_cal)
    };

    let mut vpad = VirtualGamepadSession::new_off();
    let mut desktop = DesktopInputProcessor::new();
    let mut rx_window_start: Option<Instant> = None;
    let mut rx_count_window = 0u32;
    let mut dropped_crc = 0u32;
    let mut prev_battery = u8::MAX;
    let mut prev_charging = u8::MAX;
    let mut prev_jack = u8::MAX;
    let mut mute_down_since: Option<Instant> = None;
    let mut mute_long_fired = false;
    let mut last_vmode_err: Option<Instant> = None;
    let mut xinput_bus_full = false;
    let mut dongle_was_disconnected = false;
    let mut last_lb_clear_seq = slot.game_lightbar_clear_seq.load(Ordering::Acquire);

    while !slot.stop.load(Ordering::Relaxed) && !core.shutting_down.load(Ordering::Relaxed) {
        if core.vigem_maintenance_active.load(Ordering::Relaxed) && vpad.is_plugged() {
            vpad.unplug();
            slot.game_rumble_packed.store(0, Ordering::Relaxed);
            slot.game_lightbar_packed.store(0, Ordering::Relaxed);
            let mut tel = slot.input_tel.lock();
            tel.virtual_output_mode = pulsepad_core::VirtualControllerMode::NativeOnly;
            tel.virtual_lane_number = 0;
            tel.xinput_bus_full = false;
            tel.game_rumble_lr = [0, 0];
            drop(tel);
            core.bump_structural_seq();
        }
        if core.emergency_stop.load(Ordering::Relaxed) {
            desktop.release_all_held();
            vpad.reset_neutral();
            slot.game_rumble_packed.store(0, Ordering::Relaxed);
            slot.game_lightbar_packed.store(0, Ordering::Relaxed);
            let mut tel = slot.input_tel.lock();
            tel.game_rumble_lr = [0, 0];
            drop(tel);
        }

        let read_res = hid_in.read_or_wake(slot.wakes.input.0, Duration::from_millis(250));
        match read_res {
            Ok(Some(raw)) => {
                let parsed: Result<Option<ControllerInputState>, ()> = if model.is_dualsense() {
                    match parse_dualsense_input(raw, model, transport, generation) {
                        Ok(st) => Ok(Some(st)),
                        Err(Ds5ParseError::MicrophoneFrameNotState) => Ok(None),
                        Err(Ds5ParseError::BadCrc) => {
                            dropped_crc = dropped_crc.saturating_add(1);
                            Err(())
                        }
                        Err(_) => Ok(None),
                    }
                } else {
                    match parse_ds4_input(raw, model, transport, generation) {
                        Ok(st) => Ok(Some(st)),
                        Err(Ds4ParseError::DongleDisconnected) => {
                            // DS4 wireless USB dongle standby: release desktop/virtual inputs without killing slot!
                            dongle_was_disconnected = true;
                            desktop.release_all_held();
                            vpad.reset_neutral();
                            Ok(None)
                        }
                        Err(Ds4ParseError::BadCrc) => {
                            dropped_crc = dropped_crc.saturating_add(1);
                            Err(())
                        }
                        Err(_) => Ok(None),
                    }
                };

                let Ok(Some(state)) = parsed else {
                    if dropped_crc > 0 {
                        slot.input_tel.lock().dropped_rx_crc = dropped_crc;
                    }
                    continue;
                };

                if dongle_was_disconnected {
                    dongle_was_disconnected = false;
                    slot.dongle_reconnect_seq.fetch_add(1, Ordering::Release);
                    slot.wakes.output.signal();
                }

                // HOT PATH FIRST: transform & submit physical input straight to ViGEmBus before
                // battery/jack, mute-button, DSU, or telemetry bookkeeping for minimum input latency!
                let profile = Arc::clone(&*slot.profile.read());
                let estop = core.emergency_stop.load(Ordering::Relaxed);
                let lb_clear_seq = slot.game_lightbar_clear_seq.load(Ordering::Acquire);
                if lb_clear_seq != last_lb_clear_seq {
                    last_lb_clear_seq = lb_clear_seq;
                    vpad.clear_game_lightbar();
                }

                let gyro_rs = desktop.process_frame(&state, &imu_cal, &profile, !estop);

                // Ensure virtual controller mode matches effective profile policy (with 3s retry backoff on driver error).
                // During ViGEmBus install/update/uninstall maintenance, keep all virtual targets unplugged.
                let desired_vmode = if core.vigem_maintenance_active.load(Ordering::Relaxed) {
                    pulsepad_core::VirtualControllerMode::NativeOnly
                } else {
                    effective_virtual_mode(model, profile.virtual_mode)
                };
                if desired_vmode != pulsepad_core::VirtualControllerMode::Xbox360 {
                    xinput_bus_full = false;
                }
                if vpad.active_mode() != desired_vmode
                    && last_vmode_err.is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
                {
                    match vpad.ensure_mode(desired_vmode) {
                        Ok(()) => {
                            last_vmode_err = None;
                            xinput_bus_full = false;
                        }
                        Err(err) => {
                            last_vmode_err = Some(Instant::now());
                            xinput_bus_full = is_xinput_bus_full_error(&err);
                        }
                    }
                    core.bump_structural_seq();
                }

                if estop {
                    vpad.reset_neutral();
                } else {
                    let _ = vpad.update_from_input(&state, &profile, gyro_rs);
                }

                let now = Instant::now();

                // Update structural flags on battery/charging/jack change
                let hp_plugged = (state.jack_status & jack_flags::HEADPHONES_PLUGGED) != 0;
                slot.jack_headphones.store(hp_plugged, Ordering::Relaxed);
                let bat_packed =
                    ((state.charging_state as u32) << 8) | (state.battery_percent as u32);
                slot.battery_packed.store(bat_packed, Ordering::Relaxed);
                if state.battery_percent != prev_battery
                    || state.charging_state != prev_charging
                    || state.jack_status != prev_jack
                {
                    let jack_changed = prev_jack != u8::MAX && state.jack_status != prev_jack;
                    let bat_changed = prev_battery != u8::MAX
                        && (state.battery_percent != prev_battery
                            || state.charging_state != prev_charging);
                    prev_battery = state.battery_percent;
                    prev_charging = state.charging_state;
                    prev_jack = state.jack_status;
                    if jack_changed || bat_changed {
                        slot.wakes.output.signal();
                    }
                    core.bump_structural_seq();
                }

                // Compute exact RX packet rate (Hz)
                rx_count_window += 1;
                let mut new_rx_hz: Option<u16> = None;
                match rx_window_start {
                    None => rx_window_start = Some(now),
                    Some(start) if now.duration_since(start) >= Duration::from_secs(1) => {
                        new_rx_hz = Some(rx_count_window.min(u16::MAX as u32) as u16);
                        rx_count_window = 0;
                        rx_window_start = Some(now);
                    }
                    _ => {}
                }

                // DualSense Mute button state machine (suppressed if user explicitly remapped MuteButton!)
                if model.is_dualsense() && !mute_button_is_remapped(&profile) {
                    let mute_held = (state.buttons & buttons::MUTE_BUTTON) != 0;
                    if mute_held {
                        match mute_down_since {
                            None => {
                                mute_down_since = Some(now);
                                mute_long_fired = false;
                            }
                            Some(down_t)
                                if !mute_long_fired
                                    && now.duration_since(down_t) >= Duration::from_millis(800) =>
                            {
                                mute_long_fired = true;
                                let mut ov = slot.overrides.lock();
                                ov.all_audio_muted = !ov.all_audio_muted;
                                if ov.all_audio_muted {
                                    ov.software_mic_muted = true;
                                }
                                slot.wakes.output.signal();
                            }
                            _ => {}
                        }
                    } else if mute_down_since.take().is_some() && !mute_long_fired {
                        match profile.audio.mute_behavior {
                            MuteButtonBehavior::ToggleAudioDestination => {
                                let mut ov = slot.overrides.lock();
                                let cur = ov.route_override.unwrap_or(profile.audio.route);
                                ov.route_override = Some(match cur {
                                    AudioRouteTarget::ForceSpeaker => {
                                        AudioRouteTarget::ForceHeadsetJack
                                    }
                                    _ => AudioRouteTarget::ForceSpeaker,
                                });
                            }
                            MuteButtonBehavior::SyncWindowsDefaultMic => {
                                let new_mic_muted = {
                                    let mut ov = slot.overrides.lock();
                                    ov.software_mic_muted = !ov.software_mic_muted;
                                    if !ov.software_mic_muted {
                                        ov.all_audio_muted = false;
                                    }
                                    ov.software_mic_muted
                                };
                                // Offload COM endpoint volume toggle so controller input never stalls!
                                let _ = std::thread::Builder::new()
                                    .name("pulsepad-mic-mute".into())
                                    .spawn(move || {
                                        let _ = set_windows_default_mic_mute(new_mic_muted);
                                    });
                            }
                            MuteButtonBehavior::Ps5DefaultShortLong => {
                                let mut ov = slot.overrides.lock();
                                ov.software_mic_muted = !ov.software_mic_muted;
                                if !ov.software_mic_muted {
                                    ov.all_audio_muted = false;
                                }
                            }
                        }
                        slot.wakes.output.signal();
                    }
                } else {
                    mute_down_since = None;
                    mute_long_fired = false;
                }

                let fb = if estop || !profile.virtual_rumble_passthrough {
                    Default::default()
                } else {
                    vpad.latest_game_feedback()
                };
                let packed = ((fb.rumble_left as u32) << 8) | (fb.rumble_right as u32);
                let prev_packed = slot.game_rumble_packed.swap(packed, Ordering::Relaxed);
                let lb_packed = match fb.lightbar_rgb {
                    Some([r, g, b]) => {
                        0x0100_0000u32 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
                    }
                    None => 0u32,
                };
                let prev_lb = slot.game_lightbar_packed.swap(lb_packed, Ordering::Relaxed);
                if packed != prev_packed || lb_packed != prev_lb {
                    // Signals ONLY `slot.wakes.output` (idle workers), NEVER `estop_wake` / `HighResPacer`!
                    slot.wakes.output.signal();
                }

                if let Some(lane) = dsu_lane {
                    update_dsu_slot(&dsu_slots, lane, bt_mac, Some(state), imu_cal);
                }

                {
                    let mut tel = slot.input_tel.lock();
                    tel.completeness = state.completeness;
                    tel.input = Some(state);
                    tel.dropped_rx_crc = dropped_crc;
                    if let Some(hz) = new_rx_hz {
                        tel.rx_hz = hz;
                    }
                    tel.virtual_output_mode = vpad.active_mode();
                    tel.virtual_lane_number = vpad.bus_slot_number();
                    tel.xinput_bus_full = xinput_bus_full;
                    tel.game_rumble_lr = [fb.rumble_left, fb.rumble_right];
                }
            }
            Ok(None) => {
                // Woken by E-STOP / profile update / maintenance / 250 ms idle timeout — sync virtual mode if changed!
                let profile = Arc::clone(&*slot.profile.read());
                let desired_vmode = if core.vigem_maintenance_active.load(Ordering::Relaxed) {
                    pulsepad_core::VirtualControllerMode::NativeOnly
                } else {
                    effective_virtual_mode(model, profile.virtual_mode)
                };
                if desired_vmode != pulsepad_core::VirtualControllerMode::Xbox360 {
                    xinput_bus_full = false;
                }
                if vpad.active_mode() != desired_vmode
                    && last_vmode_err.is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
                {
                    match vpad.ensure_mode(desired_vmode) {
                        Ok(()) => {
                            last_vmode_err = None;
                            xinput_bus_full = false;
                        }
                        Err(err) => {
                            last_vmode_err = Some(Instant::now());
                            xinput_bus_full = is_xinput_bus_full_error(&err);
                        }
                    }
                    let mut tel = slot.input_tel.lock();
                    tel.virtual_output_mode = vpad.active_mode();
                    tel.virtual_lane_number = vpad.bus_slot_number();
                    tel.xinput_bus_full = xinput_bus_full;
                    core.bump_structural_seq();
                }
            }
            Err(e) if e.is_fatal_disconnect() => {
                break;
            }
            Err(_) => {
                // Bounded 10 ms backoff on transient non-disconnect HID read error (prevents hot spin!)
                let _ = unsafe { WaitForSingleObject(slot.wakes.input.0, 10) };
            }
        }
    }

    desktop.release_all_held();
    vpad.unplug();
    slot.game_rumble_packed.store(0, Ordering::Relaxed);
    if let Some(lane) = dsu_lane {
        update_dsu_slot(&dsu_slots, lane, bt_mac, None, imu_cal);
    }
}

pub(crate) fn run_xbox_input_worker(
    core: Arc<PulsePadEngineCore>,
    slot_idx: usize,
    generation: ControllerGeneration,
    xinput_idx: u32,
) {
    let _rt_guard = crate::MmcssGuard::enter_games();
    let slot = &core.slots[slot_idx];
    let (model, transport) = {
        let m = slot.meta.read();
        (m.model, m.transport)
    };

    let mut vpad = VirtualGamepadSession::new_off();
    let mut desktop = DesktopInputProcessor::new();
    let mut pacer = HighResPacer::new(Duration::from_millis(4)); // Exact 250 Hz high-res polling!
    let mut rx_window_start: Option<Instant> = None;
    let mut rx_count = 0u32;
    let mut last_batt_poll: Option<Instant> = None;
    let mut batt_pct = 0u8;
    let mut batt_chg = 3u8;
    let mut consecutive_misses = 0u32;

    while !slot.stop.load(Ordering::Relaxed) && !core.shutting_down.load(Ordering::Relaxed) {
        if core.vigem_maintenance_active.load(Ordering::Relaxed) && vpad.is_plugged() {
            vpad.unplug();
            slot.game_rumble_packed.store(0, Ordering::Relaxed);
            slot.game_lightbar_packed.store(0, Ordering::Relaxed);
            let mut tel = slot.input_tel.lock();
            tel.virtual_output_mode = pulsepad_core::VirtualControllerMode::NativeOnly;
            tel.virtual_lane_number = 0;
            tel.xinput_bus_full = false;
            tel.game_rumble_lr = [0, 0];
            drop(tel);
            core.bump_structural_seq();
        }
        let now = Instant::now();
        if last_batt_poll.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(5)) {
            last_batt_poll = Some(now);
            let (new_pct, new_chg) = poll_xinput_battery(xinput_idx);
            if new_pct != batt_pct || new_chg != batt_chg {
                batt_pct = new_pct;
                batt_chg = new_chg;
                core.bump_structural_seq();
            }
        }

        let Some(state) = poll_xinput_state(
            xinput_idx,
            model,
            transport,
            generation,
            batt_pct,
            batt_chg,
        ) else {
            consecutive_misses += 1;
            if consecutive_misses >= 10 {
                break;
            }
            let _ = unsafe { WaitForSingleObject(slot.wakes.input.0, 20) };
            continue;
        };
        consecutive_misses = 0;

        rx_count += 1;
        let mut new_rx_hz: Option<u16> = None;
        match rx_window_start {
            None => rx_window_start = Some(now),
            Some(start) if now.duration_since(start) >= Duration::from_secs(1) => {
                new_rx_hz = Some(rx_count.min(u16::MAX as u32) as u16);
                rx_count = 0;
                rx_window_start = Some(now);
            }
            _ => {}
        }

        let profile = Arc::clone(&*slot.profile.read());
        let estop = core.emergency_stop.load(Ordering::Relaxed);
        let gyro_rs = desktop.process_frame(&state, &Default::default(), &profile, !estop);

        // Physical Xbox defaults to NativeOnly under shared Xbox360 presets (zero double-input!)
        // and stays unplugged during ViGEmBus driver maintenance.
        let desired_vmode = if core.vigem_maintenance_active.load(Ordering::Relaxed) {
            pulsepad_core::VirtualControllerMode::NativeOnly
        } else {
            effective_virtual_mode(model, profile.virtual_mode)
        };
        if vpad.active_mode() != desired_vmode {
            let _ = vpad.ensure_mode(desired_vmode);
            core.bump_structural_seq();
        }
        if estop {
            vpad.reset_neutral();
        } else {
            let _ = vpad.update_from_input(&state, &profile, gyro_rs);
        }

        let fb = if estop || !profile.virtual_rumble_passthrough {
            Default::default()
        } else {
            vpad.latest_game_feedback()
        };
        let packed = ((fb.rumble_left as u32) << 8) | (fb.rumble_right as u32);
        let prev_packed = slot.game_rumble_packed.swap(packed, Ordering::Relaxed);
        if packed != prev_packed {
            slot.wakes.output.signal();
        }

        {
            let mut tel = slot.input_tel.lock();
            tel.completeness = state.completeness;
            tel.input = Some(state);
            if let Some(hz) = new_rx_hz {
                tel.rx_hz = hz;
            }
            tel.virtual_output_mode = vpad.active_mode();
            // Physical Xbox owns its native XInput lane (`X1..X4`) unless overridden by Virtual DS4!
            tel.virtual_lane_number = if vpad.is_plugged() {
                vpad.bus_slot_number()
            } else {
                (xinput_idx as u8).saturating_add(1)
            };
            tel.xinput_bus_full = false;
            tel.game_rumble_lr = [fb.rumble_left, fb.rumble_right];
        }

        // Exact 250 Hz (4 ms) high-res pacing, instantly interruptible by E-STOP or shutdown!
        let _ = pacer.wait_next_or_wake(Some(slot.wakes.input.0));
    }

    desktop.release_all_held();
    vpad.unplug();
    slot.game_rumble_packed.store(0, Ordering::Relaxed);
}

fn mute_button_is_remapped(profile: &ControllerProfile) -> bool {
    profile
        .remaps
        .iter()
        .any(|r| r.input == RemappableInput::MuteButton && r.action != RemapAction::Default)
}
