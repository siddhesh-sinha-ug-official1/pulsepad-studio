//! Direct `#[repr(C)]` `dart:ffi` native DLL (`pulsepad_engine.dll`) for PulsePad Studio (ABI v4).
//!
//! ABI v4 layout and lifecycle invariants:
//! - Exact zero-implicit-padding ABI v4 (`8 B / 352 B / 3048 B`, 8 controller slots) enforced via `size_of` + `offset_of!`.
//! - Zero outer handle mutex (`PulsePadEngineHandle` holds `Arc<PulsePadEngineCore>` directly) and
//!   ZERO `hidhide_manager.lock()` inside `build_snapshot()` (wait-free HidHide atomics).
//! - Deleted 125 Hz `pulsepad-snap-pub` thread: `pulsepad_poll_snapshot` assembles coherent snapshots
//!   on demand via `ptr::write_unaligned` (`0%` idle CPU when Flutter UI is minimized).
//! - Fixed Rust `if let` temporary-lifetime deadlock on `ACTIVE_ENGINE.write().take()`.
//! - Exported parameterless `pulsepad_emergency_stop_active` & `pulsepad_notify_device_change_active`
//!   for native Win32 `WM_ENDSESSION` & `WM_DEVICECHANGE` handlers.
//! - Exact two-call `write_json_out` (length-delimited UTF-8, `cap < bytes.len()`, `256 KiB` cap).

use parking_lot::RwLock;
use pulsepad_core::{AudioErrorCode, AudioRouteTarget, ControllerProfile};
use pulsepad_win::bluetooth;
use pulsepad_win::components::ComponentId;
use pulsepad_win::engine::{EngineCommand, MAX_CONTROLLER_SLOTS, PulsePadEngineCore};
use pulsepad_win::hidhide::HidHideStatus;
use pulsepad_win::wasapi;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::mem::{offset_of, size_of};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const PULSEPAD_ABI_VERSION: u32 = 4;
const MAX_JSON_REQ_BYTES: u32 = 262_144; // 256 KiB

pub const STATUS_OK: i32 = 0;
pub const STATUS_NULL_PTR: i32 = -1;
pub const STATUS_ABI_MISMATCH: i32 = -2;
pub const STATUS_INVALID_ARG: i32 = -3;
pub const STATUS_QUEUE_FULL: i32 = -4;
pub const STATUS_BUFFER_TOO_SMALL: i32 = -5;
pub const STATUS_OS_ERROR: i32 = -7;
pub const STATUS_INTERNAL_PANIC: i32 = -99;

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
    /// Thread-local response cache for length-delimited two-call JSON RPC sizing (`STATUS_BUFFER_TOO_SMALL`),
    /// preventing mutating RPCs (`profile_upsert`, `profile_delete`, etc.) from executing twice on retry.
    static PENDING_RETRY_JSON: RefCell<Option<(usize, Vec<u8>, String)>> = const { RefCell::new(None) };
}

fn invoke_json_with_retry_cache<F>(
    engine_token: usize,
    req_bytes: &[u8],
    out_utf8: *mut u8,
    cap: u32,
    out_len: *mut u32,
    execute: F,
) -> i32
where
    F: FnOnce() -> Result<String, String>,
{
    let cached = PENDING_RETRY_JSON.with(|slot| {
        let mut guard = slot.borrow_mut();
        match guard.as_ref() {
            Some((tok, bytes, _)) if *tok == engine_token && bytes.as_slice() == req_bytes => {
                guard.take().map(|(_, _, json)| json)
            }
            _ => {
                *guard = None;
                None
            }
        }
    });

    let json = match cached {
        Some(j) => j,
        None => match execute() {
            Ok(j) => j,
            Err(e) => {
                set_last_error(e);
                return STATUS_OS_ERROR;
            }
        },
    };

    let rc = write_json_out(&json, out_utf8, cap, out_len);
    if rc == STATUS_BUFFER_TOO_SMALL {
        PENDING_RETRY_JSON.with(|slot| {
            *slot.borrow_mut() = Some((engine_token, req_bytes.to_vec(), json));
        });
    }
    rc
}

fn set_last_error(msg: impl Into<String>) {
    LAST_ERROR.with(|e| *e.borrow_mut() = msg.into());
}

/// Fixed-layout capacitive touch point (`8` bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PulsePadTouchC {
    pub active: u8,
    pub tracking_id: u8,
    pub _pad: u16,
    pub x: u16,
    pub y: u16,
}

/// Fixed-layout per-controller snapshot (`352` bytes, zero pointers, 8-byte aligned, zero implicit padding).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PulsePadSlotSnapshotC {
    pub generation_id: u64,
    pub active: u8,
    pub model: u8,
    pub transport: u8,
    pub completeness: u8,
    pub battery_pct: u8,
    pub charging_state: u8,
    pub jack_flags: u8,
    pub competing_handle: u8,
    pub audio_streaming_live: u8,
    pub active_audio_dest: u8,
    pub trigger_status_l: u8,
    pub trigger_status_r: u8,
    pub axes: [u8; 6], // lx, ly, rx, ry, l2, r2
    pub bt_mac: [u8; 6],
    pub buttons: u32,
    pub sensor_timestamp: u32,
    pub gyro_xyz: [i16; 3],
    pub accel_xyz: [i16; 3],
    pub gyro_dps: [f32; 3],
    pub accel_g: [f32; 3],
    pub touches: [PulsePadTouchC; 2],
    pub p50_write_us: u32,
    pub p95_write_us: u32,
    pub dropped_tx: u32,
    pub dropped_rx_crc: u32,
    pub rx_hz: u16,
    pub virtual_output_mode: u8,
    pub virtual_output_connected: u8,
    pub asrc_ppm: f32,
    pub haptic_rms_lr: [f32; 2],
    pub fft_bands: [f32; 16],
    pub hidhide_cloaked: u8,
    pub game_rumble_l: u8,
    pub game_rumble_r: u8,
    pub audio_error_code: u8,
    pub device_name_utf8: [u8; 64],
    pub competing_proc_utf8: [u8; 32],
    pub active_profile_id_utf8: [u8; 32],
    pub active_profile_name_utf8: [u8; 32],
}

