//! Windows 10/11 WASAPI Audio Subsystem (dedicated COM MTA helpers):
//! - Windows build check (`Build >= 20348` gate for Win11 Per-App Process Loopback)
//! - Active render endpoint enumeration + offline Silent/Secondary Sink tagging + `ContainerId` matching
//! - `IAudioSessionManager2` active audio app session enumeration across ALL active render endpoints
//! - Canonical 48 kHz single-copy `PcmRing` (resampling once inside the capture thread)
//! - Alignment-safe `ptr::read_unaligned` + `cbSize >= 22` mix format & sample decoding
//! - Non-blocking `WasapiLoopbackHandle::start` with `Arc<AtomicU8>` `AudioErrorCode`, 1 Hz default-device
//!   rebind, dynamic acoustic feedback-loop blocking (`FeedbackLoopBlocked`), explicit disconnected
//!   endpoint reporting (`EndpointLost`), and RICOCHET-safe dead-PID detection (`TargetPidExited`)
//! - Optional `WasapiRenderHandle` (4-ch DualSense USB interleave + one-shot 480 ms USB test chirps)

use crate::hid::format_guid_braced;
use parking_lot::{Mutex, RwLock};
use pulsepad_codecs::{StereoCubicResampler, downmix_to_stereo_f32};
use pulsepad_core::{AudioErrorCode, HapticsDspConfig, HapticsMixPolicy};
use pulsepad_dsp::{BassHapticsDsp, MicroAsrcController};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, GetLastError, HANDLE,
    PROPERTYKEY, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync, AudioSessionStateActive,
    DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::KSDATAFORMAT_SUBTYPE_PCM;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, IAgileObject, IAgileObject_Impl, STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{
    CreateEventW, GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, SetEvent, WaitForSingleObject,
};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{GUID, Interface, PCWSTR, PWSTR, Result as WinResult, implement};
use zeroize::Zeroize;

pub const CANONICAL_AUDIO_SR: u32 = 48_000;
pub const PCM_RING_CAPACITY_FRAMES: usize = 4096;

const WAVE_FORMAT_PCM_TAG: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// Standard `PKEY_Device_ContainerId` `{8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}, 2` (stored as `VT_LPWSTR` GUID).
const PKEY_DEVICE_CONTAINER_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c),
    pid: 2,
};

/// Single-copy canonical 48 kHz interleaved stereo float32 ring buffer shared between
/// the WASAPI capture thread and real-time audio/haptics consumers.
pub struct PcmRing {
    buf: [f32; PCM_RING_CAPACITY_FRAMES * 2],
    read_pos: usize,
    len: usize,
    head_seq: u64,
    pub stream_gen: u64,
}

impl PcmRing {
    pub fn new() -> Self {
        Self {
            buf: [0.0; PCM_RING_CAPACITY_FRAMES * 2],
            read_pos: 0,
            len: 0,
            head_seq: 0,
            stream_gen: 0,
        }
    }

    pub fn len_frames(&self) -> usize {
        self.len
    }

    pub fn clear(&mut self) {
        self.buf.zeroize();
        self.read_pos = 0;
        self.len = 0;
        self.head_seq = 0;
        self.stream_gen = self.stream_gen.wrapping_add(1);
    }

    /// Push interleaved 48 kHz stereo frames; overwrites oldest frames on overflow so latency stays bounded.
    pub fn push_interleaved(&mut self, stereo_48k: &[f32]) {
        let frames = stereo_48k.len() / 2;
        if frames == 0 {
            return;
        }
        let start_frame = frames.saturating_sub(PCM_RING_CAPACITY_FRAMES);
        let to_push = frames - start_frame;
        if self.len + to_push > PCM_RING_CAPACITY_FRAMES {
            let drop_frames = (self.len + to_push) - PCM_RING_CAPACITY_FRAMES;
            self.read_pos = (self.read_pos + drop_frames) % PCM_RING_CAPACITY_FRAMES;
            self.len -= drop_frames;
            self.head_seq = self.head_seq.wrapping_add(drop_frames as u64);
        }
        for i in 0..to_push {
            let src = (start_frame + i) * 2;
            let dst = ((self.read_pos + self.len) % PCM_RING_CAPACITY_FRAMES) * 2;
            self.buf[dst] = stereo_48k[src];
            self.buf[dst + 1] = stereo_48k[src + 1];
            self.len += 1;
        }
    }

    /// Peek up to `out.len() / 2` stereo frames into `out` without advancing `read_pos`.
    pub fn peek_interleaved(&self, out: &mut [f32]) -> usize {
        let req = out.len() / 2;
        let take = req.min(self.len);
        for i in 0..take {
            let src = ((self.read_pos + i) % PCM_RING_CAPACITY_FRAMES) * 2;
            out[i * 2] = self.buf[src];
            out[i * 2 + 1] = self.buf[src + 1];
        }
        take
    }

    /// Peek stereo frames together with `(stream_gen, head_seq)` so a subsequent `consume_with_cursor`
    /// remains exact even if a concurrent writer overflows or clears the ring between peek and consume.
    pub fn peek_with_cursor(&self, out: &mut [f32]) -> (usize, u64, u64) {
        (self.peek_interleaved(out), self.stream_gen, self.head_seq)
    }

    /// Advance `read_pos` by up to `frames` stereo frames.
    pub fn consume_frames(&mut self, frames: usize) {
        let take = frames.min(self.len);
        self.read_pos = (self.read_pos + take) % PCM_RING_CAPACITY_FRAMES;
        self.len -= take;
        self.head_seq = self.head_seq.wrapping_add(take as u64);
    }

    /// Drop strictly the oldest excess frames so at most `max_keep_frames` freshest stereo frames
    /// remain buffered (preserving continuous audio & `stream_gen` instead of wiping the ring to
    /// silence on transient OS scheduling stalls or initial startup bursts).
    pub fn trim_oldest_to(&mut self, max_keep_frames: usize) -> usize {
        if self.len <= max_keep_frames {
            return 0;
        }
        let drop_frames = self.len - max_keep_frames;
        self.consume_frames(drop_frames);
        drop_frames
    }

    /// Advance `read_pos` relative to a prior `peek_with_cursor`, accounting for any frames already
    /// dropped by overflow and ignoring stale consumes after `clear()`.
    pub fn consume_with_cursor(&mut self, expected_gen: u64, peeked_head_seq: u64, consumed: usize) {
        if self.stream_gen != expected_gen {
            return;
        }
        let already_dropped = self.head_seq.wrapping_sub(peeked_head_seq) as usize;
        let remaining = consumed.saturating_sub(already_dropped);
        self.consume_frames(remaining);
    }

    /// Pop up to `out.len() / 2` stereo frames into `out`, returning the number of frames popped.
    pub fn pop_interleaved(&mut self, out: &mut [f32]) -> usize {
        let take = self.peek_interleaved(out);
        self.consume_frames(take);
        take
    }
}

impl Default for PcmRing {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PcmRing {
    fn drop(&mut self) {
        self.buf.zeroize();
    }
}

struct OwnedEvent(HANDLE);
unsafe impl Send for OwnedEvent {}
unsafe impl Sync for OwnedEvent {}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct CoTaskMemGuard<T>(*mut T);

impl<T> Drop for CoTaskMemGuard<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CoTaskMemFree(Some(self.0 as *const c_void)) };
        }
    }
}

fn pwstr_to_string_and_free(pw: PWSTR) -> String {
    let _guard = CoTaskMemGuard(pw.0);
    unsafe { pw.to_string().unwrap_or_default() }
}

/// Render audio endpoint visible in Windows Sound settings.
#[derive(Clone, Debug)]
pub struct AudioRenderEndpoint {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub is_ambient_silent_sink: bool,
    pub is_sony_controller_usb: bool,
    /// Offline UI classification badge (`"Steam Sink"`, `"Virtual Sink"`, `"USB Controller"`, `"Monitor Audio"`, or `""`).
    pub sink_tag: String,
    pub container_id: Option<String>,
}

