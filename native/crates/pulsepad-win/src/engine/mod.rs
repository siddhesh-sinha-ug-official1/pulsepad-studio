//! Modular 4-file Multi-Controller Engine (`engine/{mod,supervisor,slot_input,slot_output}.rs`).
//!
//! Architecture invariants:
//! - Zero outer handle mutex (`PulsePadEngineCore` is shared via `Arc`, all control methods take `&self`).
//! - Lane 0 wait-free atomics + 8 auto-reset `SlotWakeEvents` (`< 50 µs` E-STOP return, `< 10 ms` disarm).
//! - Writer-separated POD telemetry (`SlotStaticMeta`, `SlotInputTelemetry`, `SlotOutputTelemetry`).
//! - Single strict profile write pipeline (`profile_write_mu` -> `profile_store`) with unified
//!   `Arc<ControllerProfile>` + `RuntimeOverrides`.
//! - Single-owner crash-safe `HidHideManager` with write-ahead kernel mutex + journal.
//! - Serialized single-worker Bluetooth operation queue (never blocks Lane 0/1 or spawns unbounded threads).

pub mod slot_input;
pub mod slot_output;
pub mod supervisor;

pub use slot_output::HighResPacer;

use crate::bluetooth;
use crate::components::ComponentManager;
use crate::hidhide::{HidHideManager, HidHideStatus};
use crate::profiles::{load_profile_store, save_profile_store};
use crate::virtual_pad::probe_vigem_installed;
use crate::wasapi::{SharedAudioCaptureHub, supports_process_loopback, windows_build_number};
use crate::xbox::VIGEM_OWNED_XINPUT_MASK;
use crossbeam_channel::{Sender, bounded};
use parking_lot::{Condvar, Mutex, RwLock};
use pulsepad_core::{
    AudioRouteTarget, ControllerInputState, ControllerModel, ControllerProfile,
    ControllerTransport, ImuCalibration, ProfileStore, ReportCompleteness, VirtualControllerMode,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::core::GUID;

pub const MAX_CONTROLLER_SLOTS: usize = 8;
/// Maximum simultaneous high-rate Bluetooth HID audio streams (`MAX_CONTROLLER_SLOTS` — zero artificial
/// software cap; real-time BT radio stability is surfaced via live write latency & TX drop telemetry).
pub const MAX_CONCURRENT_BT_AUDIO_STREAMS: u8 = MAX_CONTROLLER_SLOTS as u8;

/// RAII auto-reset Win32 Event (`bManualReset = FALSE`) safe to signal across threads.
pub(crate) struct OwnedEvent(pub HANDLE);
unsafe impl Send for OwnedEvent {}
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    pub(crate) fn new_auto_reset() -> Result<Self, String> {
        let h = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|e| format!("CreateEventW auto-reset failed: {e}"))?;
        Ok(Self(h))
    }

    #[inline]
    pub(crate) fn signal(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Dedicated per-slot auto-reset wake handles so input, normal control output, and urgent E-STOP
/// wakes NEVER interfere (`HighResPacer` only waits on `estop_wake`, never waking early on 250 Hz game rumble!).
pub(crate) struct SlotWakeEvents {
    pub input: Arc<OwnedEvent>,
    pub output: Arc<OwnedEvent>,
    pub estop_wake: Arc<OwnedEvent>,
}

impl SlotWakeEvents {
    fn new() -> Result<Self, String> {
        Ok(Self {
            input: Arc::new(OwnedEvent::new_auto_reset()?),
            output: Arc::new(OwnedEvent::new_auto_reset()?),
            estop_wake: Arc::new(OwnedEvent::new_auto_reset()?),
        })
    }

    #[inline]
    pub(crate) fn signal_both(&self) {
        self.input.signal();
        self.output.signal();
    }

    /// Wake input, idle output, AND any active real-time `HighResPacer` immediately (E-STOP / stop / shutdown ONLY).
    #[inline]
    pub(crate) fn signal_urgent_all(&self) {
        self.input.signal();
        self.output.signal();
        self.estop_wake.signal();
    }
}

/// Structural metadata updated ONLY on attach/detach, profile switch, or HidHide cloak changes.
#[derive(Clone, Debug)]
pub struct SlotStaticMeta {
    pub active: bool,
    pub generation: u64,
    pub model: ControllerModel,
    pub transport: ControllerTransport,
    pub device_name: String,
    pub device_path: String,
    /// Stable per-controller identity key (`MAC:...` / `CID:...` / `ID:...`) for persistent per-pad profiles.
    pub device_key: String,
    pub instance_id: String,
    pub container_id: Option<GUID>,
    pub usb_render_endpoint_id: Option<String>,
    pub xinput_index: Option<u32>,
    pub bt_mac: [u8; 6],
    pub imu_cal: ImuCalibration,
    pub competing_handle: bool,
    pub competing_process: String,
    pub hidhide_cloaked: bool,
    pub active_profile_id: String,
    pub active_profile_name: String,
}

impl Default for SlotStaticMeta {
    fn default() -> Self {
        Self {
            active: false,
            generation: 0,
            model: ControllerModel::Unknown,
            transport: ControllerTransport::Unknown,
            device_name: String::new(),
            device_path: String::new(),
            device_key: String::new(),
            instance_id: String::new(),
            container_id: None,
            usb_render_endpoint_id: None,
            xinput_index: None,
            bt_mac: [0; 6],
            imu_cal: ImuCalibration::default(),
            competing_handle: false,
            competing_process: String::new(),
            hidhide_cloaked: false,
            active_profile_id: String::new(),
            active_profile_name: String::new(),
        }
    }
}

/// High-rate telemetry written exclusively by `slot_input.rs`.
#[derive(Clone, Debug)]
pub struct SlotInputTelemetry {
    pub completeness: ReportCompleteness,
    pub input: Option<ControllerInputState>,
    pub dropped_rx_crc: u32,
    pub rx_hz: u16,
    pub virtual_output_mode: VirtualControllerMode,
    /// 1-based active OS output bus lane (`1..=4` XInput `X1..X4`, `1..=8` Virtual DS4 `DS1..DS8`, `0` Native/Off).
    pub virtual_lane_number: u8,
    /// True when the slot requested Virtual Xbox 360 but all 4 Windows XInput lanes (`X1..X4`) are occupied.
    pub xinput_bus_full: bool,
    pub game_rumble_lr: [u8; 2],
}

impl Default for SlotInputTelemetry {
    fn default() -> Self {
        Self {
            completeness: ReportCompleteness::Basic,
            input: None,
            dropped_rx_crc: 0,
            rx_hz: 0,
            virtual_output_mode: VirtualControllerMode::NativeOnly,
            virtual_lane_number: 0,
            xinput_bus_full: false,
            game_rumble_lr: [0; 2],
        }
    }
}

pub(crate) fn active_profile_from_store(store: &ProfileStore) -> ControllerProfile {
    store
        .profiles
        .iter()
        .find(|p| p.id == store.active_profile_id)
        .or_else(|| store.profiles.first())
        .cloned()
        .unwrap_or_else(ControllerProfile::preset_default)
}

/// High-rate audio/haptics/write-latency telemetry written exclusively by `slot_output.rs` (`try_lock`).
#[derive(Clone, Debug, Default)]
pub struct SlotOutputTelemetry {
    pub audio_streaming_live: bool,
    pub active_audio_dest: u8,
    pub audio_error_code: u8,
    pub p50_write_us: u32,
    pub p95_write_us: u32,
    pub dropped_tx: u32,
    pub asrc_ppm: f32,
    pub haptic_rms_lr: [f32; 2],
    pub fft_bands: [f32; 16],
}

/// Ephemeral runtime overrides layered cleanly above `Arc<ControllerProfile>`.
#[derive(Clone, Copy, Debug, Default)]
pub struct RuntimeOverrides {
    pub test_rumble_lr: [u8; 2],
    pub software_mic_muted: bool,
    pub all_audio_muted: bool,
    pub route_override: Option<AudioRouteTarget>,
    pub session_target_pid: u32,
    /// Bit 0 = chirp requested, Bit 1 = haptics_also.
    pub chirp_pending_flags: u8,
    pub chirp_route_override: Option<AudioRouteTarget>,
    pub game_ds5_state: Option<[u8; 47]>,
}

/// Shared state for one of the 8 physical controller slots.
pub struct SlotSharedState {
    pub meta: RwLock<SlotStaticMeta>,
    pub input_tel: Mutex<SlotInputTelemetry>,
    pub output_tel: Mutex<SlotOutputTelemetry>,
    pub profile: RwLock<Arc<ControllerProfile>>,
    pub overrides: Mutex<RuntimeOverrides>,
    /// Packed `(left_heavy << 8) | right_fast` ViGEm game rumble pushed wait-free by `slot_input`.
    pub(crate) game_rumble_packed: AtomicU32,
    /// Packed `0x0100_0000 | (r << 16) | (g << 8) | b` ViGEm DS4 game lightbar RGB (`0` = none).
    pub(crate) game_lightbar_packed: AtomicU32,
    /// Bumped whenever the user explicitly edits LEDs or switches profiles so `slot_input` clears
    /// any stale latched Virtual DS4 game lightbar override immediately.
    pub(crate) game_lightbar_clear_seq: AtomicU32,
    /// Packed `(charging_state << 8) | battery_percent` pushed wait-free by `slot_input`.
    pub(crate) battery_packed: AtomicU32,
    /// Live 3.5 mm headphone jack state pushed wait-free by `slot_input`.
    pub(crate) jack_headphones: AtomicBool,
    /// Bumped whenever a DS4 USB Wireless Dongle transitions from standby back to connected so
    /// `slot_output` immediately re-sends LEDs and audio overlay.
    pub(crate) dongle_reconnect_seq: AtomicU32,
    /// Per-slot stop latch set by supervisor before joining input/output threads.
    pub(crate) stop: AtomicBool,
    pub(crate) wakes: SlotWakeEvents,
}

impl SlotSharedState {
    fn new(default_profile: Arc<ControllerProfile>) -> Result<Self, String> {
        Ok(Self {
            meta: RwLock::new(SlotStaticMeta::default()),
            input_tel: Mutex::new(SlotInputTelemetry::default()),
            output_tel: Mutex::new(SlotOutputTelemetry::default()),
            profile: RwLock::new(default_profile),
            overrides: Mutex::new(RuntimeOverrides::default()),
            game_rumble_packed: AtomicU32::new(0),
            game_lightbar_packed: AtomicU32::new(0),
            game_lightbar_clear_seq: AtomicU32::new(0),
            battery_packed: AtomicU32::new(100),
            jack_headphones: AtomicBool::new(false),
            dongle_reconnect_seq: AtomicU32::new(0),
            stop: AtomicBool::new(false),
            wakes: SlotWakeEvents::new()?,
        })
    }

    pub(crate) fn reset_telemetry_and_meta(&self, default_profile: Arc<ControllerProfile>) {
        *self.meta.write() = SlotStaticMeta::default();
        *self.input_tel.lock() = SlotInputTelemetry::default();
        *self.output_tel.lock() = SlotOutputTelemetry::default();
        *self.profile.write() = default_profile;
        *self.overrides.lock() = RuntimeOverrides::default();
        self.game_rumble_packed.store(0, Ordering::Relaxed);
        self.game_lightbar_packed.store(0, Ordering::Relaxed);
        self.game_lightbar_clear_seq.store(0, Ordering::Relaxed);
        self.battery_packed.store(100, Ordering::Relaxed);
        self.jack_headphones.store(false, Ordering::Relaxed);
        self.dongle_reconnect_seq.store(0, Ordering::Relaxed);
    }
}

/// Ephemeral non-blocking commands handled by the supervisor loop.
#[derive(Clone, Debug)]
pub enum EngineCommand {
    RescanControllers,
    SetRumble {
        slot: usize,
        generation: u64,
        left: u8,
        right: u8,
    },
    PlayTestChirp {
        slot: usize,
        generation: u64,
        haptics_also: bool,
        route_override: Option<AudioRouteTarget>,
    },
    SetSessionTargetPid {
        slot: usize,
        generation: u64,
        target_pid: u32,
    },
    SetAutoSwitch {
        enabled: bool,
    },
    SetDsuServer {
        enabled: bool,
        port: u16,
    },
    SetCueBus {
        enabled: bool,
    },
    BtConnect {
        mac: [u8; 6],
        force_rebond: bool,
    },
    BtPowerOff {
        mac: [u8; 6],
    },
    WakeDiskFlush,
    Shutdown,
}

pub(crate) enum BtOp {
    Connect { mac: [u8; 6], force_rebond: bool },
    PowerOff { mac: [u8; 6] },
    Shutdown,
}

/// Core multi-controller Windows runtime shared across FFI without an outer mutex.
pub struct PulsePadEngineCore {
    pub os_build: u32,
    pub process_loopback_supported: bool,
    pub emergency_stop: Arc<AtomicBool>,
    pub shutting_down: Arc<AtomicBool>,
    pub auto_switch_enabled: Arc<AtomicBool>,
    pub structural_seq: Arc<AtomicU32>,
    /// Incremented by `IMMNotificationClient` whenever Windows audio endpoints arrive/leave/change default.
    pub audio_topology_seq: Arc<AtomicU32>,
    /// Count of active concurrent Bluetooth audio streams (`0..=MAX_CONCURRENT_BT_AUDIO_STREAMS`).
    pub bt_audio_active_count: Arc<AtomicU8>,
    pub dsu_running: Arc<AtomicBool>,
    pub dsu_subscribers: Arc<AtomicU32>,
    pub cuebus_running: Arc<AtomicBool>,
    pub vigem_installed: Arc<AtomicBool>,
    /// Wait-free HidHide status mirrors read by 30 Hz FFI `build_snapshot()` (ZERO `hidhide_manager` lock!).
    pub hh_installed: Arc<AtomicBool>,
    pub hh_busy: Arc<AtomicBool>,
    pub hh_active: Arc<AtomicBool>,
    pub hh_self_whitelisted: Arc<AtomicBool>,
    pub hidhide_recovery_pending: Arc<AtomicBool>,
    pub profiles_corrupt_recovered: Arc<AtomicBool>,
    pub vigem_maintenance_active: Arc<AtomicBool>,
    pub hidhide_maintenance_active: Arc<AtomicBool>,
    pub hidhide_manager: Arc<Mutex<HidHideManager>>,
    pub components: Arc<ComponentManager>,
    pub audio_hub: Arc<SharedAudioCaptureHub>,
    pub profile_write_mu: Arc<Mutex<()>>,
    pub profile_store: Arc<RwLock<ProfileStore>>,
    pub last_auto_profile_id: Arc<Mutex<String>>,
    pub profiles_dirty_gen: Arc<AtomicU64>,
    pub profiles_flushed_gen: Arc<AtomicU64>,
    pub foreground_exe: Arc<Mutex<String>>,
    pub last_bt_status: Arc<Mutex<String>>,
    pub slots: Arc<[SlotSharedState; MAX_CONTROLLER_SLOTS]>,
    cmd_tx: Sender<EngineCommand>,
    bt_op_tx: Sender<BtOp>,
    supervisor_done: Arc<(Mutex<bool>, Condvar)>,
    supervisor_thread: Mutex<Option<JoinHandle<()>>>,
    bt_thread: Mutex<Option<JoinHandle<()>>>,
}

impl PulsePadEngineCore {
    /// Start the multi-controller engine, running startup HidHide crash recovery and loading profiles.
    pub fn start() -> Result<Arc<Self>, String> {
        crate::install_panic_logger_once();
        let os_build = windows_build_number();
        let proc_lb = supports_process_loopback();
        let (loaded_store, corrupt_recovered) = load_profile_store();
        let auto_sw = loaded_store.auto_switch_enabled;
        let initial_profile_id = loaded_store.active_profile_id.clone();
        let default_prof = Arc::new(active_profile_from_store(&loaded_store));

        let slots_vec: Vec<SlotSharedState> = (0..MAX_CONTROLLER_SLOTS)
            .map(|_| SlotSharedState::new(Arc::clone(&default_prof)))
            .collect::<Result<Vec<_>, _>>()?;
        let slots_arr: [SlotSharedState; MAX_CONTROLLER_SLOTS] = slots_vec
            .try_into()
            .map_err(|_| "slot array init failed".to_string())?;

        let (cmd_tx, cmd_rx) = bounded::<EngineCommand>(128);
        let (bt_op_tx, bt_op_rx) = bounded::<BtOp>(8);

        let core = Arc::new(Self {
            os_build,
            process_loopback_supported: proc_lb,
            emergency_stop: Arc::new(AtomicBool::new(false)),
            shutting_down: Arc::new(AtomicBool::new(false)),
            auto_switch_enabled: Arc::new(AtomicBool::new(auto_sw)),
            structural_seq: Arc::new(AtomicU32::new(1)),
            audio_topology_seq: Arc::new(AtomicU32::new(1)),
            bt_audio_active_count: Arc::new(AtomicU8::new(0)),
            dsu_running: Arc::new(AtomicBool::new(false)),
            dsu_subscribers: Arc::new(AtomicU32::new(0)),
            cuebus_running: Arc::new(AtomicBool::new(false)),
            vigem_installed: Arc::new(AtomicBool::new(false)),
            hh_installed: Arc::new(AtomicBool::new(false)),
            hh_busy: Arc::new(AtomicBool::new(false)),
            hh_active: Arc::new(AtomicBool::new(false)),
            hh_self_whitelisted: Arc::new(AtomicBool::new(false)),
            hidhide_recovery_pending: Arc::new(AtomicBool::new(false)),
            profiles_corrupt_recovered: Arc::new(AtomicBool::new(corrupt_recovered)),
            vigem_maintenance_active: Arc::new(AtomicBool::new(false)),
            hidhide_maintenance_active: Arc::new(AtomicBool::new(false)),
            hidhide_manager: Arc::new(Mutex::new(HidHideManager::new())),
            components: Arc::new(ComponentManager::new()),
            audio_hub: SharedAudioCaptureHub::new(),
            profile_write_mu: Arc::new(Mutex::new(())),
            profile_store: Arc::new(RwLock::new(loaded_store)),
            last_auto_profile_id: Arc::new(Mutex::new(initial_profile_id)),
            profiles_dirty_gen: Arc::new(AtomicU64::new(0)),
            profiles_flushed_gen: Arc::new(AtomicU64::new(0)),
            foreground_exe: Arc::new(Mutex::new(String::new())),
            last_bt_status: Arc::new(Mutex::new(String::new())),
            slots: Arc::new(slots_arr),
            cmd_tx,
            bt_op_tx,
            supervisor_done: Arc::new((Mutex::new(false), Condvar::new())),
            supervisor_thread: Mutex::new(None),
            bt_thread: Mutex::new(None),
        });

        // Dedicated serialized BT worker (replaces unbounded detached threads!)
        let bt_core = Arc::clone(&core);
        let bt_handle = thread::Builder::new()
            .name("pulsepad-bt-worker".into())
            .spawn(move || {
                while let Ok(op) = bt_op_rx.recv() {
                    match op {
                        BtOp::Shutdown => break,
                        BtOp::Connect { mac, force_rebond } => {
                            *bt_core.last_bt_status.lock() =
                                "Connecting Bluetooth controller...".to_string();
                            bt_core.bump_structural_seq();
                            let msg = match bluetooth::self_heal_connect_bt(mac, force_rebond) {
                                Ok(m) => m,
                                Err(e) => e,
                            };
                            *bt_core.last_bt_status.lock() = msg;
                            bt_core.bump_structural_seq();
                            let _ = bt_core.cmd_tx.try_send(EngineCommand::RescanControllers);
                        }
                        BtOp::PowerOff { mac } => {
                            let msg = match bluetooth::disconnect_power_off_bt(mac) {
                                Ok(()) => "Controller disconnected & powered off.".to_string(),
                                Err(e) => e,
                            };
                            *bt_core.last_bt_status.lock() = msg;
                            bt_core.bump_structural_seq();
                            let _ = bt_core.cmd_tx.try_send(EngineCommand::RescanControllers);
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn bt worker failed: {e}"))?;
        *core.bt_thread.lock() = Some(bt_handle);

        // Main supervisor loop
        let sup_core = Arc::clone(&core);
        let sup_handle = thread::Builder::new()
            .name("pulsepad-supervisor".into())
            .spawn(move || {
                supervisor::run_supervisor_loop(sup_core, cmd_rx);
            })
            .map_err(|e| format!("spawn supervisor failed: {e}"))?;
        *core.supervisor_thread.lock() = Some(sup_handle);

        Ok(core)
    }

    #[inline]
    pub fn bump_structural_seq(&self) {
        self.structural_seq.fetch_add(1, Ordering::Release);
    }

    /// Lane 0 wait-free Emergency Stop (`< 50 µs` return, `< 10 ms` hardware disarm).
    pub fn trigger_emergency_stop(&self, active: bool) {
        self.emergency_stop.store(active, Ordering::SeqCst);
        // Wake every slot worker + HighResPacer IMMEDIATELY before any lock attempt so E-STOP is strictly wait-free!
        self.wake_all_slots_urgent();
        if active {
            for slot in self.slots.iter() {
                if let Some(mut ov) = slot.overrides.try_lock() {
                    ov.test_rumble_lr = [0, 0];
                    ov.chirp_pending_flags = 0;
                    ov.chirp_route_override = None;
                }
            }
        }
        self.bump_structural_seq();
    }

    /// Lane 0 signal for Win32 `WM_DEVICECHANGE` (coalesced inside supervisor).
    pub fn notify_device_change(&self) {
        if !self.shutting_down.load(Ordering::Relaxed) {
            let _ = self.cmd_tx.try_send(EngineCommand::RescanControllers);
        }
    }

    pub(crate) fn wake_all_slots_urgent(&self) {
        for slot in self.slots.iter() {
            slot.wakes.signal_urgent_all();
        }
    }

    /// Count of occupied Windows XInput bus lanes (`0..=4`: physical Xbox + ViGEm X360 targets).
    pub fn active_xinput_bus_count(&self) -> u8 {
        let mut mask = VIGEM_OWNED_XINPUT_MASK.load(Ordering::Acquire) & 0x0F;
        for slot in self.slots.iter() {
            let meta = slot.meta.read();
            if meta.active
                && let Some(xidx) = meta.xinput_index
                && xidx < 4
            {
                mask |= 1u8 << xidx;
            }
        }
        mask.count_ones() as u8
    }

    /// Dispatch an ephemeral Lane 1 command (never blocks on BT inquiry).
    pub fn dispatch(&self, cmd: EngineCommand) -> Result<(), &'static str> {
        if self.shutting_down.load(Ordering::Relaxed) {
            return Err("engine shutting down");
        }
        match cmd {
            EngineCommand::BtConnect { mac, force_rebond } => {
                self.bt_op_tx
                    .try_send(BtOp::Connect { mac, force_rebond })
                    .map_err(|_| "bt worker queue full")
            }
            EngineCommand::BtPowerOff { mac } => self
                .bt_op_tx
                .try_send(BtOp::PowerOff { mac })
                .map_err(|_| "bt worker queue full"),
            EngineCommand::SetRumble {
                slot,
                generation,
                left,
                right,
            } => {
                if slot < MAX_CONTROLLER_SLOTS {
                    let s = &self.slots[slot];
                    let meta = s.meta.read();
                    if meta.active && meta.generation == generation {
                        s.overrides.lock().test_rumble_lr = [left, right];
                        s.wakes.output.signal();
                    }
                }
                Ok(())
            }
            EngineCommand::PlayTestChirp {
                slot,
                generation,
                haptics_also,
                route_override,
            } => {
                if slot < MAX_CONTROLLER_SLOTS && !self.emergency_stop.load(Ordering::Relaxed) {
                    let s = &self.slots[slot];
                    let meta = s.meta.read();
                    if meta.active && meta.generation == generation {
                        let mut ov = s.overrides.lock();
                        ov.chirp_pending_flags = 0x01 | if haptics_also { 0x02 } else { 0x00 };
                        ov.chirp_route_override = route_override;
                        s.wakes.output.signal();
                    }
                }
                Ok(())
            }
            EngineCommand::SetSessionTargetPid {
                slot,
                generation,
                target_pid,
            } => {
                if slot < MAX_CONTROLLER_SLOTS {
                    let s = &self.slots[slot];
                    let meta = s.meta.read();
                    if meta.active && meta.generation == generation {
                        s.overrides.lock().session_target_pid = target_pid;
                        s.wakes.output.signal();
                    }
                }
                Ok(())
            }
            EngineCommand::SetAutoSwitch { enabled } => {
                {
                    let _w = self.profile_write_mu.lock();
                    self.auto_switch_enabled.store(enabled, Ordering::SeqCst);
                    self.profile_store.write().auto_switch_enabled = enabled;
                    self.profiles_dirty_gen.fetch_add(1, Ordering::Release);
                }
                self.bump_structural_seq();
                let _ = self.cmd_tx.try_send(EngineCommand::WakeDiskFlush);
                Ok(())
            }
            other => self.cmd_tx.try_send(other).map_err(|_| "command queue full"),
        }
    }

    pub fn get_profile_store(&self) -> ProfileStore {
        self.profile_store.read().clone()
    }

    /// Unified profile upsert (`profile_write_mu` -> `profile_store`).
    /// - `flush_now == false`: immediate RAM commit + push to active slots + 150 ms debounced disk flush.
    /// - `flush_now == true`: durable disk write BEFORE RAM commit so I/O failures surface immediately.
    pub fn upsert_profile(
        &self,
        mut profile: ControllerProfile,
        flush_now: bool,
    ) -> Result<ProfileStore, String> {
        profile.sanitize(); // Canonicalize ID (<= 31 B UTF-8), ranges, and clear ephemeral target_pid!
        if flush_now {
            let _w = self.profile_write_mu.lock();
            let mut next = self.profile_store.read().clone();
            if let Some(existing) = next.profiles.iter_mut().find(|p| p.id == profile.id) {
                *existing = profile.clone();
            } else {
                next.profiles.push(profile.clone());
            }
            next.sanitize_and_validate();
            save_profile_store(&next)?;

            let dirty_now = self.profiles_dirty_gen.fetch_add(1, Ordering::AcqRel) + 1;
            self.profiles_flushed_gen.store(dirty_now, Ordering::Release);
            *self.profile_store.write() = next.clone();
            self.push_profile_update_to_matching_slots(&profile.id, &next);
            self.bump_structural_seq();
            Ok(next)
        } else {
            let next = {
                let _w = self.profile_write_mu.lock();
                let mut store = self.profile_store.write();
                if let Some(existing) = store.profiles.iter_mut().find(|p| p.id == profile.id) {
                    *existing = profile.clone();
                } else {
                    store.profiles.push(profile.clone());
                }
                store.sanitize_and_validate();
                self.profiles_dirty_gen.fetch_add(1, Ordering::Release);
                store.clone()
            };
            self.push_profile_update_to_matching_slots(&profile.id, &next);
            self.bump_structural_seq();
            let _ = self.cmd_tx.try_send(EngineCommand::WakeDiskFlush);
            Ok(next)
        }
    }

    /// Sole authoritative profile-switching entrypoint (works cleanly even at `0` controllers).
    pub fn set_active_profile(&self, profile_id: &str) -> Result<ProfileStore, String> {
        let _w = self.profile_write_mu.lock();
        let mut next = self.profile_store.read().clone();
        let Some(chosen) = next.profiles.iter().find(|p| p.id == profile_id).cloned() else {
            return Err(format!("Profile '{profile_id}' not found"));
        };
        next.active_profile_id = chosen.id.clone();
        next.sanitize_and_validate();
        save_profile_store(&next)?;

        let dirty_now = self.profiles_dirty_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.profiles_flushed_gen.store(dirty_now, Ordering::Release);
        *self.profile_store.write() = next.clone();
        *self.last_auto_profile_id.lock() = next.active_profile_id.clone();
        self.apply_profile_to_all_active_slots(Arc::new(chosen));
        self.bump_structural_seq();
        Ok(next)
    }

    /// Assign a specific profile strictly to one physical controller `(slot, generation)` and
    /// persist the hardware `device_key -> profile_id` binding so other connected pads are NEVER affected!
    pub fn assign_slot_profile(
        &self,
        slot_idx: usize,
        generation: u64,
        profile_id: &str,
    ) -> Result<ProfileStore, String> {
        if slot_idx >= MAX_CONTROLLER_SLOTS {
            return Err("Invalid controller slot index".into());
        }
        let device_key = {
            let meta = self.slots[slot_idx].meta.read();
            if !meta.active || meta.generation != generation {
                return Err("Stale controller slot or generation".into());
            }
            meta.device_key.clone()
        };

        let _w = self.profile_write_mu.lock();
        let mut next = self.profile_store.read().clone();
        let Some(chosen) = next.profiles.iter().find(|p| p.id == profile_id).cloned() else {
            return Err(format!("Profile '{profile_id}' not found"));
        };
        if !device_key.is_empty() {
            next.device_profiles
                .insert(device_key, chosen.id.clone());
        }
        next.sanitize_and_validate();
        save_profile_store(&next)?;

        let dirty_now = self.profiles_dirty_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.profiles_flushed_gen.store(dirty_now, Ordering::Release);
        *self.profile_store.write() = next.clone();

        let arc_prof = Arc::new(chosen);
        let slot = &self.slots[slot_idx];
        {
            let mut meta = slot.meta.write();
            if meta.active && meta.generation == generation {
                *slot.profile.write() = Arc::clone(&arc_prof);
                meta.active_profile_id = arc_prof.id.clone();
                meta.active_profile_name = arc_prof.name.clone();
                slot.overrides.lock().route_override = None;
                slot.game_lightbar_packed.store(0, Ordering::Relaxed);
                slot.game_lightbar_clear_seq.fetch_add(1, Ordering::Release);
                slot.wakes.signal_both();
            }
        }
        self.bump_structural_seq();
        Ok(next)
    }

    pub fn delete_profile(&self, profile_id: &str) -> Result<ProfileStore, String> {
        let _w = self.profile_write_mu.lock();
        let mut next = self.profile_store.read().clone();
        let Some(pos) = next.profiles.iter().position(|p| p.id == profile_id) else {
            return Err(format!("Profile '{profile_id}' not found"));
        };
        if next.profiles[pos].built_in || next.profiles.len() <= 1 {
            return Err("Built-in or last remaining profile cannot be deleted".into());
        }
        next.profiles.remove(pos);
        let fallback_needed = next.active_profile_id == profile_id;
        next.sanitize_and_validate();
        save_profile_store(&next)?;

        let dirty_now = self.profiles_dirty_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.profiles_flushed_gen.store(dirty_now, Ordering::Release);
        *self.profile_store.write() = next.clone();
        let fallback = Arc::new(active_profile_from_store(&next));
        if fallback_needed {
            *self.last_auto_profile_id.lock() = next.active_profile_id.clone();
        }
        // Only re-bind slots that were actually using the deleted profile — never wipe other pads!
        for slot in self.slots.iter() {
            let mut meta = slot.meta.write();
            if meta.active && meta.active_profile_id == profile_id {
                *slot.profile.write() = Arc::clone(&fallback);
                meta.active_profile_id = fallback.id.clone();
                meta.active_profile_name = fallback.name.clone();
                slot.overrides.lock().route_override = None;
                slot.game_lightbar_packed.store(0, Ordering::Release);
                slot.game_lightbar_clear_seq.fetch_add(1, Ordering::AcqRel);
                slot.wakes.signal_both();
            }
        }
        self.bump_structural_seq();
        Ok(next)
    }

    /// Synchronously flush any pending debounced profile edits (`WM_CLOSE`, `WM_ENDSESSION`, RPC).
    pub fn flush_profiles_now(&self) -> Result<(), String> {
        let _w = self.profile_write_mu.lock();
        let dirty = self.profiles_dirty_gen.load(Ordering::Acquire);
        let flushed = self.profiles_flushed_gen.load(Ordering::Acquire);
        if dirty == flushed {
            return Ok(());
        }
        let snapshot = self.profile_store.read().clone();
        save_profile_store(&snapshot)?;
        self.profiles_flushed_gen.store(dirty, Ordering::Release);
        Ok(())
    }

    fn push_profile_update_to_matching_slots(&self, profile_id: &str, store: &ProfileStore) {
        let Some(updated) = store.profiles.iter().find(|p| p.id == profile_id) else {
            return;
        };
        let arc_prof = Arc::new(updated.clone());
        for slot in self.slots.iter() {
            let mut meta = slot.meta.write();
            if !meta.active {
                continue;
            }
            if meta.active_profile_id == profile_id || meta.active_profile_id.is_empty() {
                let (old_route, old_leds) = {
                    let prev = slot.profile.read();
                    (prev.audio.route, prev.leds)
                };
                *slot.profile.write() = Arc::clone(&arc_prof);
                meta.active_profile_id = arc_prof.id.clone();
                meta.active_profile_name = arc_prof.name.clone();
                if old_route != arc_prof.audio.route {
                    slot.overrides.lock().route_override = None;
                }
                if old_leds != arc_prof.leds {
                    slot.game_lightbar_packed.store(0, Ordering::Relaxed);
                    slot.game_lightbar_clear_seq.fetch_add(1, Ordering::Release);
                }
                slot.wakes.signal_both();
            }
        }
    }

    pub(crate) fn apply_profile_to_all_active_slots(&self, profile: Arc<ControllerProfile>) {
        for slot in self.slots.iter() {
            let mut meta = slot.meta.write();
            if !meta.active {
                continue;
            }
            *slot.profile.write() = Arc::clone(&profile);
            meta.active_profile_id = profile.id.clone();
            meta.active_profile_name = profile.name.clone();
            slot.overrides.lock().route_override = None;
            slot.game_lightbar_packed.store(0, Ordering::Relaxed);
            slot.game_lightbar_clear_seq.fetch_add(1, Ordering::Release);
            slot.wakes.signal_both();
        }
    }

    pub fn hidhide_whitelist_self(&self) -> Result<HidHideStatus, String> {
        let st = self.hidhide_manager.lock().whitelist_self()?;
        self.publish_hidhide_status(&st);
        self.bump_structural_seq();
        Ok(st)
    }

    pub fn hidhide_set_active(&self, active: bool) -> Result<HidHideStatus, String> {
        let st = self.hidhide_manager.lock().set_active(active)?;
        self.publish_hidhide_status(&st);
        self.bump_structural_seq();
        Ok(st)
    }

    /// Cloak/uncloak strictly by validated `(slot, generation)` — never accepts arbitrary instance IDs!
    pub fn hidhide_set_cloak(
        &self,
        slot_idx: usize,
        generation: u64,
        cloaked: bool,
    ) -> Result<HidHideStatus, String> {
        if slot_idx >= MAX_CONTROLLER_SLOTS {
            return Err("Invalid controller slot index".into());
        }
        let instance_id = {
            let meta = self.slots[slot_idx].meta.read();
            if !meta.active || meta.generation != generation {
                return Err("Stale controller slot or generation".into());
            }
            if meta.instance_id.is_empty() {
                return Err("Selected controller has no HidHide-compatible HID instance ID".into());
            }
            meta.instance_id.clone()
        };
        let st = self
            .hidhide_manager
            .lock()
            .set_device_cloaked(&instance_id, cloaked)?;
        self.publish_hidhide_status(&st);
        self.bump_structural_seq();
        Ok(st)
    }

    pub fn query_driver_env_status(&self) -> (bool, HidHideStatus) {
        let vg = probe_vigem_installed();
        self.vigem_installed.store(vg, Ordering::Relaxed);
        let hh = self.hidhide_manager.lock().refresh_status();
        self.publish_hidhide_status(&hh);
        self.bump_structural_seq();
        (vg, hh)
    }

    /// Publish HidHide status into wait-free atomics (read on 30 Hz FFI poll with ZERO mutex blocking!)
    /// and update per-slot cloak flags.
    pub(crate) fn publish_hidhide_status(&self, hh: &HidHideStatus) {
        self.hh_installed.store(hh.installed, Ordering::Relaxed);
        self.hh_busy.store(hh.busy, Ordering::Relaxed);
        self.hh_active.store(hh.active, Ordering::Relaxed);
        self.hh_self_whitelisted
            .store(hh.self_whitelisted, Ordering::Relaxed);
        self.sync_slot_cloak_flags(hh);
    }

    pub(crate) fn sync_slot_cloak_flags(&self, hh: &HidHideStatus) {
        for slot in self.slots.iter() {
            let mut meta = slot.meta.write();
            if meta.active && !meta.instance_id.is_empty() {
                meta.hidhide_cloaked = crate::hidhide::is_device_cloaked(hh, &meta.instance_id);
            } else {
                meta.hidhide_cloaked = false;
            }
        }
    }

    /// Idempotent, bounded (`<= 2000 ms`) shutdown safe to invoke from `WM_ENDSESSION`, `WM_DESTROY`,
    /// `pulsepad_engine_destroy`, or Hot Restart.
    pub fn shutdown(&self) {
        let already = self.shutting_down.swap(true, Ordering::SeqCst);
        if !already {
            self.components.shutdown();
            self.emergency_stop.store(true, Ordering::SeqCst);
            self.wake_all_slots_urgent();
            let _ = self.cmd_tx.try_send(EngineCommand::Shutdown);
            let _ = self.bt_op_tx.try_send(BtOp::Shutdown);
        }

        // Wait bounded <= 2000 ms for supervisor shutdown (profile flush + worker disarm + HidHide uncloak)
        let (done_mu, done_cv) = &*self.supervisor_done;
        let mut done = done_mu.lock();
        if !*done {
            let _ = done_cv.wait_for(&mut done, Duration::from_millis(2000));
        }
        let finished = *done;
        drop(done);

        if finished && let Some(h) = self.supervisor_thread.lock().take() {
            let _ = h.join();
        }
        if let Some(h) = self.bt_thread.lock().take()
            && h.is_finished()
        {
            let _ = h.join();
        }
        // Final unconditional safety belt: ensure HidHide never leaves session cloaks stranded!
        self.hidhide_manager.lock().shutdown_uncloak_all();
    }
}