impl Default for PulsePadSlotSnapshotC {
    fn default() -> Self {
        Self {
            generation_id: 0,
            active: 0,
            model: 0,
            transport: 0,
            completeness: 0,
            battery_pct: 0,
            charging_state: 0,
            jack_flags: 0,
            competing_handle: 0,
            audio_streaming_live: 0,
            active_audio_dest: 0,
            trigger_status_l: 0,
            trigger_status_r: 0,
            axes: [128, 128, 128, 128, 0, 0],
            bt_mac: [0; 6],
            buttons: 0,
            sensor_timestamp: 0,
            gyro_xyz: [0; 3],
            accel_xyz: [0; 3],
            gyro_dps: [0.0; 3],
            accel_g: [0.0; 3],
            touches: [PulsePadTouchC::default(); 2],
            p50_write_us: 0,
            p95_write_us: 0,
            dropped_tx: 0,
            dropped_rx_crc: 0,
            rx_hz: 0,
            virtual_output_mode: 0,
            virtual_output_connected: 0,
            asrc_ppm: 0.0,
            haptic_rms_lr: [0.0; 2],
            fft_bands: [0.0; 16],
            hidhide_cloaked: 0,
            game_rumble_l: 0,
            game_rumble_r: 0,
            audio_error_code: 0,
            device_name_utf8: [0; 64],
            competing_proc_utf8: [0; 32],
            active_profile_id_utf8: [0; 32],
            active_profile_name_utf8: [0; 32],
        }
    }
}

/// Complete engine-wide snapshot assembled on demand (`3048` bytes, 8 slots, zero implicit padding).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PulsePadEngineSnapshotC {
    pub abi_version: u32,
    pub os_build: u32,
    pub process_loopback_supported: u8,
    pub emergency_stop_active: u8,
    pub dsu_running: u8,
    pub cuebus_running: u8,
    pub dsu_subscribers: u32,
    pub active_controller_count: u32,
    pub vigem_installed: u8,
    pub hidhide_installed: u8,
    pub hidhide_active: u8,
    pub hidhide_self_whitelisted: u8,
    pub auto_switch_enabled: u8,
    pub hidhide_busy: u8,
    pub hidhide_recovery_pending: u8,
    pub profiles_corrupt_recovered: u8,
    pub structural_seq: u32,
    pub last_bt_status_utf8: [u8; 128],
    pub foreground_exe_utf8: [u8; 64],
    pub audio_topology_seq: u32,
    pub bt_audio_active_count: u8,
    pub xinput_bus_used_count: u8,
    pub _hdr_pad: [u8; 2],
    pub slots: [PulsePadSlotSnapshotC; MAX_CONTROLLER_SLOTS],
}

impl Default for PulsePadEngineSnapshotC {
    fn default() -> Self {
        Self {
            abi_version: PULSEPAD_ABI_VERSION,
            os_build: 0,
            process_loopback_supported: 0,
            emergency_stop_active: 0,
            dsu_running: 0,
            cuebus_running: 0,
            dsu_subscribers: 0,
            active_controller_count: 0,
            vigem_installed: 0,
            hidhide_installed: 0,
            hidhide_active: 0,
            hidhide_self_whitelisted: 0,
            auto_switch_enabled: 1,
            hidhide_busy: 0,
            hidhide_recovery_pending: 0,
            profiles_corrupt_recovered: 0,
            structural_seq: 0,
            last_bt_status_utf8: [0; 128],
            foreground_exe_utf8: [0; 64],
            audio_topology_seq: 0,
            bt_audio_active_count: 0,
            xinput_bus_used_count: 0,
            _hdr_pad: [0; 2],
            slots: [PulsePadSlotSnapshotC::default(); MAX_CONTROLLER_SLOTS],
        }
    }
}

// Compile-time ABI v4 layout & offset guarantees
const _: () = {
    assert!(size_of::<PulsePadTouchC>() == 8);
    assert!(size_of::<PulsePadSlotSnapshotC>() == 352);
    assert!(size_of::<PulsePadEngineSnapshotC>() == 3048);
    assert!(offset_of!(PulsePadSlotSnapshotC, virtual_output_connected) == 111);
    assert!(offset_of!(PulsePadSlotSnapshotC, audio_error_code) == 191);
    assert!(offset_of!(PulsePadSlotSnapshotC, device_name_utf8) == 192);
    assert!(offset_of!(PulsePadEngineSnapshotC, hidhide_busy) == 25);
    assert!(offset_of!(PulsePadEngineSnapshotC, hidhide_recovery_pending) == 26);
    assert!(offset_of!(PulsePadEngineSnapshotC, profiles_corrupt_recovered) == 27);
    assert!(offset_of!(PulsePadEngineSnapshotC, structural_seq) == 28);
    assert!(offset_of!(PulsePadEngineSnapshotC, last_bt_status_utf8) == 32);
    assert!(offset_of!(PulsePadEngineSnapshotC, foreground_exe_utf8) == 160);
    assert!(offset_of!(PulsePadEngineSnapshotC, audio_topology_seq) == 224);
    assert!(offset_of!(PulsePadEngineSnapshotC, bt_audio_active_count) == 228);
    assert!(offset_of!(PulsePadEngineSnapshotC, xinput_bus_used_count) == 229);
    assert!(offset_of!(PulsePadEngineSnapshotC, slots) == 232);
};