/// Active audio-emitting Windows application session (resolved via `IAudioSessionManager2`).
#[derive(Clone, Debug)]
pub struct ActiveAudioAppSession {
    pub pid: u32,
    pub exe_name: String,
    pub is_active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SampleEncoding {
    Float32,
    Pcm16,
    Pcm24Packed,
    Pcm32,
}

/// Read the Windows OS Build number (e.g., `19045` for Win10 22H2, `22631`/`26300` for Win11).
pub fn windows_build_number() -> u32 {
    let subkey: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "CurrentBuildNumber\0".encode_utf16().collect();
    let mut buf = [0u16; 32];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..len]);
        s.trim().parse::<u32>().unwrap_or(0)
    } else {
        0
    }
}

/// True on Windows 11 / Windows Server 2022 (`Build >= 20348`) where `VAD\Process_Loopback` exists.
pub fn supports_process_loopback() -> bool {
    windows_build_number() >= 20348
}

/// Run a closure on a dedicated temporary COM MTA thread so Flutter's STA UI thread is never touched.
fn run_on_mta<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    thread::Builder::new()
        .name("pulsepad-wasapi-mta".into())
        .spawn(move || {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let need_uninit = hr.is_ok();
            let res = f();
            if need_uninit {
                unsafe { CoUninitialize() };
            }
            res
        })
        .map_err(|e| format!("spawn MTA thread failed: {e}"))?
        .join()
        .map_err(|_| "WASAPI MTA helper panicked".to_string())?
}

/// Enumerate active Windows render endpoints with 100% offline local sink detection & `ContainerId`.
pub fn list_render_endpoints() -> Result<Vec<AudioRenderEndpoint>, String> {
    run_on_mta(|| unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator failed: {e}"))?;

        let default_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| d.GetId().ok())
            .map(pwstr_to_string_and_free)
            .unwrap_or_default();

        let collection = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|e| format!("EnumAudioEndpoints failed: {e}"))?;
        let count = collection
            .GetCount()
            .map_err(|e| format!("GetCount failed: {e}"))?;

        let mut list = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(dev) = collection.Item(i) else {
                continue;
            };
            let id = dev
                .GetId()
                .ok()
                .map(pwstr_to_string_and_free)
                .unwrap_or_default();
            let prop_store = dev.OpenPropertyStore(STGM_READ).ok();
            let name = prop_store
                .as_ref()
                .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName).ok())
                .map(|pv| pv.to_string())
                .unwrap_or_else(|| "Audio Output".into());
            let container_id = prop_store
                .as_ref()
                .and_then(|s| s.GetValue(&PKEY_DEVICE_CONTAINER_ID).ok())
                .map(|pv| pv.to_string())
                .filter(|s| !s.trim().is_empty());

            let lower = name.to_ascii_lowercase();
            let is_steam_sink =
                lower.contains("steam streaming") || lower.contains("steamstreamingspeakers");
            let is_virtual_sink = lower.contains("virtual audio")
                || lower.contains("voicemeeter")
                || lower.contains("wave link")
                || lower.contains("steelseries sonar")
                || lower.contains("nvidia broadcast");
            let is_sony = lower.contains("dualsense")
                || lower.contains("wireless controller")
                || lower.contains("dualshock");
            let is_monitor = lower.contains("hdmi")
                || lower.contains("displayport")
                || lower.contains("nvidia high definition")
                || lower.contains("amd high definition");

            let is_ambient = is_steam_sink || is_virtual_sink || (is_monitor && id != default_id);
            let sink_tag = if is_sony {
                "USB Controller".to_string()
            } else if is_steam_sink {
                "Steam Sink".to_string()
            } else if is_virtual_sink {
                "Virtual Sink".to_string()
            } else if is_monitor {
                "Monitor Audio".to_string()
            } else {
                String::new()
            };

            list.push(AudioRenderEndpoint {
                is_default: !default_id.is_empty() && id == default_id,
                is_ambient_silent_sink: is_ambient,
                is_sony_controller_usb: is_sony,
                sink_tag,
                container_id,
                id,
                name,
            });
        }
        Ok(list)
    })
}

/// Resolve the active Windows WASAPI render endpoint ID matching a USB controller's `DEVPKEY_Device_ContainerId`.
pub fn find_usb_render_endpoint_by_container_id(container_id: &GUID) -> Option<String> {
    let want = format_guid_braced(container_id);
    let list = list_render_endpoints().ok()?;
    list.into_iter()
        .find(|ep| {
            ep.container_id
                .as_deref()
                .is_some_and(|cid| cid.eq_ignore_ascii_case(&want))
        })
        .map(|ep| ep.id)
}

/// Enumerate active audio-emitting app sessions across ALL active Windows render endpoints.
pub fn list_active_audio_sessions() -> Result<Vec<ActiveAudioAppSession>, String> {
    run_on_mta(|| unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator failed: {e}"))?;
        let collection = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|e| format!("EnumAudioEndpoints failed: {e}"))?;
        let dev_count = collection
            .GetCount()
            .map_err(|e| format!("GetCount failed: {e}"))?;

        let pid_names = snapshot_process_names();
        let self_pid = std::process::id();
        let mut sessions: Vec<ActiveAudioAppSession> = Vec::new();

        for d_idx in 0..dev_count {
            let Ok(device) = collection.Item(d_idx) else {
                continue;
            };
            let Ok(mgr): WinResult<IAudioSessionManager2> = device.Activate(CLSCTX_ALL, None)
            else {
                continue;
            };
            let Ok(session_enum) = mgr.GetSessionEnumerator() else {
                continue;
            };
            let Ok(count) = session_enum.GetCount() else {
                continue;
            };

            for i in 0..count {
                let Ok(ctrl) = session_enum.GetSession(i) else {
                    continue;
                };
                let Ok(ctrl2): WinResult<IAudioSessionControl2> = ctrl.cast() else {
                    continue;
                };
                let Ok(pid) = ctrl2.GetProcessId() else {
                    continue;
                };
                if pid == 0 || pid == self_pid {
                    continue;
                }
                let state = ctrl2.GetState().ok();
                let is_active = state == Some(AudioSessionStateActive);
                let exe_name = pid_names
                    .iter()
                    .find(|(p, _)| *p == pid)
                    .map(|(_, n)| n.clone())
                    .unwrap_or_else(|| format!("PID {pid}"));

                if let Some(existing) = sessions.iter_mut().find(|s| s.pid == pid) {
                    existing.is_active |= is_active;
                } else {
                    sessions.push(ActiveAudioAppSession {
                        pid,
                        exe_name,
                        is_active,
                    });
                }
            }
        }
        sessions.sort_by_key(|s| (!s.is_active, s.exe_name.to_ascii_lowercase()));
        Ok(sessions)
    })
}

/// Opt-in sync: toggle or set mute on Windows default capture (microphone) endpoint.
pub fn set_windows_default_mic_mute(muted: bool) -> Result<(), String> {
    run_on_mta(move || unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator failed: {e}"))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .map_err(|e| format!("No default Windows capture device: {e}"))?;
        let vol: IAudioEndpointVolume = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("IAudioEndpointVolume failed: {e}"))?;
        vol.SetMute(muted, std::ptr::null())
            .map_err(|e| format!("SetMute failed: {e}"))?;
        Ok(())
    })
}

/// RICOCHET-safe PID liveness probe:
/// - `ERROR_ACCESS_DENIED (5)` (protected kernel anti-cheat game) is treated as **ALIVE**!
/// - Returns `false` (exited) ONLY on `ERROR_INVALID_PARAMETER (87)` or `GetExitCodeProcess != STILL_ACTIVE (259)`.
pub fn is_target_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let handle = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        )
        .or_else(|_| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid))
    };
    match handle {
        Ok(h) => {
            let mut code = 0u32;
            let ok = unsafe { GetExitCodeProcess(h, &mut code) }.is_ok();
            let _ = unsafe { CloseHandle(h) };
            if ok { code == STILL_ACTIVE.0 as u32 } else { true }
        }
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_ACCESS_DENIED {
                true
            } else {
                err != ERROR_INVALID_PARAMETER
            }
        }
    }
}

/// Fan-out sink shared between a WASAPI capture thread and 1..N controller subscribers.
pub(crate) type CaptureSubscriberMap = Mutex<Vec<(u64, Arc<Mutex<PcmRing>>)>>;

