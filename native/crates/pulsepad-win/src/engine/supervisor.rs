//! Event-driven Multi-Controller Supervisor (`engine/supervisor.rs`).
//!
//! Responsibilities:
//! - Startup stale-HidHide crash recovery + driver environment probe.
//! - Dynamic Power Governor: sleeps up to `2000 ms` in `Dormant` (`0` pads), waking instantly on
//!   `WM_DEVICECHANGE` (`RescanControllers`, coalesced `>= 250 ms`) or RPCs.
//! - 16-level `CM_Get_Parent` Sony HID + Physical Xbox PnP/XInput discovery, zombie-worker reaping
//!   (`thread.is_finished()`), and `5 s` locked-HID open-failure cooldown.
//! - Owns `CemuhookDsuServer` (preserving shared `slots` `Arc` across port changes) and `CueBusReceiver`.
//! - Foreground `.exe` auto-switch (`350 ms` ONLY while `slots > 0 && auto_switch_enabled`).
//! - Single `150 ms` debounced profile disk flush (`profile_write_mu` -> `profile_store`).
//! - Safe bounded shutdown: E-STOP -> synchronous profile flush -> stop DSU/CueBus -> join slot
//!   workers (`<= 1200 ms`) -> unconditional HidHide uncloak -> signal `supervisor_done` Condvar.