/// Opaque engine handle owned across FFI (zero outer mutex!).
pub struct PulsePadEngineHandle {
    core: Arc<PulsePadEngineCore>,
}

impl PulsePadEngineHandle {
    fn shutdown(&self) {
        self.core.shutdown();
    }
}

impl Drop for PulsePadEngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

static NEXT_ENGINE_TOKEN: AtomicUsize = AtomicUsize::new(1);
static ACTIVE_ENGINE: RwLock<Option<(usize, Arc<PulsePadEngineHandle>)>> = RwLock::new(None);

fn lookup_engine(engine: *mut PulsePadEngineHandle) -> Option<Arc<PulsePadEngineHandle>> {
    let token = engine as usize;
    if token == 0 {
        return None;
    }
    let guard = ACTIVE_ENGINE.read();
    match guard.as_ref() {
        Some((active_token, arc)) if *active_token == token => Some(Arc::clone(arc)),
        _ => None,
    }
}

fn lookup_active_engine() -> Option<Arc<PulsePadEngineHandle>> {
    ACTIVE_ENGINE
        .read()
        .as_ref()
        .map(|(_, arc)| Arc::clone(arc))
}

fn copy_str_to_fixed<const N: usize>(src: &str, dst: &mut [u8; N]) {
    dst.fill(0);
    let bytes = src.as_bytes();
    let max_len = N.saturating_sub(1);
    let mut len = bytes.len().min(max_len);
    while len > 0 && !src.is_char_boundary(len) {
        len -= 1;
    }
    dst[..len].copy_from_slice(&bytes[..len]);
}

/// Assemble a coherent ABI v4 snapshot on demand from Lane 0 wait-free atomics + brief
/// writer-separated locks (ZERO `hidhide_manager.lock()` on the 30 Hz UI poll!).
fn build_snapshot(core: &PulsePadEngineCore) -> PulsePadEngineSnapshotC {
    let mut snap = PulsePadEngineSnapshotC {
        abi_version: PULSEPAD_ABI_VERSION,
        os_build: core.os_build,
        process_loopback_supported: u8::from(core.process_loopback_supported),
        emergency_stop_active: u8::from(core.emergency_stop.load(Ordering::Relaxed)),
        dsu_running: u8::from(core.dsu_running.load(Ordering::Relaxed)),
        cuebus_running: u8::from(core.cuebus_running.load(Ordering::Relaxed)),
        dsu_subscribers: core.dsu_subscribers.load(Ordering::Relaxed),
        vigem_installed: u8::from(core.vigem_installed.load(Ordering::Relaxed)),
        hidhide_installed: u8::from(core.hh_installed.load(Ordering::Relaxed)),
        hidhide_active: u8::from(core.hh_active.load(Ordering::Relaxed)),
        hidhide_self_whitelisted: u8::from(core.hh_self_whitelisted.load(Ordering::Relaxed)),
        auto_switch_enabled: u8::from(core.auto_switch_enabled.load(Ordering::Relaxed)),
        hidhide_busy: u8::from(core.hh_busy.load(Ordering::Relaxed)),
        hidhide_recovery_pending: u8::from(core.hidhide_recovery_pending.load(Ordering::Relaxed)),
        profiles_corrupt_recovered: u8::from(
            core.profiles_corrupt_recovered.load(Ordering::Relaxed),
        ),
        structural_seq: core.structural_seq.load(Ordering::Acquire),
        audio_topology_seq: core.audio_topology_seq.load(Ordering::Acquire),
        bt_audio_active_count: core.bt_audio_active_count.load(Ordering::Relaxed),
        xinput_bus_used_count: core.active_xinput_bus_count(),
        ..Default::default()
    };
    copy_str_to_fixed(&core.last_bt_status.lock(), &mut snap.last_bt_status_utf8);
    copy_str_to_fixed(&core.foreground_exe.lock(), &mut snap.foreground_exe_utf8);

    let mut active_cnt = 0u32;
    for i in 0..MAX_CONTROLLER_SLOTS {
        let slot = &core.slots[i];
        let dst = &mut snap.slots[i];

        let imu_cal = {
            let m = slot.meta.read();
            dst.active = u8::from(m.active);
            if m.active {
                active_cnt += 1;
            }
            dst.generation_id = m.generation;
            dst.model = m.model as u8;
            dst.transport = m.transport as u8;
            dst.competing_handle = u8::from(m.competing_handle);
            dst.bt_mac = m.bt_mac;
            dst.hidhide_cloaked = u8::from(m.hidhide_cloaked);
            copy_str_to_fixed(&m.device_name, &mut dst.device_name_utf8);
            copy_str_to_fixed(&m.competing_process, &mut dst.competing_proc_utf8);
            copy_str_to_fixed(&m.active_profile_id, &mut dst.active_profile_id_utf8);
            copy_str_to_fixed(&m.active_profile_name, &mut dst.active_profile_name_utf8);
            m.imu_cal
        };

        let xinput_bus_full = {
            let inp_t = slot.input_tel.lock();
            dst.completeness = inp_t.completeness as u8;
            dst.dropped_rx_crc = inp_t.dropped_rx_crc;
            dst.rx_hz = inp_t.rx_hz;
            dst.virtual_output_mode = inp_t.virtual_output_mode as u8;
            dst.virtual_output_connected = inp_t.virtual_lane_number;
            dst.game_rumble_l = inp_t.game_rumble_lr[0];
            dst.game_rumble_r = inp_t.game_rumble_lr[1];
            if let Some(inp) = inp_t.input {
                dst.battery_pct = inp.battery_percent;
                dst.charging_state = inp.charging_state;
                dst.jack_flags = inp.jack_status;
                dst.trigger_status_l = inp.trigger_status_l;
                dst.trigger_status_r = inp.trigger_status_r;
                dst.axes = [inp.lx, inp.ly, inp.rx, inp.ry, inp.l2, inp.r2];
                dst.buttons = inp.buttons;
                dst.sensor_timestamp = inp.sensor_timestamp;
                dst.gyro_xyz = inp.gyro;
                dst.accel_xyz = inp.accel;
                dst.gyro_dps = imu_cal.gyro_deg_per_sec(inp.gyro);
                dst.accel_g = imu_cal.accel_g(inp.accel);
                for t_idx in 0..2 {
                    dst.touches[t_idx] = PulsePadTouchC {
                        active: u8::from(inp.touches[t_idx].active),
                        tracking_id: inp.touches[t_idx].tracking_id,
                        _pad: 0,
                        x: inp.touches[t_idx].x,
                        y: inp.touches[t_idx].y,
                    };
                }
            }
            inp_t.xinput_bus_full
        };

        {
            let out_t = slot.output_tel.lock();
            dst.audio_streaming_live = u8::from(out_t.audio_streaming_live);
            dst.active_audio_dest = out_t.active_audio_dest;
            dst.audio_error_code = if out_t.audio_error_code != 0 {
                out_t.audio_error_code
            } else if xinput_bus_full {
                AudioErrorCode::XInputBusFull as u8
            } else {
                0
            };
            dst.p50_write_us = out_t.p50_write_us;
            dst.p95_write_us = out_t.p95_write_us;
            dst.dropped_tx = out_t.dropped_tx;
            dst.asrc_ppm = out_t.asrc_ppm;
            dst.haptic_rms_lr = out_t.haptic_rms_lr;
            dst.fft_bands = out_t.fft_bands;
        }
    }

    snap.active_controller_count = active_cnt;
    snap
}