/// Global multi-controller shared WASAPI capture hub:
/// - Spawns strictly ONE `WasapiLoopbackHandle` per unique `(target_pid, endpoint_id)` across all
///   1..8 controllers, fanning canonical 48 kHz stereo PCM into each subscriber's private `PcmRing`.
/// - Tracks ALL active USB mirror endpoints globally (ref-counted) so ANY slot capturing default
///   or explicit system audio blocks acoustic feedback loops against ANY other slot's USB mirror.
pub struct SharedAudioCaptureHub {
    next_sub_id: AtomicU64,
    streams: Mutex<HashMap<(u32, String), SharedCaptureEntry>>,
    active_mirrors: Arc<RwLock<HashMap<String, usize>>>,
}

struct SharedCaptureEntry {
    handle: WasapiLoopbackHandle,
    subscribers: Arc<CaptureSubscriberMap>,
    error_code: Arc<AtomicU8>,
    is_silent: Arc<AtomicBool>,
}

/// Active subscription to a shared WASAPI capture stream. Automatically unsubscribes on Drop
/// and stops the underlying WASAPI capture thread when the last subscriber disconnects.
pub struct AudioCaptureSubscription {
    hub: Arc<SharedAudioCaptureHub>,
    key: (u32, String),
    sub_id: u64,
    ring: Arc<Mutex<PcmRing>>,
    error_code: Arc<AtomicU8>,
    is_silent: Arc<AtomicBool>,
}

impl AudioCaptureSubscription {
    pub fn ring(&self) -> &Arc<Mutex<PcmRing>> {
        &self.ring
    }

    pub fn error_code(&self) -> AudioErrorCode {
        AudioErrorCode::from_u8(self.error_code.load(Ordering::Relaxed))
    }

    pub fn is_silent(&self) -> bool {
        self.is_silent.load(Ordering::Relaxed)
    }

    pub fn is_silent_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.is_silent)
    }
}

impl Drop for AudioCaptureSubscription {
    fn drop(&mut self) {
        self.hub.unsubscribe(&self.key, self.sub_id);
    }
}

/// RAII lease registering an active USB controller WASAPI mirror endpoint into `SharedAudioCaptureHub`
/// so no slot can accidentally loop back audio from an active USB mirror target.
pub struct ActiveMirrorEndpointGuard {
    hub: Arc<SharedAudioCaptureHub>,
    endpoint_id: String,
}

impl Drop for ActiveMirrorEndpointGuard {
    fn drop(&mut self) {
        self.hub.unregister_active_mirror(&self.endpoint_id);
    }
}

impl SharedAudioCaptureHub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            next_sub_id: AtomicU64::new(1),
            streams: Mutex::new(HashMap::new()),
            active_mirrors: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    /// Register an active USB mirror render endpoint ID; returns an RAII guard that unregisters on drop.
    pub fn register_active_mirror(self: &Arc<Self>, endpoint_id: &str) -> ActiveMirrorEndpointGuard {
        let norm = endpoint_id.trim().to_ascii_lowercase();
        if !norm.is_empty() {
            let mut map = self.active_mirrors.write();
            *map.entry(norm.clone()).or_insert(0) += 1;
        }
        ActiveMirrorEndpointGuard {
            hub: Arc::clone(self),
            endpoint_id: norm,
        }
    }

    fn unregister_active_mirror(&self, norm_endpoint_id: &str) {
        if norm_endpoint_id.is_empty() {
            return;
        }
        let mut map = self.active_mirrors.write();
        if let Some(count) = map.get_mut(norm_endpoint_id) {
            if *count <= 1 {
                map.remove(norm_endpoint_id);
            } else {
                *count -= 1;
            }
        }
    }

    /// Subscribe to canonical 48 kHz stereo PCM for `(target_pid, endpoint_id)`, sharing an
    /// existing WASAPI capture thread whenever another controller already listens to the same source.
    pub fn subscribe(
        self: &Arc<Self>,
        target_pid: u32,
        endpoint_id: &str,
    ) -> Result<AudioCaptureSubscription, String> {
        let trimmed = endpoint_id.trim();
        let use_pid_key = target_pid > 0 && supports_process_loopback();
        let key = (
            target_pid,
            if use_pid_key {
                String::new()
            } else {
                trimmed.to_ascii_lowercase()
            },
        );
        let sub_id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let ring = Arc::new(Mutex::new(PcmRing::new()));

        let mut streams = self.streams.lock();
        if let Some(entry) = streams.get(&key) {
            entry.subscribers.lock().push((sub_id, Arc::clone(&ring)));
            return Ok(AudioCaptureSubscription {
                hub: Arc::clone(self),
                key,
                sub_id,
                ring,
                error_code: Arc::clone(&entry.error_code),
                is_silent: Arc::clone(&entry.is_silent),
            });
        }

        let subscribers: Arc<CaptureSubscriberMap> =
            Arc::new(Mutex::new(vec![(sub_id, Arc::clone(&ring))]));
        let ep_opt = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
        let handle = WasapiLoopbackHandle::start_shared(
            target_pid,
            ep_opt,
            None,
            Some(Arc::clone(&self.active_mirrors)),
            Arc::clone(&subscribers),
        )?;
        let error_code = Arc::clone(&handle.error_code);
        let is_silent = Arc::clone(&handle.is_silent);

        streams.insert(
            key.clone(),
            SharedCaptureEntry {
                handle,
                subscribers,
                error_code: Arc::clone(&error_code),
                is_silent: Arc::clone(&is_silent),
            },
        );

        Ok(AudioCaptureSubscription {
            hub: Arc::clone(self),
            key,
            sub_id,
            ring,
            error_code,
            is_silent,
        })
    }

    fn unsubscribe(&self, key: &(u32, String), sub_id: u64) {
        let mut to_stop: Option<WasapiLoopbackHandle> = None;
        {
            let mut streams = self.streams.lock();
            if let Some(entry) = streams.get(key) {
                let mut subs = entry.subscribers.lock();
                subs.retain(|(id, _)| *id != sub_id);
                let empty = subs.is_empty();
                drop(subs);
                if empty && let Some(removed) = streams.remove(key) {
                    to_stop = Some(removed.handle);
                }
            }
        }
        // Join the stopped WASAPI capture thread strictly OUTSIDE `self.streams` lock!
        if let Some(mut h) = to_stop {
            h.stop();
        }
    }

    /// Number of active underlying OS WASAPI capture streams (used in unit tests & diagnostics).
    pub fn active_stream_count(&self) -> usize {
        self.streams.lock().len()
    }
}

/// Non-blocking WASAPI loopback capture handle writing canonical 48 kHz stereo PCM into `Arc<Mutex<PcmRing>>`.
pub struct WasapiLoopbackHandle {
    running: Arc<AtomicBool>,
    error_code: Arc<AtomicU8>,
    is_silent: Arc<AtomicBool>,
    blocked_render_id: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl WasapiLoopbackHandle {
    /// Start shared-mode WASAPI capture asynchronously on a dedicated MTA thread (returns immediately,
    /// NEVER blocking real-time audio workers!).
    /// - Publishes live status via `error_code()` (`AudioErrorCode`).
    /// - When `blocked_render_endpoint_id` matches the resolved capture endpoint (at startup OR on
    ///   1 Hz Windows default-device change), blocks capture cleanly with `AudioErrorCode::FeedbackLoopBlocked`.
    pub fn start(
        target_pid: u32,
        endpoint_id: Option<String>,
        blocked_render_endpoint_id: Option<String>,
        ring: Arc<Mutex<PcmRing>>,
    ) -> Result<Self, String> {
        let subscribers: Arc<CaptureSubscriberMap> = Arc::new(Mutex::new(vec![(1, ring)]));
        Self::start_shared(
            target_pid,
            endpoint_id,
            blocked_render_endpoint_id,
            None,
            subscribers,
        )
    }

    fn start_shared(
        target_pid: u32,
        endpoint_id: Option<String>,
        blocked_render_endpoint_id: Option<String>,
        global_active_mirrors: Option<Arc<RwLock<HashMap<String, usize>>>>,
        subscribers: Arc<CaptureSubscriberMap>,
    ) -> Result<Self, String> {
        let use_process_loopback = target_pid > 0 && supports_process_loopback();
        let running = Arc::new(AtomicBool::new(true));
        let error_code = Arc::new(AtomicU8::new(AudioErrorCode::Ok as u8));
        let is_silent = Arc::new(AtomicBool::new(true));
        let blocked_render_id = Arc::new(Mutex::new(blocked_render_endpoint_id));

        let run_c = Arc::clone(&running);
        let err_c = Arc::clone(&error_code);
        let sil_c = Arc::clone(&is_silent);
        let blk_c = Arc::clone(&blocked_render_id);

        let handle = thread::Builder::new()
            .name("pulsepad-wasapi-cap".into())
            .spawn(move || {
                let _mmcss = crate::MmcssGuard::enter_pro_audio();
                let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let need_uninit = hr.is_ok();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_capture_supervisor(
                        use_process_loopback,
                        target_pid,
                        endpoint_id.as_deref(),
                        &blk_c,
                        global_active_mirrors.as_deref(),
                        &run_c,
                        &err_c,
                        &sil_c,
                        &subscribers,
                    );
                }));
                if need_uninit {
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|e| format!("WASAPI capture spawn failed: {e}"))?;

        Ok(Self {
            running,
            error_code,
            is_silent,
            blocked_render_id,
            thread: Some(handle),
        })
    }