use crate::bluetooth::register_verified_gamepad_mac;
use crate::cuebus::{CUEBUS_UDP_PORT, CueBusReceiver};
use crate::dsu::{CemuhookDsuServer, DSU_DEFAULT_PORT, DsuSlotData, update_dsu_slot};
use crate::engine::{
    EngineCommand, MAX_CONTROLLER_SLOTS, PulsePadEngineCore, active_profile_from_store, slot_input,
    slot_output,
};
use crate::hid::{
    DiscoveredHidController, OverlappedHidHandle, enumerate_sony_hid_controllers_excluding,
    format_guid_braced,
};
use crate::profiles::foreground_process_exe_name;
use crate::virtual_pad::probe_vigem_installed;
use crate::wasapi::{WasapiTopologyWatcher, find_usb_render_endpoint_by_container_id};
use crate::xbox::{DiscoveredXboxController, enumerate_physical_xbox_controllers};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use parking_lot::Mutex;
use pulsepad_core::{
    ControllerGeneration, ControllerTransport, PID_XBOX_WIRELESS_ADAPTER_V1,
    PID_XBOX_WIRELESS_ADAPTER_V2, VirtualControllerMode,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct ActiveSlotHandles {
    device_path: String,
    instance_id: String,
    transport: ControllerTransport,
    bt_mac: [u8; 6],
    dsu_lane: Option<usize>,
    generation: u64,
    auto_cloaked: bool,
    input_thread: Option<JoinHandle<()>>,
    output_thread: Option<JoinHandle<()>>,
}

impl ActiveSlotHandles {
    fn any_worker_finished(&self) -> bool {
        self.input_thread.as_ref().is_some_and(|t| t.is_finished())
            || self.output_thread.as_ref().is_some_and(|t| t.is_finished())
    }
}

pub(crate) fn run_supervisor_loop(core: Arc<PulsePadEngineCore>, cmd_rx: Receiver<EngineCommand>) {
    // 1. Startup HidHide stale-cloak recovery + self-visibility guard + initial driver probe
    let recovered = core.hidhide_manager.lock().recover_stale_session();
    core.hidhide_recovery_pending
        .store(recovered, Ordering::Relaxed);
    let vg = probe_vigem_installed();
    core.vigem_installed.store(vg, Ordering::Relaxed);
    let hh = core.hidhide_manager.lock().ensure_startup_visibility();
    core.publish_hidhide_status(&hh);
    core.bump_structural_seq();

    // Zero-poll WASAPI endpoint hotplug watcher (auto-refreshes Flutter Audio Topology on plug/unplug!)
    let mut wasapi_watcher = WasapiTopologyWatcher::start(
        Arc::clone(&core.audio_topology_seq),
        Arc::clone(&core.structural_seq),
    );

    let mut dsu_server = CemuhookDsuServer::new(DSU_DEFAULT_PORT);
    let dsu_slots = dsu_server.slots_handle();
    let mut dsu_owners: [Option<usize>; 4] = [None; 4];
    let mut cuebus = CueBusReceiver::new();
    let mut active: [Option<ActiveSlotHandles>; MAX_CONTROLLER_SLOTS] =
        std::array::from_fn(|_| None);
    let mut open_fail_cooldown: HashMap<String, Instant> = HashMap::new();
    let mut last_fg_poll: Option<Instant> = None;
    let mut pending_flush_at: Option<Instant> = None;

    // Initial discovery on startup
    rescan_and_reconcile(
        &core,
        &mut active,
        &dsu_slots,
        &mut dsu_owners,
        &mut open_fail_cooldown,
        &cuebus,
    );
    let mut last_rescan: Option<Instant> = Some(Instant::now());
    let mut pending_rescan = false;

    loop {
        if core.shutting_down.load(Ordering::Relaxed) {
            break;
        }

        let active_count = active.iter().filter(|s| s.is_some()).count();
        let now = Instant::now();

        // Compute tightest wakeup deadline (Dynamic Power Governor: 2000 ms in Dormant, 350 ms when active)
        let mut wait_dur = if active_count == 0 {
            Duration::from_millis(2000)
        } else {
            Duration::from_millis(350)
        };
        if let Some(flush_at) = pending_flush_at {
            wait_dur = wait_dur.min(flush_at.saturating_duration_since(now));
        }
        if pending_rescan {
            let rem = last_rescan
                .map(|t| Duration::from_millis(250).saturating_sub(t.elapsed()))
                .unwrap_or(Duration::ZERO);
            wait_dur = wait_dur.min(rem);
        }

        match cmd_rx.recv_timeout(wait_dur) {
            Ok(cmd) => {
                if handle_command(
                    cmd,
                    &core,
                    &mut dsu_server,
                    &mut cuebus,
                    &mut pending_flush_at,
                    &mut pending_rescan,
                ) {
                    break;
                }
                // Drain any coalesced commands without blocking
                let mut should_exit = false;
                while let Ok(next_cmd) = cmd_rx.try_recv() {
                    if handle_command(
                        next_cmd,
                        &core,
                        &mut dsu_server,
                        &mut cuebus,
                        &mut pending_flush_at,
                        &mut pending_rescan,
                    ) {
                        should_exit = true;
                        break;
                    }
                }
                if should_exit {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        // Keep DSU subscriber count synchronized
        if dsu_server.is_running() {
            let subs = dsu_server.active_subscribers();
            if core.dsu_subscribers.swap(subs, Ordering::Relaxed) != subs {
                core.bump_structural_seq();
            }
        }

        // 1. Debounced 150 ms profile disk flush
        if let Some(flush_at) = pending_flush_at
            && Instant::now() >= flush_at
        {
            pending_flush_at = None;
            if let Err(e) = core.flush_profiles_now() {
                *core.last_bt_status.lock() = format!("Profile save error: {e}");
                core.bump_structural_seq();
            }
        }

        // 2. Reap any dead/disconnected zombie worker threads immediately
        let mut reaped_any = false;
        for (idx, slot_opt) in active.iter_mut().enumerate() {
            if slot_opt
                .as_ref()
                .is_some_and(ActiveSlotHandles::any_worker_finished)
            {
                detach_slot(&core, idx, slot_opt, &dsu_slots, &mut dsu_owners);
                reaped_any = true;
            }
        }

        // 3. Coalesced device rescan (`>= 250 ms` coalesce for WM_DEVICECHANGE, 5000 ms periodic fallback)
        let periodic_due = last_rescan.is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
        let coalesced_due =
            pending_rescan && last_rescan.is_none_or(|t| t.elapsed() >= Duration::from_millis(250));
        if reaped_any || periodic_due || coalesced_due {
            pending_rescan = false;
            last_rescan = Some(Instant::now());
            open_fail_cooldown.retain(|_, ts| ts.elapsed() < Duration::from_secs(5));
            rescan_and_reconcile(
                &core,
                &mut active,
                &dsu_slots,
                &mut dsu_owners,
                &mut open_fail_cooldown,
                &cuebus,
            );
        }

        // 4. Foreground .exe auto-switch (ONLY while slots > 0 && auto_switch_enabled!)
        let active_now = active.iter().filter(|s| s.is_some()).count();
        if active_now > 0
            && core.auto_switch_enabled.load(Ordering::Relaxed)
            && last_fg_poll.is_none_or(|t| t.elapsed() >= Duration::from_millis(350))
        {
            last_fg_poll = Some(Instant::now());
            if let Some(exe) = foreground_process_exe_name() {
                let changed = {
                    let mut fg = core.foreground_exe.lock();
                    if *fg != exe {
                        *fg = exe.clone();
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    core.bump_structural_seq();
                    let matched = {
                        let store = core.profile_store.read();
                        store.match_process(&exe).cloned()
                    };
                    if let Some(prof) = matched {
                        let should_switch = {
                            let mut last = core.last_auto_profile_id.lock();
                            if *last != prof.id {
                                *last = prof.id.clone();
                                true
                            } else {
                                false
                            }
                        };
                        if should_switch {
                            core.apply_profile_to_all_active_slots(Arc::new(prof));
                            core.bump_structural_seq();
                        }
                    }
                }
            }
        }
    }

    // ========================================================================
    // SAFE BOUNDED SHUTDOWN SEQUENCE (WM_ENDSESSION / WM_CLOSE / Hot Restart)
    // ========================================================================
    // 1. Lane 0 Emergency Stop + wake all slot events + HighResPacer immediately
    core.emergency_stop.store(true, Ordering::SeqCst);
    core.wake_all_slots_urgent();

    // 2. Synchronous profile flush BEFORE waiting on threads
    let _ = core.flush_profiles_now();

    // 3. Stop WASAPI hotplug watcher, DSU & CueBus (< 5 ms wakeup)
    if let Some(mut w) = wasapi_watcher.take() {
        w.stop();
    }
    dsu_server.stop();
    core.dsu_running.store(false, Ordering::Relaxed);
    core.dsu_subscribers.store(0, Ordering::Relaxed);
    cuebus.stop();
    core.cuebus_running.store(false, Ordering::Relaxed);

    // 4. Signal all active slot workers to stop & disarm hardware, waiting bounded <= 1200 ms
    for idx in 0..MAX_CONTROLLER_SLOTS {
        core.slots[idx].stop.store(true, Ordering::SeqCst);
        core.slots[idx].wakes.signal_urgent_all();
    }
    let join_deadline = Instant::now() + Duration::from_millis(1200);
    for slot_opt in &mut active {
        if let Some(mut h) = slot_opt.take() {
            wait_join_bounded(&mut h.input_thread, join_deadline);
            wait_join_bounded(&mut h.output_thread, join_deadline);
        }
    }

    // 5. Unconditional HidHide uncloak BEFORE signaling supervisor completion!
    core.hidhide_manager.lock().shutdown_uncloak_all();

    let (done_mu, done_cv) = &*core.supervisor_done;
    *done_mu.lock() = true;
    done_cv.notify_all();
}

fn wait_join_bounded(handle: &mut Option<JoinHandle<()>>, deadline: Instant) {
    if let Some(h) = handle.take() {
        while !h.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        if h.is_finished() {
            let _ = h.join();
        }
    }
}

/// Returns `true` if the supervisor should exit cleanly.
fn handle_command(
    cmd: EngineCommand,
    core: &Arc<PulsePadEngineCore>,
    dsu_server: &mut CemuhookDsuServer,
    cuebus: &mut CueBusReceiver,
    pending_flush_at: &mut Option<Instant>,
    pending_rescan: &mut bool,
) -> bool {
    match cmd {
        EngineCommand::Shutdown => return true,
        EngineCommand::RescanControllers => {
            *pending_rescan = true;
        }
        EngineCommand::WakeDiskFlush => {
            *pending_flush_at = Some(Instant::now() + Duration::from_millis(150));
        }
        EngineCommand::SetDsuServer { enabled, port } => {
            let target_port = if port < 1024 { DSU_DEFAULT_PORT } else { port };
            if !enabled {
                dsu_server.stop();
                core.dsu_running.store(false, Ordering::Relaxed);
                core.dsu_subscribers.store(0, Ordering::Relaxed);
            } else {
                // Preserve shared `slots` Arc across port changes so slot input workers stay bound.
                if dsu_server.is_running() && dsu_server.port() != target_port {
                    dsu_server.stop();
                }
                dsu_server.set_port(target_port);
                match dsu_server.start() {
                    Ok(()) => core.dsu_running.store(true, Ordering::Relaxed),
                    Err(e) => {
                        core.dsu_running.store(false, Ordering::Relaxed);
                        *core.last_bt_status.lock() = e;
                    }
                }
            }
            core.bump_structural_seq();
        }
        EngineCommand::SetCueBus { enabled } => {
            if !enabled {
                cuebus.stop();
                core.cuebus_running.store(false, Ordering::Relaxed);
            } else {
                match cuebus.start(CUEBUS_UDP_PORT) {
                    Ok(()) => core.cuebus_running.store(true, Ordering::Relaxed),
                    Err(e) => {
                        core.cuebus_running.store(false, Ordering::Relaxed);
                        *core.last_bt_status.lock() = e;
                    }
                }
            }
            core.bump_structural_seq();
        }
        _ => {}
    }
    false
}

fn claim_dsu_lane(dsu_owners: &mut [Option<usize>; 4], slot_idx: usize) -> Option<usize> {
    if let Some(existing) = dsu_owners.iter().position(|&o| o == Some(slot_idx)) {
        return Some(existing);
    }
    if let Some(free) = dsu_owners.iter().position(|o| o.is_none()) {
        dsu_owners[free] = Some(slot_idx);
        return Some(free);
    }
    None
}

fn release_dsu_lane(
    dsu_owners: &mut [Option<usize>; 4],
    dsu_slots: &Arc<Mutex<[DsuSlotData; 4]>>,
    lane: Option<usize>,
) {
    if let Some(l) = lane
        && l < 4
    {
        dsu_owners[l] = None;
        update_dsu_slot(dsu_slots, l, [0; 6], None, Default::default());
    }
}

fn compute_sony_device_key(dev: &DiscoveredHidController) -> String {
    if let Some(mac) = dev.bt_mac
        && mac != [0u8; 6]
    {
        return format!(
            "MAC:{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
        );
    }
    if let Some(ref cid) = dev.container_id {
        return format!("CID:{}", format_guid_braced(cid));
    }
    format!("ID:{}", dev.instance_id.to_ascii_uppercase())
}

fn compute_xbox_device_key(dev: &DiscoveredXboxController) -> String {
    let is_adapter =
        dev.pid == PID_XBOX_WIRELESS_ADAPTER_V1 || dev.pid == PID_XBOX_WIRELESS_ADAPTER_V2;
    if !is_adapter
        && let Some(ref cid) = dev.container_id
    {
        return format!("CID:{}", format_guid_braced(cid));
    }
    format!(
        "XBOX:{}:{}",
        dev.xinput_index,
        dev.instance_id.to_ascii_uppercase()
    )
}

fn rescan_and_reconcile(
    core: &Arc<PulsePadEngineCore>,
    active: &mut [Option<ActiveSlotHandles>; MAX_CONTROLLER_SLOTS],
    dsu_slots: &Arc<Mutex<[DsuSlotData; 4]>>,
    dsu_owners: &mut [Option<usize>; 4],
    open_fail_cooldown: &mut HashMap<String, Instant>,
    cuebus: &CueBusReceiver,
) {
    let active_paths: HashSet<String> = active
        .iter()
        .filter_map(|s| s.as_ref().map(|h| h.device_path.clone()))
        .collect();

    let mut sony_found = enumerate_sony_hid_controllers_excluding(&active_paths);
    let xbox_found = enumerate_physical_xbox_controllers();

    let mut present_paths: HashSet<String> = HashSet::new();
    for s in &sony_found {
        present_paths.insert(s.device_path.clone());
    }
    for x in &xbox_found {
        present_paths.insert(x.device_path.clone());
    }

    // Build set of non-zero Sony MACs currently present over USB so we deterministically prefer USB
    // and never expose the same physical controller twice when plugged in over USB while BT-paired!
    let mut active_usb_macs: HashSet<[u8; 6]> = HashSet::new();
    for h in active.iter().flatten() {
        if h.transport == ControllerTransport::Usb
            && h.bt_mac != [0u8; 6]
            && present_paths.contains(&h.device_path)
        {
            active_usb_macs.insert(h.bt_mac);
        }
    }
    for s in &sony_found {
        if s.transport == ControllerTransport::Usb
            && let Some(mac) = s.bt_mac
            && mac != [0u8; 6]
        {
            active_usb_macs.insert(mac);
        }
    }

    // 1. Detach controllers no longer present OR superseded by same-MAC USB transport
    for (idx, slot_opt) in active.iter_mut().enumerate() {
        if let Some(h) = slot_opt {
            let disappeared = !present_paths.contains(&h.device_path);
            let superseded_by_usb = h.transport == ControllerTransport::Bluetooth
                && h.bt_mac != [0u8; 6]
                && active_usb_macs.contains(&h.bt_mac);
            if disappeared || superseded_by_usb {
                detach_slot(core, idx, slot_opt, dsu_slots, dsu_owners);
            }
        }
    }

    // Prefer attaching USB interfaces before Bluetooth so same-MAC deduplication wins deterministically.
    sony_found.sort_by_key(|d| match d.transport {
        ControllerTransport::Usb => 0u8,
        ControllerTransport::Bluetooth => 1u8,
        ControllerTransport::Unknown => 2u8,
    });

    // 2. Attach newly discovered Sony HID controllers
    for dev in sony_found {
        if active
            .iter()
            .any(|s| s.as_ref().is_some_and(|h| h.device_path == dev.device_path))
        {
            continue;
        }
        if dev.transport == ControllerTransport::Bluetooth
            && let Some(mac) = dev.bt_mac
            && mac != [0u8; 6]
            && active_usb_macs.contains(&mac)
        {
            continue;
        }
        if open_fail_cooldown
            .get(&dev.device_path)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
        {
            continue;
        }
        let Some(free_idx) = active.iter().position(|s| s.is_none()) else {
            break;
        };
        attach_sony_slot(
            core,
            free_idx,
            dev,
            active,
            dsu_slots,
            dsu_owners,
            open_fail_cooldown,
            cuebus,
        );
    }

    // 3. Attach newly discovered Physical Xbox controllers
    for xdev in xbox_found {
        if active
            .iter()
            .any(|s| s.as_ref().is_some_and(|h| h.device_path == xdev.device_path))
        {
            continue;
        }
        let Some(free_idx) = active.iter().position(|s| s.is_none()) else {
            break;
        };
        attach_xbox_slot(core, free_idx, xdev, active);
    }
}

#[allow(clippy::too_many_arguments)]
fn attach_sony_slot(
    core: &Arc<PulsePadEngineCore>,
    slot_idx: usize,
    dev: DiscoveredHidController,
    active: &mut [Option<ActiveSlotHandles>; MAX_CONTROLLER_SLOTS],
    dsu_slots: &Arc<Mutex<[DsuSlotData; 4]>>,
    dsu_owners: &mut [Option<usize>; 4],
    open_fail_cooldown: &mut HashMap<String, Instant>,
    cuebus: &CueBusReceiver,
) {
    let Ok(hid_in) = OverlappedHidHandle::open(
        &dev.device_path,
        dev.input_report_len,
        dev.output_report_len,
        false,
        false,
    ) else {
        open_fail_cooldown.insert(dev.device_path.clone(), Instant::now());
        return;
    };
    let Ok(hid_out) =
        OverlappedHidHandle::open_write_only(&dev.device_path, dev.output_report_len, false)
    else {
        open_fail_cooldown.insert(dev.device_path.clone(), Instant::now());
        return;
    };

    if let Some(mac) = dev.bt_mac {
        register_verified_gamepad_mac(mac);
    }

    let gen_id = ControllerGeneration::next();
    let device_key = compute_sony_device_key(&dev);
    let active_prof = {
        let store = core.profile_store.read();
        Arc::new(store.profile_for_device(&device_key).clone())
    };
    let usb_ep = if dev.transport == ControllerTransport::Usb {
        dev.container_id
            .as_ref()
            .and_then(find_usb_render_endpoint_by_container_id)
    } else {
        None
    };

    // Optional auto-cloak if HidHide is already active and profile requests virtual emulation
    let mut auto_cloaked = false;
    let hh_snapshot = {
        let mut mgr = core.hidhide_manager.lock();
        let st = mgr.refresh_status();
        let want_virtual = pulsepad_core::effective_virtual_mode(dev.model, active_prof.virtual_mode)
            != VirtualControllerMode::NativeOnly;
        if !core.hidhide_maintenance_active.load(Ordering::Relaxed)
            && st.installed
            && !st.busy
            && st.active
            && want_virtual
            && !dev.instance_id.is_empty()
            && !crate::hidhide::is_device_cloaked(&st, &dev.instance_id)
        {
            if let Ok(updated) = mgr.set_device_cloaked(&dev.instance_id, true) {
                auto_cloaked = true;
                updated
            } else {
                st
            }
        } else {
            st
        }
    };
    core.publish_hidhide_status(&hh_snapshot);
    let cloaked_now = crate::hidhide::is_device_cloaked(&hh_snapshot, &dev.instance_id);
    let dsu_lane = claim_dsu_lane(dsu_owners, slot_idx);
    let bt_mac = dev.bt_mac.unwrap_or([0; 6]);

    let slot = &core.slots[slot_idx];
    slot.stop.store(false, Ordering::SeqCst);
    *slot.profile.write() = Arc::clone(&active_prof);
    *slot.overrides.lock() = Default::default();
    slot.game_rumble_packed.store(0, Ordering::Relaxed);
    slot.game_lightbar_packed.store(0, Ordering::Relaxed);
    slot.game_lightbar_clear_seq.store(0, Ordering::Relaxed);
    slot.jack_headphones.store(false, Ordering::Relaxed);
    slot.dongle_reconnect_seq.store(0, Ordering::Relaxed);
    *slot.input_tel.lock() = Default::default();
    *slot.output_tel.lock() = Default::default();
    {
        let mut meta = slot.meta.write();
        meta.active = true;
        meta.generation = gen_id.0;
        meta.model = dev.model;
        meta.transport = dev.transport;
        meta.device_name = dev.model.display_name().to_string();
        meta.device_path = dev.device_path.clone();
        meta.device_key = device_key;
        meta.instance_id = dev.instance_id.clone();
        meta.container_id = dev.container_id;
        meta.usb_render_endpoint_id = usb_ep;
        meta.xinput_index = None;
        meta.bt_mac = bt_mac;
        meta.imu_cal = dev.imu_calibration;
        meta.competing_handle = dev.competing_handle_detected;
        meta.competing_process = dev
            .competing_processes
            .first()
            .cloned()
            .unwrap_or_default();
        meta.hidhide_cloaked = cloaked_now;
        meta.active_profile_id = active_prof.id.clone();
        meta.active_profile_name = active_prof.name.clone();
    }

    let in_core = Arc::clone(core);
    let in_dsu = Arc::clone(dsu_slots);
    let in_thread = thread::Builder::new()
        .name(format!("pulsepad-slot{slot_idx}-in"))
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot_input::run_sony_input_worker(
                    in_core, slot_idx, gen_id, hid_in, in_dsu, dsu_lane,
                );
            }));
        })
        .ok();

    let out_core = Arc::clone(core);
    let cue_reader = cuebus.reader();
    let out_thread = thread::Builder::new()
        .name(format!("pulsepad-slot{slot_idx}-out"))
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot_output::run_sony_output_worker(
                    out_core, slot_idx, gen_id, hid_out, cue_reader,
                );
            }));
        })
        .ok();

    active[slot_idx] = Some(ActiveSlotHandles {
        device_path: dev.device_path,
        instance_id: dev.instance_id,
        transport: dev.transport,
        bt_mac,
        dsu_lane,
        generation: gen_id.0,
        auto_cloaked,
        input_thread: in_thread,
        output_thread: out_thread,
    });
    core.bump_structural_seq();
}