/// Ephemeral non-profile JSON commands dispatched via `pulsepad_dispatch_json_cmd`.
#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum JsonCommand {
    Rescan,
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
        #[serde(default)]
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
}

fn default_true() -> bool {
    true
}

/// Unified request/response JSON RPCs (`pulsepad_invoke_json`).
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum JsonRpcRequest {
    QueryDriverEnv,
    HidhideWhitelistSelf,
    HidhideSetActive {
        active: bool,
    },
    HidhideSetCloak {
        slot: usize,
        generation: u64,
        cloaked: bool,
    },
    ProfilesGet,
    ProfileUpsert {
        profile: Box<ControllerProfile>,
        #[serde(default = "default_true")]
        flush_now: bool,
    },
    ProfileSetActive {
        profile_id: String,
    },
    ProfileAssignSlot {
        slot: usize,
        generation: u64,
        profile_id: String,
    },
    ProfileDelete {
        profile_id: String,
    },
    ProfilesFlush,
    QueryBtCandidates {
        #[serde(default)]
        active_inquiry: bool,
    },
    QueryAudioTopology,
    ComponentsQuery,
    ComponentsCheckUpdates,
    ComponentsTaskStatus,
    ComponentsInstallOrUpdate {
        component: ComponentId,
    },
    ComponentsUninstall {
        component: ComponentId,
    },
    ComponentsCancelTask,
}

#[derive(Serialize)]
struct DriverEnvJson {
    os_build: u32,
    process_loopback_supported: bool,
    vigem_installed: bool,
    duocontroller_installed: bool,
    hidhide: HidHideStatus,
}

#[derive(Serialize)]
struct BtCandidateJson {
    mac: [u8; 6],
    mac_text: String,
    name: String,
    connected: bool,
    remembered: bool,
    authenticated: bool,
}

#[derive(Serialize)]
struct AudioTopologyJson {
    os_build: u32,
    process_loopback_supported: bool,
    endpoints: Vec<AudioEndpointJson>,
    sessions: Vec<AudioSessionJson>,
}

#[derive(Serialize)]
struct AudioEndpointJson {
    id: String,
    name: String,
    is_default: bool,
    is_ambient_silent_sink: bool,
    is_sony_controller_usb: bool,
    sink_tag: String,
    container_id: Option<String>,
}

#[derive(Serialize)]
struct AudioSessionJson {
    pid: u32,
    exe_name: String,
    is_active: bool,
}

/// Exact two-call length-delimited UTF-8 writer:
/// Writes `*out_len = bytes.len() as u32` via `ptr::write_unaligned` and returns
/// `STATUS_BUFFER_TOO_SMALL (-5)` iff `out_utf8.is_null() || (cap as usize) < bytes.len()`.
fn write_json_out(json: &str, out_utf8: *mut u8, cap: u32, out_len: *mut u32) -> i32 {
    let bytes = json.as_bytes();
    unsafe {
        if !out_len.is_null() {
            std::ptr::write_unaligned(out_len, bytes.len() as u32);
        }
    }
    if out_utf8.is_null() || (cap as usize) < bytes.len() {
        return STATUS_BUFFER_TOO_SMALL;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_utf8, bytes.len());
    }
    STATUS_OK
}