    pub fn error_code(&self) -> AudioErrorCode {
        AudioErrorCode::from_u8(self.error_code.load(Ordering::Relaxed))
    }

    pub fn is_silent(&self) -> bool {
        self.is_silent.load(Ordering::Relaxed)
    }

    pub fn set_blocked_render_endpoint_id(&self, endpoint_id: Option<String>) {
        *self.blocked_render_id.lock() = endpoint_id;
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

/// Zero-poll Windows WASAPI endpoint hotplug/default-device watcher (`IMMNotificationClient`).
/// Increments `audio_topology_seq` and `structural_seq` whenever endpoints arrive, leave, or
/// change default playback device so the Flutter UI refreshes audio topology automatically.
pub struct WasapiTopologyWatcher {
    stop_event: Arc<OwnedEvent>,
    thread: Option<JoinHandle<()>>,
}

#[implement(IMMNotificationClient)]
struct TopologyNotificationClient {
    audio_topology_seq: Arc<AtomicU32>,
    structural_seq: Arc<AtomicU32>,
}

impl TopologyNotificationClient {
    fn notify(&self) {
        self.audio_topology_seq.fetch_add(1, Ordering::Release);
        self.structural_seq.fetch_add(1, Ordering::Release);
    }
}

impl IMMNotificationClient_Impl for TopologyNotificationClient_Impl {
    fn OnDeviceStateChanged(&self, _pwstrdeviceid: &PCWSTR, _dwnewstate: DEVICE_STATE) -> WinResult<()> {
        self.notify();
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> WinResult<()> {
        self.notify();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> WinResult<()> {
        self.notify();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        _flow: EDataFlow,
        _role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> WinResult<()> {
        self.notify();
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> WinResult<()> {
        Ok(())
    }
}

impl WasapiTopologyWatcher {
    pub fn start(
        audio_topology_seq: Arc<AtomicU32>,
        structural_seq: Arc<AtomicU32>,
    ) -> Option<Self> {
        let ev_raw = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let stop_event = Arc::new(OwnedEvent(ev_raw));
        let stop_c = Arc::clone(&stop_event);

        let handle = thread::Builder::new()
            .name("pulsepad-wasapi-hotplug".into())
            .spawn(move || unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                let need_uninit = hr.is_ok();
                if let Ok(enumerator) =
                    CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                {
                    let client: IMMNotificationClient = TopologyNotificationClient {
                        audio_topology_seq,
                        structural_seq,
                    }
                    .into();
                    if enumerator.RegisterEndpointNotificationCallback(&client).is_ok() {
                        let _ = WaitForSingleObject(stop_c.0, u32::MAX);
                        let _ = enumerator.UnregisterEndpointNotificationCallback(&client);
                    }
                }
                if need_uninit {
                    CoUninitialize();
                }
            })
            .ok()?;

        Some(Self {
            stop_event,
            thread: Some(handle),
        })
    }

    pub fn stop(&mut self) {
        let _ = unsafe { SetEvent(self.stop_event.0) };
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for WasapiTopologyWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Drop for WasapiLoopbackHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct ProcessLoopbackActivator {
    done_event: Arc<OwnedEvent>,
}

impl IAgileObject_Impl for ProcessLoopbackActivator_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for ProcessLoopbackActivator_Impl {
    fn ActivateCompleted(
        &self,
        _op: windows::core::Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> WinResult<()> {
        unsafe {
            let _ = SetEvent(self.done_event.0);
        }
        Ok(())
    }
}

fn activate_process_loopback_client(target_pid: u32) -> Result<IAudioClient, String> {
    unsafe {
        let ev_raw = CreateEventW(None, true, false, None)
            .map_err(|e| format!("CreateEventW failed: {e}"))?;
        let done_event = Arc::new(OwnedEvent(ev_raw));
        let handler: IActivateAudioInterfaceCompletionHandler = ProcessLoopbackActivator {
            done_event: Arc::clone(&done_event),
        }
        .into();

        let mut act_params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: target_pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };

        let mut prop = ManuallyDrop::new(PROPVARIANT::default());
        {
            let raw = &mut prop.Anonymous.Anonymous;
            raw.vt = VT_BLOB;
            raw.Anonymous.blob.cbSize =
                std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32;
            raw.Anonymous.blob.pBlobData = &mut act_params as *mut _ as *mut u8;
        }

        let op = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*prop),
            &handler,
        )
        .map_err(|e| format!("ActivateAudioInterfaceAsync failed: {e}"))?;

        let wait = WaitForSingleObject(done_event.0, 2000);
        if wait != WAIT_OBJECT_0 {
            return Err("Process loopback activation timed out".into());
        }

        let mut hr_result = windows::core::HRESULT(0);
        let mut iface = None;
        op.GetActivateResult(&mut hr_result, &mut iface)
            .map_err(|e| format!("GetActivateResult failed: {e}"))?;
        hr_result
            .ok()
            .map_err(|e| format!("Process loopback HR failed: {e}"))?;

        let unk = iface.ok_or_else(|| "Process loopback returned null interface".to_string())?;
        unk.cast::<IAudioClient>()
            .map_err(|e| format!("Cast to IAudioClient failed: {e}"))
    }
}

fn classify_mix_format(mix_ptr: *const WAVEFORMATEX) -> Result<(u32, usize, SampleEncoding), String> {
    if mix_ptr.is_null() {
        return Err("Null WAVEFORMATEX pointer".into());
    }
    // Alignment-safe unaligned reads throughout!
    let mix = unsafe { std::ptr::read_unaligned(mix_ptr) };
    let sr = mix.nSamplesPerSec;
    let ch = mix.nChannels as usize;
    let bits = mix.wBitsPerSample;
    let fmt_tag = mix.wFormatTag;
    if sr == 0 || ch == 0 {
        return Err("Invalid WASAPI mix format (0 Hz or 0 ch)".into());
    }

    let encoding = match fmt_tag {
        WAVE_FORMAT_IEEE_FLOAT_TAG if bits == 32 => SampleEncoding::Float32,
        WAVE_FORMAT_PCM_TAG => match bits {
            16 => SampleEncoding::Pcm16,
            24 => SampleEncoding::Pcm24Packed,
            32 => SampleEncoding::Pcm32,
            other => return Err(format!("Unsupported PCM bit depth {other}")),
        },
        WAVE_FORMAT_EXTENSIBLE_TAG => {
            let cb_size = mix.cbSize;
            if cb_size < 22 {
                return Err(format!(
                    "Malformed WAVEFORMATEXTENSIBLE cbSize={cb_size} (< 22)"
                ));
            }
            let ext_ptr = mix_ptr as *const WAVEFORMATEXTENSIBLE;
            let sub = unsafe { std::ptr::addr_of!((*ext_ptr).SubFormat).read_unaligned() };
            if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 {
                SampleEncoding::Float32
            } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
                match bits {
                    16 => SampleEncoding::Pcm16,
                    24 => SampleEncoding::Pcm24Packed,
                    32 => SampleEncoding::Pcm32,
                    other => return Err(format!("Unsupported extensible PCM bit depth {other}")),
                }
            } else {
                return Err(format!(
                    "Unsupported WAVEFORMATEXTENSIBLE SubFormat ({bits} bit)"
                ));
            }
        }
        tag => return Err(format!("Unsupported WASAPI format tag 0x{tag:04X}")),
    };
    Ok((sr, ch, encoding))
}

enum CaptureLoopExit {
    Stopped,
    RebindNow,
    Error(AudioErrorCode),
}

fn fanout_push_interleaved(subscribers: &CaptureSubscriberMap, stereo_48k: &[f32]) {
    if stereo_48k.is_empty() {
        return;
    }
    let subs = subscribers.lock();
    for (_, ring) in subs.iter() {
        ring.lock().push_interleaved(stereo_48k);
    }
}

/// Push idle silence ONLY up to `max_fill_frames` per subscriber so genuine audio pauses keep
/// downstream codecs fed without piling up excess stale silence latency when playback resumes.
fn fanout_push_silence_bounded(
    subscribers: &CaptureSubscriberMap,
    silence_48k: &[f32],
    max_fill_frames: usize,
) {
    let want_frames = silence_48k.len() / 2;
    if want_frames == 0 {
        return;
    }
    let subs = subscribers.lock();
    for (_, ring) in subs.iter() {
        let mut g = ring.lock();
        let cur = g.len_frames();
        if cur < max_fill_frames {
            let push_frames = want_frames.min(max_fill_frames - cur);
            g.push_interleaved(&silence_48k[..push_frames * 2]);
        }
    }
}

fn fanout_clear(subscribers: &CaptureSubscriberMap) {
    let subs = subscribers.lock();
    for (_, ring) in subs.iter() {
        ring.lock().clear();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_capture_supervisor(
    use_process_loopback: bool,
    target_pid: u32,
    endpoint_id: Option<&str>,
    blocked_render_id: &Mutex<Option<String>>,
    global_active_mirrors: Option<&RwLock<HashMap<String, usize>>>,
    running: &AtomicBool,
    error_code: &AtomicU8,
    is_silent: &AtomicBool,
    subscribers: &CaptureSubscriberMap,
) {
    let mut backoff_ms = 250u64;

    while running.load(Ordering::Relaxed) {
        if use_process_loopback && !is_target_pid_alive(target_pid) {
            error_code.store(AudioErrorCode::TargetPidExited as u8, Ordering::Relaxed);
            is_silent.store(true, Ordering::Relaxed);
            fanout_clear(subscribers);
            return;
        }

        match run_capture_once(
            use_process_loopback,
            target_pid,
            endpoint_id,
            blocked_render_id,
            global_active_mirrors,
            running,
            error_code,
            is_silent,
            subscribers,
        ) {
            CaptureLoopExit::Stopped => return,
            CaptureLoopExit::RebindNow => {
                is_silent.store(true, Ordering::Relaxed);
                fanout_clear(subscribers);
                backoff_ms = 250;
            }
            CaptureLoopExit::Error(code) => {
                error_code.store(code as u8, Ordering::Relaxed);
                is_silent.store(true, Ordering::Relaxed);
                fanout_clear(subscribers);
                if code == AudioErrorCode::TargetPidExited {
                    return;
                }
                let sleep_ms = if code == AudioErrorCode::FeedbackLoopBlocked {
                    500
                } else {
                    backoff_ms
                };
                let mut slept = 0u64;
                while slept < sleep_ms && running.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(50));
                    slept += 50;
                }
                if code != AudioErrorCode::FeedbackLoopBlocked {
                    backoff_ms = (backoff_ms * 2).min(5000);
                }
            }
        }
    }
}

fn endpoint_matches_blocked(
    resolved_id: &str,
    blocked: &Mutex<Option<String>>,
    global_mirrors: Option<&RwLock<HashMap<String, usize>>>,
) -> bool {
    if resolved_id.is_empty() {
        return false;
    }
    if blocked
        .lock()
        .as_deref()
        .is_some_and(|b| !b.is_empty() && b.eq_ignore_ascii_case(resolved_id))
    {
        return true;
    }
    if let Some(gm) = global_mirrors {
        let lower = resolved_id.to_ascii_lowercase();
        if gm.read().get(&lower).copied().unwrap_or(0) > 0 {
            return true;
        }
    }
    false
}

fn self_pid_feedback_blocked(
    use_process_loopback: bool,
    target_pid: u32,
    blocked: &Mutex<Option<String>>,
    global_mirrors: Option<&RwLock<HashMap<String, usize>>>,
) -> bool {
    if !use_process_loopback || target_pid != std::process::id() {
        return false;
    }
    if blocked.lock().as_deref().is_some_and(|b| !b.is_empty()) {
        return true;
    }
    global_mirrors.is_some_and(|gm| !gm.read().is_empty())
}

#[allow(clippy::too_many_arguments)]
fn run_capture_once(
    use_process_loopback: bool,
    target_pid: u32,
    endpoint_id: Option<&str>,
    blocked_render_id: &Mutex<Option<String>>,
    global_active_mirrors: Option<&RwLock<HashMap<String, usize>>>,
    running: &AtomicBool,
    error_code: &AtomicU8,
    is_silent: &AtomicBool,
    subscribers: &CaptureSubscriberMap,
) -> CaptureLoopExit {
    unsafe {
        let mut bound_endpoint_id = String::new();
        let following_default = !use_process_loopback && endpoint_id.is_none_or(|s| s.is_empty());
        let mut cached_enumerator: Option<IMMDeviceEnumerator> = None;

        let (audio_client, sample_rate, channels, encoding) = if use_process_loopback {
            if self_pid_feedback_blocked(true, target_pid, blocked_render_id, global_active_mirrors)
            {
                return CaptureLoopExit::Error(AudioErrorCode::FeedbackLoopBlocked);
            }
            let Ok(client) = activate_process_loopback_client(target_pid) else {
                return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
            };
            // NEVER call GetMixFormat() on VAD\Process_Loopback (returns E_NOTIMPL on Win11)!
            let wfx = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT_TAG,
                nChannels: 2,
                nSamplesPerSec: CANONICAL_AUDIO_SR,
                nAvgBytesPerSec: CANONICAL_AUDIO_SR * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            if client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    0,
                    0,
                    &wfx,
                    None,
                )
                .is_err()
            {
                return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
            }
            (client, CANONICAL_AUDIO_SR, 2usize, SampleEncoding::Float32)
        } else {
            let Ok(enumerator): WinResult<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
            };

            let device = if let Some(id) = endpoint_id.filter(|s| !s.is_empty()) {
                // Explicit endpoint requested — NEVER silently fall back to default on unplug!
                let wide_id: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
                let Ok(dev) = enumerator.GetDevice(PCWSTR(wide_id.as_ptr())) else {
                    return CaptureLoopExit::Error(AudioErrorCode::EndpointLost);
                };
                bound_endpoint_id = id.to_string();
                dev
            } else {
                let Ok(dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
                    return CaptureLoopExit::Error(AudioErrorCode::EndpointLost);
                };
                bound_endpoint_id = dev
                    .GetId()
                    .ok()
                    .map(pwstr_to_string_and_free)
                    .unwrap_or_default();
                dev
            };
            cached_enumerator = Some(enumerator);

            // Hard global feedback-loop gate BEFORE opening capture stream!
            if endpoint_matches_blocked(&bound_endpoint_id, blocked_render_id, global_active_mirrors)
            {
                return CaptureLoopExit::Error(AudioErrorCode::FeedbackLoopBlocked);
            }

            let Ok(client): WinResult<IAudioClient> = device.Activate(CLSCTX_ALL, None) else {
                return CaptureLoopExit::Error(AudioErrorCode::EndpointLost);
            };
            let Ok(mix_ptr) = client.GetMixFormat() else {
                return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
            };
            let _mix_guard = CoTaskMemGuard(mix_ptr);
            let Ok((sr, ch, enc)) = classify_mix_format(mix_ptr) else {
                return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
            };

            // Request the minimum shared-mode WASAPI engine buffer (`0` => native 10 ms period)
            // for lowest end-to-end audio latency. Per MSDN `IAudioClient::Initialize`, if the
            // first attempt fails we MUST release and re-activate a fresh `IAudioClient` instance
            // before retrying with the 20 ms fallback buffer.
            let init_flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            let client = if client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, init_flags, 0, 0, mix_ptr, None)
                .is_ok()
            {
                client
            } else {
                drop(client);
                let Ok(retry_client): WinResult<IAudioClient> =
                    device.Activate(CLSCTX_ALL, None)
                else {
                    return CaptureLoopExit::Error(AudioErrorCode::EndpointLost);
                };
                if retry_client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        init_flags,
                        200_000,
                        0,
                        mix_ptr,
                        None,
                    )
                    .is_err()
                {
                    return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
                }
                retry_client
            };
            (client, sr, ch, enc)
        };

        let Ok(event_raw) = CreateEventW(None, false, false, None) else {
            return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
        };
        let event = OwnedEvent(event_raw);
        if audio_client.SetEventHandle(event.0).is_err() {
            return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
        }
        let Ok(capture): WinResult<IAudioCaptureClient> = audio_client.GetService() else {
            return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
        };
        if audio_client.Start().is_err() {
            return CaptureLoopExit::Error(AudioErrorCode::InitFailed);
        }

        error_code.store(AudioErrorCode::Ok as u8, Ordering::Relaxed);

        let mut float_scratch: Vec<f32> = Vec::with_capacity(2048);
        let mut stereo_scratch: Vec<f32> = Vec::with_capacity(2048);
        let mut resampled_48k: Vec<f32> = Vec::with_capacity(2048);
        let mut resampler = StereoCubicResampler::new();
        let silence_48k = [0.0f32; 960 * 2]; // up to 20 ms @ 48 kHz
        let mut last_health_check = Instant::now();
        let mut last_push_at = Instant::now();
        let mut exit_reason = CaptureLoopExit::Stopped;

        while running.load(Ordering::Relaxed) {
            if last_health_check.elapsed() >= Duration::from_secs(1) {
                last_health_check = Instant::now();
                if use_process_loopback {
                    if self_pid_feedback_blocked(
                        true,
                        target_pid,
                        blocked_render_id,
                        global_active_mirrors,
                    ) {
                        exit_reason = CaptureLoopExit::Error(AudioErrorCode::FeedbackLoopBlocked);
                        break;
                    }
                    if !is_target_pid_alive(target_pid) {
                        exit_reason = CaptureLoopExit::Error(AudioErrorCode::TargetPidExited);
                        break;
                    }
                } else {
                    if endpoint_matches_blocked(
                        &bound_endpoint_id,
                        blocked_render_id,
                        global_active_mirrors,
                    ) {
                        exit_reason = CaptureLoopExit::Error(AudioErrorCode::FeedbackLoopBlocked);
                        break;
                    }
                    if following_default
                        && let Some(enumerator) = cached_enumerator.as_ref()
                        && let Ok(cur_dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
                        && let Ok(cur_pw) = cur_dev.GetId()
                    {
                        let cur_id = pwstr_to_string_and_free(cur_pw);
                        if !cur_id.eq_ignore_ascii_case(&bound_endpoint_id) {
                            exit_reason = CaptureLoopExit::RebindNow;
                            break;
                        }
                    }
                }
            }

            // Use a 40 ms event wait (instead of 12 ms) so normal 10-25 ms Windows audio engine
            // jitter under heavy DX12 gameplay NEVER injects false silence packets mid-audio!
            let wait = WaitForSingleObject(event.0, 40);
            if wait == WAIT_TIMEOUT {
                // Always check whether a real WASAPI packet arrived OR the endpoint was invalidated
                // (e.g. `AUDCLNT_E_DEVICE_INVALIDATED`) before declaring the stream silent/idle.
                match capture.GetNextPacketSize() {
                    Ok(0) => {
                        let elapsed_frames = ((last_push_at.elapsed().as_secs_f64()
                            * (CANONICAL_AUDIO_SR as f64))
                            .round() as usize)
                            .clamp(48, 960);
                        last_push_at = Instant::now();
                        is_silent.store(true, Ordering::Relaxed);
                        // Cap synthetic silence fill at 960 frames (20 ms) so resuming playback has zero lag!
                        fanout_push_silence_bounded(
                            subscribers,
                            &silence_48k[..elapsed_frames * 2],
                            960,
                        );
                        continue;
                    }
                    Ok(_) => {}
                    Err(_) => {
                        exit_reason = CaptureLoopExit::Error(AudioErrorCode::EndpointLost);
                        break;
                    }
                }
            }
            let mut inner_err = false;
            while running.load(Ordering::Relaxed) {
                let pkt_frames = match capture.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(_) => {
                        inner_err = true;
                        break;
                    }
                };
                if pkt_frames == 0 {
                    break;
                }
                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                if capture
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    inner_err = true;
                    break;
                }

                let frames = num_frames as usize;
                let total_samples = frames * channels;
                float_scratch.clear();
                let pkt_silent = (flags & 0x02) != 0 || data_ptr.is_null();
                if pkt_silent {
                    float_scratch.resize(total_samples, 0.0);
                } else {
                    decode_wasapi_samples(data_ptr, total_samples, encoding, &mut float_scratch);
                }
                let _ = capture.ReleaseBuffer(num_frames);
                is_silent.store(pkt_silent, Ordering::Relaxed);
                last_push_at = Instant::now();

                downmix_to_stereo_f32(&float_scratch, channels, false, &mut stereo_scratch);
                if sample_rate == CANONICAL_AUDIO_SR {
                    fanout_push_interleaved(subscribers, &stereo_scratch);
                } else {
                    let step = (sample_rate as f64) / (CANONICAL_AUDIO_SR as f64);
                    let est_out = ((stereo_scratch.len() / 2) as f64 / step).ceil() as usize + 16;
                    resampled_48k.resize(est_out * 2, 0.0);
                    let (_c, w) = resampler.process(&stereo_scratch, step, &mut resampled_48k);
                    if w > 0 {
                        fanout_push_interleaved(subscribers, &resampled_48k[..w * 2]);
                    }
                }
            }
            if inner_err {
                exit_reason = CaptureLoopExit::Error(AudioErrorCode::EndpointLost);
                break;
            }
        }