fn attach_xbox_slot(
    core: &Arc<PulsePadEngineCore>,
    slot_idx: usize,
    dev: DiscoveredXboxController,
    active: &mut [Option<ActiveSlotHandles>; MAX_CONTROLLER_SLOTS],
) {
    let gen_id = ControllerGeneration::next();
    let device_key = compute_xbox_device_key(&dev);
    let active_prof = {
        let store = core.profile_store.read();
        Arc::new(store.profile_for_device(&device_key).clone())
    };

    let slot = &core.slots[slot_idx];
    slot.stop.store(false, Ordering::SeqCst);
    *slot.profile.write() = Arc::clone(&active_prof);
    *slot.overrides.lock() = Default::default();
    slot.game_rumble_packed.store(0, Ordering::Relaxed);
    slot.game_lightbar_packed.store(0, Ordering::Relaxed);
    slot.game_lightbar_clear_seq.store(0, Ordering::Relaxed);
    slot.jack_headphones.store(false, Ordering::Relaxed);
    slot.dongle_reconnect_seq.store(0, Ordering::Relaxed);
    *slot.input_tel.lock() = Default::default();
    *slot.output_tel.lock() = Default::default();
    {
        let mut meta = slot.meta.write();
        meta.active = true;
        meta.generation = gen_id.0;
        meta.model = dev.model;
        meta.transport = dev.transport;
        meta.device_name = dev.model.display_name().to_string();
        meta.device_path = dev.device_path.clone();
        meta.device_key = device_key;
        meta.instance_id = dev.instance_id.clone();
        meta.container_id = dev.container_id;
        meta.usb_render_endpoint_id = None;
        meta.xinput_index = Some(dev.xinput_index);
        meta.bt_mac = [0; 6];
        meta.imu_cal = Default::default();
        meta.competing_handle = false;
        meta.competing_process.clear();
        meta.hidhide_cloaked = false;
        meta.active_profile_id = active_prof.id.clone();
        meta.active_profile_name = active_prof.name.clone();
    }

    let in_core = Arc::clone(core);
    let xidx = dev.xinput_index;
    let in_thread = thread::Builder::new()
        .name(format!("pulsepad-slot{slot_idx}-xbox-in"))
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot_input::run_xbox_input_worker(in_core, slot_idx, gen_id, xidx);
            }));
        })
        .ok();

    let out_core = Arc::clone(core);
    let out_thread = thread::Builder::new()
        .name(format!("pulsepad-slot{slot_idx}-xbox-out"))
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot_output::run_xbox_output_worker(out_core, slot_idx, gen_id, xidx);
            }));
        })
        .ok();

    active[slot_idx] = Some(ActiveSlotHandles {
        device_path: dev.device_path,
        instance_id: dev.instance_id,
        transport: dev.transport,
        bt_mac: [0; 6],
        dsu_lane: None, // Xbox pads have no 6-axis IMU; never consume a DSU motion lane!
        generation: gen_id.0,
        auto_cloaked: false,
        input_thread: in_thread,
        output_thread: out_thread,
    });
    core.bump_structural_seq();
}