// ============================================================================
// C-ABI EXPORTS (13 FUNCTIONS — ABI v4)
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn pulsepad_abi_version() -> u32 {
    PULSEPAD_ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn pulsepad_snapshot_size() -> u32 {
    size_of::<PulsePadEngineSnapshotC>() as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn pulsepad_slot_size() -> u32 {
    size_of::<PulsePadSlotSnapshotC>() as u32
}

/// Copies the thread-local last error string into `out_utf8`.
///
/// # Safety
/// `out_utf8` must be valid for writes of `cap` bytes (or null to safely return `0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pulsepad_last_error(out_utf8: *mut u8, cap: u32) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if out_utf8.is_null() || cap == 0 {
            return 0u32;
        }
        LAST_ERROR.with(|e| {
            let msg = e.borrow();
            let bytes = msg.as_bytes();
            let max_len = (cap as usize).saturating_sub(1);
            let mut n = bytes.len().min(max_len);
            while n > 0 && !msg.is_char_boundary(n) {
                n -= 1;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_utf8, n);
                *out_utf8.add(n) = 0;
            }
            n as u32
        })
    }))
    .unwrap_or(0)
}

/// Allocates and starts the native PulsePad engine instance (deterministically shutting down any prior instance).
///
/// # Safety
/// The returned handle must eventually be freed via `pulsepad_engine_destroy` or `pulsepad_engine_destroy_active`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pulsepad_engine_create() -> *mut PulsePadEngineHandle {
    catch_unwind(AssertUnwindSafe(|| {
        // Bind `prev` in its own statement so RwLockWriteGuard drops BEFORE `prev.shutdown()`!
        let prev = ACTIVE_ENGINE.write().take();
        if let Some((_, old_handle)) = prev {
            old_handle.shutdown();
        }

        let core = match PulsePadEngineCore::start() {
            Ok(c) => c,
            Err(e) => {
                set_last_error(e);
                return std::ptr::null_mut();
            }
        };

        let handle = Arc::new(PulsePadEngineHandle { core });
        let mut token = NEXT_ENGINE_TOKEN.fetch_add(1, Ordering::Relaxed);
        if token == 0 {
            token = NEXT_ENGINE_TOKEN.fetch_add(1, Ordering::Relaxed).max(1);
        }
        *ACTIVE_ENGINE.write() = Some((token, handle));
        token as *mut PulsePadEngineHandle
    }))
    .unwrap_or_else(|_| {
        set_last_error("Internal panic during pulsepad_engine_create");
        std::ptr::null_mut()
    })
}

/// Stops and frees a PulsePad engine handle previously returned by `pulsepad_engine_create`.
///
/// # Safety
/// Safe to call with null, an active handle, or an already-destroyed stale handle (idempotent).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pulsepad_engine_destroy(engine: *mut PulsePadEngineHandle) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let token = engine as usize;
        if token == 0 {
            return STATUS_OK;
        }
        PENDING_RETRY_JSON.with(|slot| {
            *slot.borrow_mut() = None;
        });
        let removed = {
            let mut guard = ACTIVE_ENGINE.write();
            if matches!(guard.as_ref(), Some((active_token, _)) if *active_token == token) {
                guard.take()
            } else {
                None
            }
        };
        if let Some((_, handle)) = removed {
            handle.shutdown();
        }
        STATUS_OK
    }))
    .unwrap_or(STATUS_INTERNAL_PANIC)
}

/// Exported specifically for native Win32 `OnDestroy` / `WM_ENDSESSION` teardown in `flutter_window.cpp`.
///
/// # Safety
/// Safe to call from any thread; idempotent if the engine was already destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pulsepad_engine_destroy_active() -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let prev = ACTIVE_ENGINE.write().take();
        if let Some((_, handle)) = prev {
            handle.shutdown();
        }
        STATUS_OK
    }))
    .unwrap_or(STATUS_INTERNAL_PANIC)
}

/// On-demand coherent copy-out of the full ABI v4 snapshot (`ptr::write_unaligned`).
///
/// # Safety
/// `engine` must be a live handle and `out_buf` must be writable for `out_bytes` (`3048`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pulsepad_poll_snapshot(
    engine: *mut PulsePadEngineHandle,
    out_buf: *mut PulsePadEngineSnapshotC,
    out_bytes: u32,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if engine.is_null() || out_buf.is_null() {
            set_last_error("Null pointer passed to pulsepad_poll_snapshot");
            return STATUS_NULL_PTR;
        }
        let expected = size_of::<PulsePadEngineSnapshotC>() as u32;
        if out_bytes != expected {
            set_last_error(format!(
                "ABI mismatch: caller passed {out_bytes} bytes, expected {expected}"
            ));
            return STATUS_ABI_MISMATCH;
        }
        let Some(handle) = lookup_engine(engine) else {
            return STATUS_NULL_PTR;
        };
        let snap = build_snapshot(&handle.core);
        unsafe {
            std::ptr::write_unaligned(out_buf, snap);
        }
        STATUS_OK
    }))
    .unwrap_or_else(|_| {
        set_last_error("Internal panic in pulsepad_poll_snapshot");
        STATUS_INTERNAL_PANIC
    })
}

/// Lane 0: Wait-free Preemptive Atomic Emergency Stop (`< 50 µs` return).
///
/// # Safety
/// `engine` must be a live handle returned by `pulsepad_engine_create`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pulsepad_emergency_stop(
    engine: *mut PulsePadEngineHandle,
    active: u8,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(handle) = lookup_engine(engine) else {
            return STATUS_NULL_PTR;
        };
        handle.core.trigger_emergency_stop(active != 0);
        STATUS_OK
    }))
    .unwrap_or(STATUS_INTERNAL_PANIC)
}