        float_scratch.zeroize();
        stereo_scratch.zeroize();
        resampled_48k.zeroize();
        let _ = audio_client.Stop();
        exit_reason
    }
}

/// Alignment-safe WASAPI sample decoder (uses byte slices / `read_unaligned`, zero alignment UB).
unsafe fn decode_wasapi_samples(
    data_ptr: *const u8,
    total_samples: usize,
    encoding: SampleEncoding,
    out: &mut Vec<f32>,
) {
    out.reserve(total_samples);
    match encoding {
        SampleEncoding::Float32 => {
            let bytes = unsafe { std::slice::from_raw_parts(data_ptr, total_samples * 4) };
            for chunk in bytes.as_chunks::<4>().0 {
                out.push(f32::from_le_bytes(*chunk));
            }
        }
        SampleEncoding::Pcm16 => {
            let bytes = unsafe { std::slice::from_raw_parts(data_ptr, total_samples * 2) };
            for chunk in bytes.as_chunks::<2>().0 {
                out.push(i16::from_le_bytes(*chunk) as f32 / 32768.0);
            }
        }
        SampleEncoding::Pcm24Packed => {
            let bytes = unsafe { std::slice::from_raw_parts(data_ptr, total_samples * 3) };
            for chunk in bytes.as_chunks::<3>().0 {
                let raw = ((chunk[0] as i32) << 8)
                    | ((chunk[1] as i32) << 16)
                    | ((chunk[2] as i32) << 24);
                out.push((raw >> 8) as f32 / 8_388_608.0);
            }
        }
        SampleEncoding::Pcm32 => {
            let bytes = unsafe { std::slice::from_raw_parts(data_ptr, total_samples * 4) };
            for chunk in bytes.as_chunks::<4>().0 {
                out.push(i32::from_le_bytes(*chunk) as f32 / 2_147_483_648.0);
            }
        }
    }
}