fn detach_slot(
    core: &Arc<PulsePadEngineCore>,
    slot_idx: usize,
    slot_handle: &mut Option<ActiveSlotHandles>,
    dsu_slots: &Arc<Mutex<[DsuSlotData; 4]>>,
    dsu_owners: &mut [Option<usize>; 4],
) {
    let Some(mut h) = slot_handle.take() else {
        return;
    };
    let _ = h.generation;
    core.slots[slot_idx].stop.store(true, Ordering::SeqCst);
    core.slots[slot_idx].wakes.signal_urgent_all();

    let deadline = Instant::now() + Duration::from_millis(800);
    wait_join_bounded(&mut h.input_thread, deadline);
    wait_join_bounded(&mut h.output_thread, deadline);

    if h.auto_cloaked && !h.instance_id.is_empty() {
        let st_opt = {
            let mut mgr = core.hidhide_manager.lock();
            mgr.set_device_cloaked(&h.instance_id, false).ok()
        };
        if let Some(st) = st_opt {
            core.publish_hidhide_status(&st);
        }
    }

    release_dsu_lane(dsu_owners, dsu_slots, h.dsu_lane);
    let default_prof = Arc::new(active_profile_from_store(&core.profile_store.read()));
    core.slots[slot_idx].reset_telemetry_and_meta(default_prof);
    core.bump_structural_seq();
}