/// Lane 0 parameterless Emergency Stop for Win32 `WM_ENDSESSION` and SEH (`< 50 µs` return,
/// non-blocking `try_read` with zero `Arc` clone/drop so it can never deadlock or run teardown in SEH).
#[unsafe(no_mangle)]
pub extern "C" fn pulsepad_emergency_stop_active(active: u8) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if let Some(guard) = ACTIVE_ENGINE.try_read()
            && let Some((_, handle)) = guard.as_ref()
        {
            handle.core.trigger_emergency_stop(active != 0);
        }
        STATUS_OK
    }))
    .unwrap_or(STATUS_INTERNAL_PANIC)
}

/// Lane 0 parameterless wake for Win32 `WM_DEVICECHANGE` (coalesced inside supervisor).
#[unsafe(no_mangle)]
pub extern "C" fn pulsepad_notify_device_change_active() -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if let Some(handle) = lookup_active_engine() {
            handle.core.notify_device_change();
        }
        STATUS_OK
    }))
    .unwrap_or(STATUS_INTERNAL_PANIC)
}

/// Lane 1: Dispatch an ephemeral non-profile JSON command envelope (non-blocking).
///
/// # Safety
/// `engine` must be a live handle and `json_utf8` must be readable for `json_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pulsepad_dispatch_json_cmd(
    engine: *mut PulsePadEngineHandle,
    json_utf8: *const u8,
    json_len: u32,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if engine.is_null() || json_utf8.is_null() || json_len == 0 || json_len > MAX_JSON_REQ_BYTES
        {
            set_last_error("Invalid JSON command buffer");
            return STATUS_INVALID_ARG;
        }
        let slice = unsafe { std::slice::from_raw_parts(json_utf8, json_len as usize) };
        let parsed: JsonCommand = match serde_json::from_slice(slice) {
            Ok(c) => c,
            Err(e) => {
                set_last_error(format!("JSON command parse error: {e}"));
                return STATUS_INVALID_ARG;
            }
        };
        let Some(handle) = lookup_engine(engine) else {
            return STATUS_NULL_PTR;
        };
        let cmd = match parsed {
            JsonCommand::Rescan => EngineCommand::RescanControllers,
            JsonCommand::SetRumble {
                slot,
                generation,
                left,
                right,
            } => EngineCommand::SetRumble {
                slot,
                generation,
                left,
                right,
            },
            JsonCommand::PlayTestChirp {
                slot,
                generation,
                haptics_also,
                route_override,
            } => EngineCommand::PlayTestChirp {
                slot,
                generation,
                haptics_also,
                route_override,
            },
            JsonCommand::SetSessionTargetPid {
                slot,
                generation,
                target_pid,
            } => EngineCommand::SetSessionTargetPid {
                slot,
                generation,
                target_pid,
            },
            JsonCommand::SetAutoSwitch { enabled } => EngineCommand::SetAutoSwitch { enabled },
            JsonCommand::SetDsuServer { enabled, port } => {
                EngineCommand::SetDsuServer { enabled, port }
            }
            JsonCommand::SetCueBus { enabled } => EngineCommand::SetCueBus { enabled },
            JsonCommand::BtConnect { mac, force_rebond } => {
                EngineCommand::BtConnect { mac, force_rebond }
            }
            JsonCommand::BtPowerOff { mac } => EngineCommand::BtPowerOff { mac },
        };
        match handle.core.dispatch(cmd) {
            Ok(()) => STATUS_OK,
            Err(e) => {
                set_last_error(e);
                STATUS_QUEUE_FULL
            }
        }
    }))
    .unwrap_or_else(|_| {
        set_last_error("Internal panic in pulsepad_dispatch_json_cmd");
        STATUS_INTERNAL_PANIC
    })
}