/// Optional opt-in WASAPI USB controller audio mirror (`IAudioRenderClient`, `ContainerId`-matched,
/// 4-ch DualSense aware: `[audio_l, audio_r, haptics_l, haptics_r]`).
pub struct WasapiRenderHandle {
    running: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    haptics_cfg: Arc<Mutex<HapticsDspConfig>>,
    thread: Option<JoinHandle<()>>,
}

struct AliveResetGuard(Arc<AtomicBool>);
impl Drop for AliveResetGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl WasapiRenderHandle {
    pub fn start(
        endpoint_id: String,
        ring: Arc<Mutex<PcmRing>>,
        is_silent: Arc<AtomicBool>,
        haptics_cfg: HapticsDspConfig,
        emergency_stop: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let running = Arc::new(AtomicBool::new(true));
        let alive = Arc::new(AtomicBool::new(true));
        let cfg_arc = Arc::new(Mutex::new(haptics_cfg));
        let run_c = Arc::clone(&running);
        let alive_c = Arc::clone(&alive);
        let cfg_c = Arc::clone(&cfg_arc);

        let handle = thread::Builder::new()
            .name("pulsepad-usb-mirror".into())
            .spawn(move || {
                let _alive_guard = AliveResetGuard(alive_c);
                let _mmcss = crate::MmcssGuard::enter_pro_audio();
                let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let need_uninit = hr.is_ok();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_usb_render_loop(
                        &endpoint_id,
                        &ring,
                        &is_silent,
                        &cfg_c,
                        &run_c,
                        &emergency_stop,
                    );
                }));
                if need_uninit {
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|e| format!("USB mirror thread spawn failed: {e}"))?;