/// Lane 1/2: Unified request/response JSON RPC entrypoint (never holds an outer lock across BT/WASAPI probes!).
///
/// # Safety
/// `engine` must be a live handle, `req_utf8` readable for `req_len`, `out_utf8` writable for `cap` (or null),
/// and `out_len` writable (or null).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pulsepad_invoke_json(
    engine: *mut PulsePadEngineHandle,
    req_utf8: *const u8,
    req_len: u32,
    out_utf8: *mut u8,
    cap: u32,
    out_len: *mut u32,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if engine.is_null() || req_utf8.is_null() || req_len == 0 || req_len > MAX_JSON_REQ_BYTES {
            set_last_error("Invalid JSON RPC request buffer");
            return STATUS_INVALID_ARG;
        }
        let slice = unsafe { std::slice::from_raw_parts(req_utf8, req_len as usize) };
        let Some(handle) = lookup_engine(engine) else {
            return STATUS_NULL_PTR;
        };
        let engine_token = engine as usize;

        // Parse before executing so malformed requests always return STATUS_INVALID_ARG immediately.
        let req: JsonRpcRequest = match serde_json::from_slice(slice) {
            Ok(r) => r,
            Err(e) => {
                set_last_error(format!("JSON RPC parse error: {e}"));
                return STATUS_INVALID_ARG;
            }
        };

        invoke_json_with_retry_cache(engine_token, slice, out_utf8, cap, out_len, || match req {
            JsonRpcRequest::QueryDriverEnv => {
                let (vg, hh) = handle.core.query_driver_env_status();
                let payload = DriverEnvJson {
                    os_build: handle.core.os_build,
                    process_loopback_supported: handle.core.process_loopback_supported,
                    vigem_installed: vg,
                    duocontroller_installed: false,
                    hidhide: hh,
                };
                serde_json::to_string(&payload).map_err(|e| e.to_string())
            }
            JsonRpcRequest::HidhideWhitelistSelf => handle
                .core
                .hidhide_whitelist_self()
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::HidhideSetActive { active } => handle
                .core
                .hidhide_set_active(active)
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::HidhideSetCloak {
                slot,
                generation,
                cloaked,
            } => handle
                .core
                .hidhide_set_cloak(slot, generation, cloaked)
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::ProfilesGet => {
                let store = handle.core.get_profile_store();
                serde_json::to_string(&store).map_err(|e| e.to_string())
            }
            JsonRpcRequest::ProfileUpsert { profile, flush_now } => handle
                .core
                .upsert_profile(*profile, flush_now)
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::ProfileSetActive { profile_id } => handle
                .core
                .set_active_profile(&profile_id)
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::ProfileAssignSlot {
                slot,
                generation,
                profile_id,
            } => handle
                .core
                .assign_slot_profile(slot, generation, &profile_id)
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::ProfileDelete { profile_id } => handle
                .core
                .delete_profile(&profile_id)
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::ProfilesFlush => handle
                .core
                .flush_profiles_now()
                .map(|()| r#"{"ok":true}"#.to_string()),
            // Lane 2 blocking OS probes: ZERO locks held!
            JsonRpcRequest::QueryBtCandidates { active_inquiry } => {
                bluetooth::list_bt_controllers(active_inquiry).and_then(|list| {
                    let out: Vec<BtCandidateJson> = list
                        .into_iter()
                        .map(|c| BtCandidateJson {
                            mac_text: c.mac_string(),
                            mac: c.mac_bytes,
                            name: c.name,
                            connected: c.connected,
                            remembered: c.remembered,
                            authenticated: c.authenticated,
                        })
                        .collect();
                    serde_json::to_string(&out).map_err(|e| e.to_string())
                })
            }
            JsonRpcRequest::QueryAudioTopology => {
                let endpoints = wasapi::list_render_endpoints()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|ep| AudioEndpointJson {
                        id: ep.id,
                        name: ep.name,
                        is_default: ep.is_default,
                        is_ambient_silent_sink: ep.is_ambient_silent_sink,
                        is_sony_controller_usb: ep.is_sony_controller_usb,
                        sink_tag: ep.sink_tag,
                        container_id: ep.container_id,
                    })
                    .collect();
                let sessions = wasapi::list_active_audio_sessions()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|s| AudioSessionJson {
                        pid: s.pid,
                        exe_name: s.exe_name,
                        is_active: s.is_active,
                    })
                    .collect();
                let topo = AudioTopologyJson {
                    os_build: handle.core.os_build,
                    process_loopback_supported: handle.core.process_loopback_supported,
                    endpoints,
                    sessions,
                };
                serde_json::to_string(&topo).map_err(|e| e.to_string())
            }
            JsonRpcRequest::ComponentsQuery => {
                let inv = handle.core.components.query_inventory(&handle.core);
                serde_json::to_string(&inv).map_err(|e| e.to_string())
            }
            JsonRpcRequest::ComponentsCheckUpdates => handle
                .core
                .components
                .start_check_updates(Arc::clone(&handle.core))
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::ComponentsTaskStatus => {
                let st = handle.core.components.task_status();
                serde_json::to_string(&st).map_err(|e| e.to_string())
            }
            JsonRpcRequest::ComponentsInstallOrUpdate { component } => handle
                .core
                .components
                .start_install_or_update(Arc::clone(&handle.core), component)
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::ComponentsUninstall { component } => handle
                .core
                .components
                .start_uninstall(Arc::clone(&handle.core), component)
                .and_then(|st| serde_json::to_string(&st).map_err(|e| e.to_string())),
            JsonRpcRequest::ComponentsCancelTask => {
                let st = handle.core.components.cancel_task();
                serde_json::to_string(&st).map_err(|e| e.to_string())
            }
        })
    }))
    .unwrap_or_else(|_| {
        set_last_error("Internal panic in pulsepad_invoke_json");
        STATUS_INTERNAL_PANIC
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_v4_sizes_and_offsets_match_header_contract() {
        assert_eq!(pulsepad_abi_version(), 4);
        assert_eq!(pulsepad_slot_size(), 352);
        assert_eq!(pulsepad_snapshot_size(), 3048);
    }

    #[test]
    fn write_json_out_exact_two_call_sizing_succeeds_at_exact_out_len() {
        let payload = r#"{"ok":true}"#;
        let mut out_len = 0u32;
        assert_eq!(
            write_json_out(payload, std::ptr::null_mut(), 0, &mut out_len),
            STATUS_BUFFER_TOO_SMALL
        );
        assert_eq!(out_len as usize, payload.len());

        // Exact cap == out_len MUST succeed (length-delimited UTF-8, no extra +1 mismatch!)
        let mut buf = vec![0u8; out_len as usize];
        assert_eq!(
            write_json_out(payload, buf.as_mut_ptr(), out_len, &mut out_len),
            STATUS_OK
        );
        assert_eq!(std::str::from_utf8(&buf).unwrap(), payload);
    }

    #[test]
    fn retry_cache_prevents_double_execution_on_buffer_too_small() {
        let req = br#"{"op":"profile_delete","profile_id":"custom-1"}"#;
        let payload = "x".repeat(20_000);
        let mut exec_count = 0usize;
        let mut out_len = 0u32;

        // Call 1 with undersized buffer executes mutation ONCE and caches payload
        let mut small = vec![0u8; 64];
        let rc1 = invoke_json_with_retry_cache(77, req, small.as_mut_ptr(), 64, &mut out_len, || {
            exec_count += 1;
            Ok(payload.clone())
        });
        assert_eq!(rc1, STATUS_BUFFER_TOO_SMALL);
        assert_eq!(out_len as usize, payload.len());
        assert_eq!(exec_count, 1);

        // Call 2 with exact sized buffer replays cached payload WITHOUT re-executing!
        let mut exact = vec![0u8; out_len as usize];
        let rc2 =
            invoke_json_with_retry_cache(77, req, exact.as_mut_ptr(), out_len, &mut out_len, || {
                exec_count += 1;
                Err("must not re-execute on retry".into())
            });
        assert_eq!(rc2, STATUS_OK);
        assert_eq!(exec_count, 1);
        assert_eq!(std::str::from_utf8(&exact).unwrap(), payload);

        // Subsequent identical request executes fresh (cache was consumed!)
        let rc3 =
            invoke_json_with_retry_cache(77, req, exact.as_mut_ptr(), out_len, &mut out_len, || {
                exec_count += 1;
                Ok(r#"{"ok":true}"#.into())
            });
        assert_eq!(rc3, STATUS_OK);
        assert_eq!(exec_count, 2);
    }

    #[test]
    fn reject_oversized_rpc_over_256kib() {
        let mut out_len = 0u32;
        let dummy = [b'{'; 4];
        let rc = unsafe {
            pulsepad_invoke_json(
                std::ptr::dangling_mut::<PulsePadEngineHandle>(),
                dummy.as_ptr(),
                MAX_JSON_REQ_BYTES + 1,
                std::ptr::null_mut(),
                0,
                &mut out_len,
            )
        };
        assert_eq!(rc, STATUS_INVALID_ARG);
    }

    #[test]
    fn json_rpc_parses_v3_commands_and_all_11_trigger_variants() {
        use pulsepad_core::TriggerEffectConfig;

        // Verify new v3 RPC schemas deserialize cleanly without field drift
        let r1: JsonRpcRequest = serde_json::from_str(
            r#"{"op":"hidhide_set_cloak","slot":0,"generation":42,"cloaked":true}"#,
        )
        .expect("hidhide_set_cloak");
        assert!(matches!(
            r1,
            JsonRpcRequest::HidhideSetCloak {
                slot: 0,
                generation: 42,
                cloaked: true
            }
        ));

        let r2: JsonRpcRequest =
            serde_json::from_str(r#"{"op":"profile_set_active","profile_id":"default"}"#)
                .expect("profile_set_active");
        assert!(matches!(r2, JsonRpcRequest::ProfileSetActive { .. }));

        let r2b: JsonRpcRequest = serde_json::from_str(
            r#"{"op":"profile_assign_slot","slot":3,"generation":99,"profile_id":"fps"}"#,
        )
        .expect("profile_assign_slot");
        assert!(matches!(
            r2b,
            JsonRpcRequest::ProfileAssignSlot {
                slot: 3,
                generation: 99,
                ..
            }
        ));

        let r3: JsonRpcRequest =
            serde_json::from_str(r#"{"op":"profiles_flush"}"#).expect("profiles_flush");
        assert!(matches!(r3, JsonRpcRequest::ProfilesFlush));

        let r4: JsonRpcRequest =
            serde_json::from_str(r#"{"op":"query_bt_candidates"}"#).expect("query_bt_candidates");
        assert!(matches!(
            r4,
            JsonRpcRequest::QueryBtCandidates {
                active_inquiry: false
            }
        ));

        // Verify all 11 TriggerEffectConfig variants survive profile_upsert JSON parsing losslessly
        let variants = [
            TriggerEffectConfig::Off,
            TriggerEffectConfig::Continuous {
                start: 30,
                force: 180,
            },
            TriggerEffectConfig::Section {
                start: 40,
                end: 160,
                force: 200,
            },
            TriggerEffectConfig::Vibration {
                frequency: 45,
                force: 150,
                start: 20,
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
                start_zone: 2,
                end_zone: 7,
                strength: 6,
                snap_force: 4,
            },
            TriggerEffectConfig::Galloping {
                start_zone: 1,
                end_zone: 8,
                first_foot: 2,
                second_foot: 5,
                frequency: 20,
            },
            TriggerEffectConfig::Weapon {
                start_zone: 2,
                end_zone: 6,
                strength: 7,
            },
            TriggerEffectConfig::MultiZoneVibration {
                amplitudes: [0, 2, 4, 6, 8, 8, 6, 4, 2, 0],
                frequency: 35,
            },
            TriggerEffectConfig::Machine {
                start_zone: 1,
                end_zone: 8,
                amplitude_a: 3,
                amplitude_b: 7,
                frequency: 30,
                period: 4,
            },
        ];

        for trig in variants {
            let mut p = ControllerProfile::preset_default();
            p.trigger_left = trig;
            p.trigger_right = trig;
            let payload = serde_json::json!({
                "op": "profile_upsert",
                "profile": p,
                "flush_now": false,
            });
            let parsed: JsonRpcRequest = serde_json::from_value(payload).expect("profile_upsert");
            match parsed {
                JsonRpcRequest::ProfileUpsert { profile, flush_now } => {
                    assert!(!flush_now);
                    assert_eq!(profile.trigger_left, trig);
                    assert_eq!(profile.trigger_right, trig);
                }
                _ => panic!("unexpected variant"),
            }
        }
    }
}