        Ok(Self {
            running,
            alive,
            haptics_cfg: cfg_arc,
            thread: Some(handle),
        })
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn update_haptics_config(&self, cfg: HapticsDspConfig) {
        *self.haptics_cfg.lock() = cfg;
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for WasapiRenderHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_usb_render_loop(
    endpoint_id: &str,
    ring: &Mutex<PcmRing>,
    is_silent: &AtomicBool,
    haptics_cfg: &Mutex<HapticsDspConfig>,
    running: &AtomicBool,
    emergency_stop: &AtomicBool,
) {
    unsafe {
        let Ok(enumerator): WinResult<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let wide: Vec<u16> = endpoint_id
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let Ok(device) = enumerator.GetDevice(PCWSTR(wide.as_ptr())) else {
            return;
        };
        let Ok(client): WinResult<IAudioClient> = device.Activate(CLSCTX_ALL, None) else {
            return;
        };
        let Ok(mix_ptr) = client.GetMixFormat() else {
            return;
        };
        let _mix_guard = CoTaskMemGuard(mix_ptr);
        let Ok((render_sr, render_ch, encoding)) = classify_mix_format(mix_ptr) else {
            return;
        };
        if encoding != SampleEncoding::Float32 || (render_ch != 2 && render_ch != 4) {
            return;
        }
        // Request minimum shared-mode render period (`0` => ~10 ms). Per MSDN, release and
        // re-activate a fresh `IAudioClient` instance before retrying the 20 ms fallback.
        let client = if client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                0,
                0,
                mix_ptr,
                None,
            )
            .is_ok()
        {
            client
        } else {
            drop(client);
            let Ok(retry_client): WinResult<IAudioClient> = device.Activate(CLSCTX_ALL, None)
            else {
                return;
            };
            if retry_client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    200_000,
                    0,
                    mix_ptr,
                    None,
                )
                .is_err()
            {
                return;
            }
            retry_client
        };
        let Ok(buf_frames) = client.GetBufferSize() else {
            return;
        };
        let Ok(ev_raw) = CreateEventW(None, false, false, None) else {
            return;
        };
        let event = OwnedEvent(ev_raw);
        if client.SetEventHandle(event.0).is_err() {
            return;
        }
        let Ok(render): WinResult<IAudioRenderClient> = client.GetService() else {
            return;
        };
        if client.Start().is_err() {
            return;
        }

        let mut dsp = BassHapticsDsp::new(render_sr as f32);
        let mut resampler = StereoCubicResampler::new();
        let mut asrc = MicroAsrcController::new(720.0, 250.0);
        let mut pcm_48k = vec![0.0f32; 2048 * 2];
        let mut hap_out = vec![0.0f32; 2048 * 2];
        let mut out_stereo = vec![0.0f32; 2048 * 2];

        while running.load(Ordering::Relaxed) {
            let _ = WaitForSingleObject(event.0, 20);
            if !running.load(Ordering::Relaxed) {
                break;
            }
            let Ok(padding) = client.GetCurrentPadding() else {
                break;
            };
            let avail = buf_frames.saturating_sub(padding) as usize;
            if avail == 0 {
                continue;
            }
            let Ok(dst_ptr) = render.GetBuffer(avail as u32) else {
                break;
            };

            let estop = emergency_stop.load(Ordering::Relaxed);
            if estop {
                std::ptr::write_bytes(dst_ptr, 0, avail * render_ch * 4);
                let _ = render.ReleaseBuffer(avail as u32, 0);
                continue;
            }

            // Closed-loop Micro-ASRC prevents long-horizon clock drift between PC audio & USB controller DAC!
            let base_step = (CANONICAL_AUDIO_SR as f64) / (render_sr as f64);
            let want_48k = ((((avail as f64) * base_step).ceil() as usize) + 12).min(2048);
            let (fill, peeked, sgen, head) = {
                let mut g = ring.lock();
                if g.len_frames() > 1680 {
                    g.trim_oldest_to(720);
                }
                let fill = g.len_frames();
                let (p, s, h) = g.peek_with_cursor(&mut pcm_48k[..want_48k * 2]);
                (fill, p, s, h)
            };
            if !is_silent.load(Ordering::Relaxed) {
                asrc.update(fill);
            }
            let step = base_step * asrc.ratio_multiplier();
            out_stereo.resize(avail * 2, 0.0);
            let (consumed, w) =
                resampler.process(&pcm_48k[..peeked * 2], step, &mut out_stereo[..avail * 2]);
            ring.lock().consume_with_cursor(sgen, head, consumed);
            if w < avail {
                out_stereo[w * 2..avail * 2].fill(0.0);
            }
            let audio_slice = &out_stereo[..avail * 2];

            let frames_written = audio_slice.len() / 2;
            let cfg = *haptics_cfg.lock();
            let write_haptics = render_ch == 4 && cfg.mix_policy != HapticsMixPolicy::Off;
            if write_haptics {
                hap_out.resize(frames_written * 2, 0.0);
                dsp.process_stereo_48k_f32(audio_slice, &cfg, &mut hap_out[..frames_written * 2]);
            }

            let dst_bytes = std::slice::from_raw_parts_mut(dst_ptr, avail * render_ch * 4);
            dst_bytes.fill(0);
            for f in 0..frames_written {
                let base = f * render_ch * 4;
                dst_bytes[base..base + 4].copy_from_slice(&audio_slice[f * 2].to_le_bytes());
                dst_bytes[base + 4..base + 8]
                    .copy_from_slice(&audio_slice[f * 2 + 1].to_le_bytes());
                if render_ch == 4 {
                    let (hl, hr) = if write_haptics {
                        (hap_out[f * 2], hap_out[f * 2 + 1])
                    } else {
                        (0.0, 0.0)
                    };
                    dst_bytes[base + 8..base + 12].copy_from_slice(&hl.to_le_bytes());
                    dst_bytes[base + 12..base + 16].copy_from_slice(&hr.to_le_bytes());
                }
            }
            let _ = render.ReleaseBuffer(avail as u32, 0);
        }

        pcm_48k.zeroize();
        hap_out.zeroize();
        out_stereo.zeroize();
        let _ = client.Stop();
    }
}

/// Play a one-shot 480 ms 440 Hz stereo test chirp directly onto a USB controller's WASAPI UAC render endpoint.
/// Halts immediately if `cancel` or `emergency_stop` becomes `true`.
pub fn spawn_usb_test_chirp(
    endpoint_id: String,
    haptics_also: bool,
    cancel: Arc<AtomicBool>,
    emergency_stop: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("pulsepad-usb-chirp".into())
        .spawn(move || {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let need_uninit = hr.is_ok();
            play_usb_chirp_blocking(&endpoint_id, haptics_also, &cancel, &emergency_stop);
            if need_uninit {
                unsafe { CoUninitialize() };
            }
        })
        .ok()
}

fn play_usb_chirp_blocking(
    endpoint_id: &str,
    haptics_also: bool,
    cancel: &AtomicBool,
    emergency_stop: &AtomicBool,
) {
    unsafe {
        let Ok(enumerator): WinResult<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let wide: Vec<u16> = endpoint_id
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let Ok(device) = enumerator.GetDevice(PCWSTR(wide.as_ptr())) else {
            return;
        };
        let Ok(client): WinResult<IAudioClient> = device.Activate(CLSCTX_ALL, None) else {
            return;
        };
        let Ok(mix_ptr) = client.GetMixFormat() else {
            return;
        };
        let _mix_guard = CoTaskMemGuard(mix_ptr);
        let Ok((sr, ch, encoding)) = classify_mix_format(mix_ptr) else {
            return;
        };
        if encoding != SampleEncoding::Float32 || (ch != 2 && ch != 4) {
            return;
        }
        if client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 500_000, 0, mix_ptr, None)
            .is_err()
        {
            return;
        }
        let Ok(buf_frames) = client.GetBufferSize() else {
            return;
        };
        let Ok(render): WinResult<IAudioRenderClient> = client.GetService() else {
            return;
        };
        if client.Start().is_err() {
            return;
        }

        let total_frames = ((sr as u64) * 480 / 1000) as usize;
        let mut cursor = 0usize;
        let start = Instant::now();
        while cursor < total_frames
            && start.elapsed() < Duration::from_millis(650)
            && !cancel.load(Ordering::Relaxed)
            && !emergency_stop.load(Ordering::Relaxed)
        {
            let Ok(padding) = client.GetCurrentPadding() else {
                break;
            };
            let free = buf_frames.saturating_sub(padding) as usize;
            let n = free.min(total_frames - cursor);
            if n == 0 {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            let Ok(ptr) = render.GetBuffer(n as u32) else {
                break;
            };
            let dst = std::slice::from_raw_parts_mut(ptr, n * ch * 4);
            for i in 0..n {
                let t = (cursor + i) as f32 / (sr as f32);
                let env = if cursor + i < 400 {
                    (cursor + i) as f32 / 400.0
                } else if cursor + i + 400 > total_frames {
                    (total_frames - (cursor + i)) as f32 / 400.0
                } else {
                    1.0
                };
                let tone = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.35 * env;
                let hap = if haptics_also {
                    (2.0 * std::f32::consts::PI * 75.0 * t).sin() * 0.45 * env
                } else {
                    0.0
                };
                let base = i * ch * 4;
                dst[base..base + 4].copy_from_slice(&tone.to_le_bytes());
                dst[base + 4..base + 8].copy_from_slice(&tone.to_le_bytes());
                if ch == 4 {
                    dst[base + 8..base + 12].copy_from_slice(&hap.to_le_bytes());
                    dst[base + 12..base + 16].copy_from_slice(&hap.to_le_bytes());
                }
            }
            let _ = render.ReleaseBuffer(n as u32, 0);
            cursor += n;
        }
        // Let hardware drain cleanly unless cancelled/E-STOP
        let drain_end = Instant::now() + Duration::from_millis(60);
        while Instant::now() < drain_end
            && !cancel.load(Ordering::Relaxed)
            && !emergency_stop.load(Ordering::Relaxed)
        {
            thread::sleep(Duration::from_millis(5));
        }
        let _ = client.Stop();
    }
}

fn snapshot_process_names() -> Vec<(u32, String)> {
    let mut list = Vec::new();
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return list;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            list.push((entry.th32ProcessID, name));
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    let _ = unsafe { CloseHandle(snap) };
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_ring_overwrites_oldest_and_pops_in_order() {
        let mut ring = PcmRing::new();
        let block: Vec<f32> = (0..1000).flat_map(|i| [i as f32, -(i as f32)]).collect();
        ring.push_interleaved(&block);
        assert_eq!(ring.len_frames(), 1000);
        let mut out = [0.0f32; 200];
        assert_eq!(ring.pop_interleaved(&mut out), 100);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[1], 0.0);
        assert_eq!(out[2], 1.0);
        assert_eq!(out[3], -1.0);
        assert_eq!(ring.len_frames(), 900);

        // Overflow ring cleanly (keep latest 4096 frames)
        let huge: Vec<f32> = (0..5000).flat_map(|i| [i as f32, 0.0]).collect();
        ring.push_interleaved(&huge);
        assert_eq!(ring.len_frames(), PCM_RING_CAPACITY_FRAMES);
        let mut head = [0.0f32; 2];
        ring.pop_interleaved(&mut head);
        assert_eq!(head[0], (5000 - PCM_RING_CAPACITY_FRAMES) as f32);
    }

    #[test]
    fn feedback_loop_detector_matches_case_insensitively() {
        let blk = Mutex::new(Some("{0.0.0.00000000}.{abc-123}".to_string()));
        assert!(endpoint_matches_blocked("{0.0.0.00000000}.{ABC-123}", &blk, None));
        assert!(!endpoint_matches_blocked("{0.0.0.00000000}.{DEF-456}", &blk, None));

        // Global mirror registry blocks cross-slot feedback loops across all slots
        let empty_local = Mutex::new(None);
        let hub = SharedAudioCaptureHub::new();
        let guard = hub.register_active_mirror("{0.0.0.00000000}.{USB-PAD}");
        assert!(endpoint_matches_blocked(
            "{0.0.0.00000000}.{usb-pad}",
            &empty_local,
            Some(&hub.active_mirrors)
        ));
        drop(guard);
        assert!(!endpoint_matches_blocked(
            "{0.0.0.00000000}.{usb-pad}",
            &empty_local,
            Some(&hub.active_mirrors)
        ));
    }

    #[test]
    fn pcm_ring_peek_and_consume_with_cursor_is_exact_under_overflow_and_clear() {
        let mut ring = PcmRing::new();
        let block: Vec<f32> = (0..100).flat_map(|i| [i as f32, -(i as f32)]).collect();
        ring.push_interleaved(&block);

        let mut peek = [0.0f32; 40];
        let (n, sgen, head) = ring.peek_with_cursor(&mut peek);
        assert_eq!(n, 20);
        assert_eq!(peek[0], 0.0);
        assert_eq!(ring.len_frames(), 100); // peek does not consume

        ring.consume_with_cursor(sgen, head, 13);
        assert_eq!(ring.len_frames(), 87);
        let mut next = [0.0f32; 2];
        ring.peek_interleaved(&mut next);
        assert_eq!(next[0], 13.0);

        // Stale consume after clear() must NOT consume newly pushed frames
        let (_, gen2, head2) = ring.peek_with_cursor(&mut peek);
        ring.clear();
        let fresh: Vec<f32> = (0..10).flat_map(|i| [1000.0 + i as f32, 0.0]).collect();
        ring.push_interleaved(&fresh);
        ring.consume_with_cursor(gen2, head2, 10);
        assert_eq!(ring.len_frames(), 10);
    }

    #[test]
    fn self_pid_feedback_block_engages_only_when_mirror_active() {
        let empty = Mutex::new(None);
        assert!(!self_pid_feedback_blocked(true, std::process::id(), &empty, None));
        let active = Mutex::new(Some("{0.0.0.00000000}.{usb-mirror}".to_string()));
        assert!(self_pid_feedback_blocked(true, std::process::id(), &active, None));
        assert!(!self_pid_feedback_blocked(
            true,
            std::process::id().wrapping_add(1),
            &active,
            None
        ));
        assert!(!self_pid_feedback_blocked(false, std::process::id(), &active, None));
    }

    #[test]
    fn target_pid_liveness_handles_current_and_bogus_pid() {
        assert!(is_target_pid_alive(std::process::id()));
        assert!(!is_target_pid_alive(0));
        assert!(!is_target_pid_alive(u32::MAX - 3));
    }

    #[test]
    fn pcm_ring_trim_oldest_to_preserves_freshest_audio_without_wipe() {
        let mut ring = PcmRing::new();
        let block: Vec<f32> = (0..1800).flat_map(|i| [i as f32, -(i as f32)]).collect();
        ring.push_interleaved(&block);
        let gen_before = ring.stream_gen;

        // Trimming 1800 -> 720 drops oldest 1080 frames and retains freshest 720 continuous frames!
        assert_eq!(ring.trim_oldest_to(720), 1080);
        assert_eq!(ring.len_frames(), 720);
        assert_eq!(ring.stream_gen, gen_before);
        let mut head = [0.0f32; 4];
        assert_eq!(ring.peek_interleaved(&mut head), 2);
        assert_eq!(head[0], 1080.0);
        assert_eq!(head[1], -1080.0);
        assert_eq!(head[2], 1081.0);
        assert_eq!(head[3], -1081.0);

        // Trimming when already <= target is a no-op
        assert_eq!(ring.trim_oldest_to(720), 0);
        assert_eq!(ring.len_frames(), 720);
    }
}
