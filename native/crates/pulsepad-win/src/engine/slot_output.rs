//! Per-slot Output, Audio, Haptics & Dynamic Power Governor Worker (`engine/slot_output.rs`).
//!
//! Architecture highlights:
//! - Exports `HighResPacer` (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` + scoped RAII `TimePeriodGuard`
//!   fallback + `<= 150 µs` tail spin + post-stall `deadline = now` reset so stale PCM is discarded
//!   with zero 4-packet catchup bursts).
//! - Dynamic Power Governor: `ActiveInput` sleeps cleanly on `WaitForSingleObject(output_wake, 250 ms)`
//!   with `0` `timeBeginPeriod(1)`, `0` MMCSS, `0%` busy-spin; elevates to `ActiveAudioRt` with scoped
//!   RAII `MmcssGuard("Pro Audio")` ONLY while wireless BT audio/haptics is actively streaming.
//! - Lazy `Option<BtCodec>` + lazy `Option<AudioDspCapture>` (enabling Xbox ERM bass rumble while
//!   never allocating dual Opus+SBC codecs on one slot).
//! - Full DualSense BT `0x36` (`512->480` Opus + DC-blocked `0x92` haptics + ViGEm 60/150 Hz synth
//!   even when `mix_policy == Off` + `AutoFollowJack` hardware `AudioControl` dirty-tracking +
//!   `NativeOnly` USB disarm protection) and DualShock 4 BT `0x17` (`16 ms`, `target_fill = 1536`,
//!   4th-order AA `48->32 kHz`, EWMA ASRC, rate-limited non-zero ERM `0x11`, clean `auto_disarm`).
//! - Optional `usb_wasapi_mirror` (`WasapiRenderHandle`) + cancelable one-shot 480 ms USB test chirps.
//! - `E-STOP` immediately zeroes chirps, stops WASAPI/mirror, and disarms DS5, DS4, and Xbox.

use crate::cuebus::CueBusReader;
use crate::engine::{MAX_CONCURRENT_BT_AUDIO_STREAMS, PulsePadEngineCore};
use crate::hid::OverlappedHidHandle;
use crate::wasapi::{
    ActiveMirrorEndpointGuard, AudioCaptureSubscription, PcmRing, SharedAudioCaptureHub,
    WasapiRenderHandle, spawn_usb_test_chirp, supports_process_loopback,
};
use crate::xbox::set_xinput_rumble;
use parking_lot::Mutex;
use pulsepad_codecs::{
    DS4_SBC_FRAME_BYTES, DS4_SBC_FRAME_SAMPLES, DS5_OPUS_FRAME_BYTES, DS5_OPUS_FRAME_SAMPLES,
    DualSenseOpusEncoder, DualShock4SbcEncoder, StereoCubicResampler, mix_mono_inplace,
};
use pulsepad_core::{
    AudioErrorCode, AudioRouteTarget, BluetoothAudioDestination, ControllerGeneration,
    ControllerModel, ControllerTransport, DualSenseCadenceMode, HapticsMixPolicy, LedConfig,
    MuteLedMode, TriggerEffectConfig, VirtualControllerMode, effective_virtual_mode,
};
use pulsepad_dsp::{
    BassHapticsDsp, CadencePacketKind, ErmHapticsEngine, ErmMotorProfile, HAPTICS_FRAME_BYTES,
    HAPTICS_FRAME_STEREO_SAMPLES, HAPTICS_SAMPLE_RATE_HZ, MicroAsrcController, Spectrum16,
};
use pulsepad_protocol::ds4::{
    DS4_BT_AUDIO_4FRAME_LEN, DS4_BT_AUDIO_CONTROL_LEN, DS4_USB_OUTPUT_LEN, Ds4AudioOverlay,
    Ds4DirtyFlags, build_ds4_bt_control_report_dirty, build_ds4_bt_sbc_report,
    build_ds4_usb_output_dirty,
};
use pulsepad_protocol::dualsense::{
    DS5_BT_COMBINED_LEN, DS5_BT_OUTPUT_STATE_LEN, DS5_BT_PRIME_LEN, DS5_BT_SPEAKER_LEN,
    DS5_EDGE_USB_OUTPUT_LEN, DS5_SET_STATE_LEN, DualSenseDirtyFlags, DualSenseOutputParams,
    build_dualsense_bt_audio_report, build_dualsense_bt_combined_report,
    build_dualsense_bt_prime_report, build_dualsense_bt_state_report, build_dualsense_set_state,
    build_dualsense_usb_output_slice, resolve_ds5_bt_destination,
};
use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS, WaitForMultipleObjects, WaitForSingleObject,
};
use crate::MmcssGuard;

/// Scoped RAII `timeBeginPeriod(ms)` guard (used ONLY as fallback if high-res waitable timer fails).
struct TimePeriodGuard(u32);

impl TimePeriodGuard {
    fn acquire(period_ms: u32) -> Self {
        unsafe {
            let _ = timeBeginPeriod(period_ms);
        }
        Self(period_ms)
    }
}

impl Drop for TimePeriodGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = timeEndPeriod(self.0);
        }
    }
}

/// Decide whether a DualSense Bluetooth audio tick must emit `0x36` (Combined state + haptics + Opus)
/// vs. `0x35` (Audio-only Opus).
///
/// Key invariants:
/// - Always emits `0x36` when haptics DSP produced a `Combined0x36` frame.
/// - Always emits `0x36` when any `dirty` state flag (LEDs, player dots, triggers, audio route,
///   volume, mute LED) is pending AND haptics is disabled (`mix_policy == Off` / `ceiling == 0`),
///   in `Cadence10667Us`/`Lockstep3200Hz`, or during `estop` — so user lighting/volume/trigger edits
///   are NEVER dropped while streaming BT audio!
/// - Defers non-E-STOP `dirty` by strictly 1 tick (`10 ms`) ONLY on Bresenham `15:16` tick `16/16`
///   when active haptics is running, preserving exact `3000.000 Hz` haptic cadence.
pub(crate) fn should_send_ds5_combined(
    kind: CadencePacketKind,
    dirty_any: bool,
    estop: bool,
    mix_policy: HapticsMixPolicy,
    intensity_ceiling: f32,
    cadence: DualSenseCadenceMode,
) -> bool {
    if kind == CadencePacketKind::Combined0x36 {
        return true;
    }
    if !dirty_any {
        return false;
    }
    let haptics_disabled =
        estop || mix_policy == HapticsMixPolicy::Off || intensity_ceiling <= 0.001;
    let defer_for_bresenham_skip = !haptics_disabled
        && cadence == DualSenseCadenceMode::Bresenham15Of16
        && kind == CadencePacketKind::AudioOnly0x35;
    !defer_for_bresenham_skip
}

/// Self-tuning low-latency ring-buffer target (`min_frames..=max_frames`):
/// starts at the tightest safe latency floor (`15 ms` DS5 / `22.7 ms` DS4), steps upward by
/// `+2 ms` (`+96` frames) only if `>= 2` genuine mid-stream underrun bursts happen within 5 s
/// (confirmed by resuming non-silent audio, so track pauses/stops never falsely ratchet latency),
/// and gently relaxes back toward `min_frames` after 30 s of clean streaming.
struct AdaptiveJitterTarget {
    min_frames: f64,
    max_frames: f64,
    step_frames: f64,
    current_frames: f64,
    underrun_count: u32,
    pending_underrun_burst: bool,
    underrun_window_start: Option<Instant>,
    last_underrun_at: Option<Instant>,
    last_relax_at: Option<Instant>,
}

impl AdaptiveJitterTarget {
    fn new(min_frames: f64, max_frames: f64, step_frames: f64) -> Self {
        Self {
            min_frames,
            max_frames: max_frames.max(min_frames),
            step_frames: step_frames.max(16.0),
            current_frames: min_frames,
            underrun_count: 0,
            pending_underrun_burst: false,
            underrun_window_start: None,
            last_underrun_at: None,
            last_relax_at: None,
        }
    }

    fn reset(&mut self) {
        self.current_frames = self.min_frames;
        self.underrun_count = 0;
        self.pending_underrun_burst = false;
        self.underrun_window_start = None;
        self.last_underrun_at = None;
        self.last_relax_at = None;
    }

    fn target(&self) -> f64 {
        self.current_frames
    }

    fn target_usize(&self) -> usize {
        self.current_frames.round().max(16.0) as usize
    }

    /// Record one output tick. Only commits a tentative underrun burst when live non-silent
    /// audio resumes; if the stream transitions to `is_silent`, the burst is discarded as a pause.
    fn record_tick(&mut self, is_underrun: bool, is_silent: bool, now: Instant) {
        if is_silent {
            self.pending_underrun_burst = false;
            return;
        }
        if is_underrun {
            self.pending_underrun_burst = true;
            return;
        }
        if self.pending_underrun_burst {
            self.pending_underrun_burst = false;
            self.on_underrun(now);
        } else {
            self.on_clean_tick(now);
        }
    }

    fn on_underrun(&mut self, now: Instant) {
        self.last_underrun_at = Some(now);
        self.last_relax_at = None;
        match self.underrun_window_start {
            Some(start) if now.duration_since(start) <= Duration::from_secs(5) => {
                self.underrun_count = self.underrun_count.saturating_add(1);
            }
            _ => {
                self.underrun_window_start = Some(now);
                self.underrun_count = 1;
            }
        }
        if self.underrun_count >= 2 {
            self.current_frames = (self.current_frames + self.step_frames).min(self.max_frames);
            self.underrun_count = 0;
            self.underrun_window_start = Some(now);
        }
    }

    fn on_clean_tick(&mut self, now: Instant) {
        if self.current_frames <= self.min_frames {
            return;
        }
        let quiet_since = self.last_underrun_at.or(self.last_relax_at);
        if let Some(since) = quiet_since
            && now.duration_since(since) >= Duration::from_secs(30)
            && self
                .last_relax_at
                .is_none_or(|r| now.duration_since(r) >= Duration::from_secs(30))
        {
            self.current_frames = (self.current_frames - self.step_frames).max(self.min_frames);
            self.last_relax_at = Some(now);
        }
    }
}

/// Apply a 32-frame (`0.67 ms` @ 48 kHz) click-free micro-fade-out at genuine underrun edges
/// and a 32-frame linear micro-fade-in on the first full frame after an underrun.
fn apply_underrun_fade(
    pcm_interleaved: &mut [f32],
    written_frames: usize,
    total_frames: usize,
    prev_underrun: &mut bool,
) {
    const FADE_FRAMES: usize = 32;
    let clamped_w = written_frames.min(total_frames);
    if clamped_w < total_frames {
        let fade_len = clamped_w.min(FADE_FRAMES);
        if fade_len > 0 {
            let start = clamped_w - fade_len;
            for i in 0..fade_len {
                let gain = 1.0 - ((i + 1) as f32 / fade_len as f32);
                let idx = (start + i) * 2;
                pcm_interleaved[idx] *= gain;
                pcm_interleaved[idx + 1] *= gain;
            }
        }
        pcm_interleaved[clamped_w * 2..total_frames * 2].fill(0.0);
        *prev_underrun = true;
    } else if *prev_underrun {
        let fade_len = total_frames.min(FADE_FRAMES);
        for i in 0..fade_len {
            let gain = (i + 1) as f32 / fade_len as f32;
            let idx = i * 2;
            pcm_interleaved[idx] *= gain;
            pcm_interleaved[idx + 1] *= gain;
        }
        *prev_underrun = false;
    }
}

/// High-resolution monotonic deadline pacer with post-stall reset (no 4-packet catchup bursts!).
pub struct HighResPacer {
    timer: HANDLE,
    _fallback_period: Option<TimePeriodGuard>,
    interval: Duration,
    deadline: Instant,
    tail_spin_us: u64,
}

impl HighResPacer {
    pub fn new(interval: Duration) -> Self {
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .ok()
        };
        let (timer_h, fallback_period) = match timer {
            Some(h) if !h.is_invalid() => (h, None),
            _ => {
                // Fallback to standard waitable timer + scoped 1 ms timer resolution
                let std_t = unsafe {
                    CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0)
                        .unwrap_or(HANDLE::default())
                };
                (std_t, Some(TimePeriodGuard::acquire(1)))
            }
        };
        let now = Instant::now();
        Self {
            timer: timer_h,
            _fallback_period: fallback_period,
            interval,
            deadline: now + interval,
            tail_spin_us: 150,
        }
    }

    pub fn set_interval(&mut self, interval: Duration) {
        if self.interval != interval {
            self.interval = interval;
            self.deadline = Instant::now() + interval;
        }
    }

    pub fn reset_from_now(&mut self) {
        self.deadline = Instant::now() + self.interval;
    }

    /// Sleep until the next absolute monotonic deadline (used by `pulsepad-hil.exe`).
    /// Returns `true` if a stall (`> 2 * interval` overdue) occurred and deadline was reset cleanly.
    pub fn wait_next(&mut self) -> bool {
        self.wait_next_or_wake(None)
    }

    /// Sleep until next deadline OR immediate wake via `wake_event`.
    /// Returns `true` if a stall occurred (caller should discard stale PCM instead of burst-catching up!).
    pub fn wait_next_or_wake(&mut self, wake_event: Option<HANDLE>) -> bool {
        let now = Instant::now();
        if now >= self.deadline {
            let overdue = now.duration_since(self.deadline);
            let stalled = overdue > self.interval.saturating_mul(2);
            if stalled {
                self.deadline = now + self.interval;
            } else {
                self.deadline += self.interval;
            }
            return stalled;
        }

        let rem = self.deadline.saturating_duration_since(now);
        let spin_budget = Duration::from_micros(self.tail_spin_us);
        if rem > spin_budget && !self.timer.is_invalid() && !self.timer.0.is_null() {
            let sleep_dur = rem - spin_budget;
            let due_100ns = -((sleep_dur.as_nanos() / 100) as i64).max(1);
            unsafe {
                let _ = SetWaitableTimer(self.timer, &due_100ns, 0, None, None, false);
                if let Some(wake) = wake_event
                    && !wake.is_invalid()
                    && !wake.0.is_null()
                {
                    let handles = [self.timer, wake];
                    let wait = WaitForMultipleObjects(&handles, false, 100);
                    if wait.0 == WAIT_OBJECT_0.0 + 1 {
                        // Woken early by E-STOP / control event!
                        self.deadline = Instant::now() + self.interval;
                        return false;
                    }
                } else {
                    let _ = WaitForSingleObject(self.timer, 100);
                }
            }
        }

        // Sub-150 µs bounded tail spin for crisp Bluetooth packet timing
        while Instant::now() < self.deadline {
            std::hint::spin_loop();
        }
        self.deadline += self.interval;
        false
    }
}

impl Drop for HighResPacer {
    fn drop(&mut self) {
        if !self.timer.is_invalid() && !self.timer.0.is_null() {
            let _ = unsafe { CloseHandle(self.timer) };
        }
    }
}

/// Scoped RAII Bluetooth audio stream counter lease (`0..=MAX_CONCURRENT_BT_AUDIO_STREAMS`).
/// Tracks active concurrent wireless audio streams accurately across connect/disconnect/E-STOP.
struct BtAudioLease {
    counter: Arc<AtomicU8>,
}

impl BtAudioLease {
    fn try_acquire(counter: &Arc<AtomicU8>, max_streams: u8) -> Option<Self> {
        let mut cur = counter.load(Ordering::Acquire);
        loop {
            if cur >= max_streams {
                return None;
            }
            match counter.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        counter: Arc::clone(counter),
                    });
                }
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for BtAudioLease {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Lazy Bluetooth audio codec (instantiated ONLY when BT audio is active for that specific model).
enum BtCodec {
    Ds5Opus(Box<DualSenseOpusEncoder>),
    Ds4Sbc(Box<DualShock4SbcEncoder>),
}

/// Lazy shared-hub WASAPI capture + DSP pipeline (zero memory/thread cost while idle; shares 1 OS
/// WASAPI capture across all controllers listening to the same `(target_pid, endpoint_id)`).
struct AudioDspCapture {
    hub: Arc<SharedAudioCaptureHub>,
    sub: Option<AudioCaptureSubscription>,
    dsp: BassHapticsDsp,
    spectrum: Spectrum16,
    asrc: MicroAsrcController,
    out_resampler: StereoCubicResampler,
    active_key: (u32, String),
    next_retry_at: Option<Instant>,
    retry_backoff_ms: u64,
    last_error: AudioErrorCode,
}

impl AudioDspCapture {
    fn new(hub: Arc<SharedAudioCaptureHub>, target_fill_frames: f64) -> Self {
        Self {
            hub,
            sub: None,
            dsp: BassHapticsDsp::new(48_000.0),
            spectrum: Spectrum16::new(48_000.0),
            asrc: MicroAsrcController::new(target_fill_frames, 250.0),
            out_resampler: StereoCubicResampler::new(),
            active_key: (0, String::new()),
            next_retry_at: None,
            retry_backoff_ms: 250,
            last_error: AudioErrorCode::Ok,
        }
    }

    /// Ensure capture subscription matches `(target_pid, endpoint_id)`.
    /// Returns `true` if a new ring/subscription was created (callers holding a downstream
    /// `WasapiRenderHandle` MUST rebind to the new `ring()` and `is_silent_flag()`).
    fn ensure_capture(&mut self, target_pid: u32, endpoint_id: &str) -> bool {
        let norm_ep = if target_pid > 0 && supports_process_loopback() {
            String::new()
        } else {
            endpoint_id.trim().to_ascii_lowercase()
        };
        let desired = (target_pid, norm_ep);
        if let Some(sub) = &self.sub
            && self.active_key == desired
        {
            self.last_error = sub.error_code();
            return false;
        }
        if let Some(retry_at) = self.next_retry_at
            && Instant::now() < retry_at
            && self.active_key == desired
        {
            return false;
        }
        self.stop_capture();
        self.active_key = desired;
        self.asrc.reset();
        self.out_resampler.reset();

        match self.hub.subscribe(target_pid, endpoint_id) {
            Ok(sub) => {
                self.last_error = sub.error_code();
                self.sub = Some(sub);
                self.retry_backoff_ms = 250;
                self.next_retry_at = None;
                true
            }
            Err(_) => {
                self.last_error = AudioErrorCode::InitFailed;
                self.next_retry_at =
                    Some(Instant::now() + Duration::from_millis(self.retry_backoff_ms));
                self.retry_backoff_ms = (self.retry_backoff_ms * 2).min(5000);
                true
            }
        }
    }

    fn ring(&self) -> Option<&Arc<Mutex<PcmRing>>> {
        self.sub.as_ref().map(AudioCaptureSubscription::ring)
    }

    fn is_silent(&self) -> bool {
        self.sub
            .as_ref()
            .is_none_or(AudioCaptureSubscription::is_silent)
    }

    fn is_silent_flag(&self) -> Option<Arc<AtomicBool>> {
        self.sub
            .as_ref()
            .map(AudioCaptureSubscription::is_silent_flag)
    }

    fn stop_capture(&mut self) {
        self.sub = None;
        self.dsp.reset();
        self.spectrum.reset();
        self.asrc.reset();
        self.out_resampler.reset();
        self.last_error = AudioErrorCode::Ok;
    }
}

/// Rolling p50 / p95 write-latency estimator (zero heap allocs).
struct LatencyWindow {
    samples: [u32; 64],
    cursor: usize,
    count: usize,
}

impl LatencyWindow {
    fn new() -> Self {
        Self {
            samples: [0; 64],
            cursor: 0,
            count: 0,
        }
    }

    fn push(&mut self, us: u32) {
        self.samples[self.cursor] = us;
        self.cursor = (self.cursor + 1) % 64;
        self.count = (self.count + 1).min(64);
    }

    fn percentiles(&self) -> (u32, u32) {
        if self.count == 0 {
            return (0, 0);
        }
        let mut sorted = [0u32; 64];
        sorted[..self.count].copy_from_slice(&self.samples[..self.count]);
        sorted[..self.count].sort_unstable();
        let p50 = sorted[self.count / 2];
        let p95 = sorted[(self.count * 95 / 100).min(self.count - 1)];
        (p50, p95)
    }
}

/// Continuous-phase 60 Hz (L) + 150 Hz (R) voice-coil rumble synthesizer for ViGEm feedback during DS5 BT audio.
struct GameRumbleSynth {
    phase_l: f32,
    phase_r: f32,
}

impl GameRumbleSynth {
    fn new() -> Self {
        Self {
            phase_l: 0.0,
            phase_r: 0.0,
        }
    }

    fn synthesize_32(&mut self, left_heavy: u8, right_fast: u8, out: &mut [f32; HAPTICS_FRAME_BYTES]) -> bool {
        if left_heavy == 0 && right_fast == 0 {
            out.fill(0.0);
            return false;
        }
        let amp_l = (left_heavy as f32 / 255.0) * 0.85;
        let amp_r = (right_fast as f32 / 255.0) * 0.75;
        let step_l = 2.0 * PI * 60.0 / HAPTICS_SAMPLE_RATE_HZ;
        let step_r = 2.0 * PI * 150.0 / HAPTICS_SAMPLE_RATE_HZ;
        for i in 0..HAPTICS_FRAME_STEREO_SAMPLES {
            let vl = self.phase_l.sin() * amp_l;
            let vr = self.phase_r.sin() * amp_r;
            out[i * 2] = vl;
            out[i * 2 + 1] = vr;
            self.phase_l = (self.phase_l + step_l) % (2.0 * PI);
            self.phase_r = (self.phase_r + step_r) % (2.0 * PI);
        }
        true
    }
}

pub(crate) fn run_sony_output_worker(
    core: Arc<PulsePadEngineCore>,
    slot_idx: usize,
    _generation: ControllerGeneration,
    mut hid_out: OverlappedHidHandle,
    cuebus: CueBusReader,
) {
    let slot = &core.slots[slot_idx];
    let (model, transport, usb_render_ep) = {
        let m = slot.meta.read();
        (m.model, m.transport, m.usb_render_endpoint_id.clone())
    };

    if model.is_dualsense() {
        run_dualsense_output_loop(
            &core,
            slot_idx,
            model,
            transport,
            usb_render_ep,
            &mut hid_out,
            &cuebus,
        );
    } else {
        run_ds4_output_loop(
            &core,
            slot_idx,
            model,
            transport,
            usb_render_ep,
            &mut hid_out,
            &cuebus,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn run_dualsense_output_loop(
    core: &Arc<PulsePadEngineCore>,
    slot_idx: usize,
    model: ControllerModel,
    transport: ControllerTransport,
    usb_render_ep: Option<String>,
    hid_out: &mut OverlappedHidHandle,
    cuebus: &CueBusReader,
) {
    let slot = &core.slots[slot_idx];
    let is_bt = transport == ControllerTransport::Bluetooth;
    let is_edge = model == ControllerModel::DualSenseEdge;

    let mut pacer: Option<HighResPacer> = None;
    let mut mmcss: Option<MmcssGuard> = None;
    let mut bt_lease: Option<BtAudioLease> = None;
    let mut codec: Option<BtCodec> = None;
    let mut audio_cap: Option<AudioDspCapture> = None;
    let mut usb_mirror: Option<WasapiRenderHandle> = None;
    let mut usb_mirror_guard: Option<ActiveMirrorEndpointGuard> = None;
    let mut usb_mirror_retry_at: Option<Instant> = None;
    let mut usb_chirp_cancel = Arc::new(AtomicBool::new(false));
    let mut usb_chirp_thread: Option<JoinHandle<()>> = None;

    let mut bt_seq = 0u8;
    let mut pkt_counter = 0u8;
    let mut bt_audio_primed = false;
    let mut bt_takeover_done = !is_bt;
    let mut bt_leds_settle_ticks = 0u8;
    let mut bt_takeover_settle_until: Option<Instant> = None;
    let mut consecutive_write_errs = 0u32;
    let mut prev_underrun = false;
    let mut jitter = AdaptiveJitterTarget::new(720.0, 1152.0, 96.0);
    let mut last_params: Option<DualSenseOutputParams> = None;
    let mut classic_rumble_latched = false;
    let mut armed_triggers = false;
    let mut armed_rumble = false;
    let mut armed_audio = false;

    let mut chirp_remaining_ticks = 0u32;
    let mut chirp_haptics = false;
    let mut chirp_route_ov: Option<AudioRouteTarget> = None;
    let mut chirp_phase = 0.0f32;
    let mut chirp_hap_phase = 0.0f32;

    let mut rumble_synth = GameRumbleSynth::new();
    let mut latency_win = LatencyWindow::new();
    let mut dropped_tx = 0u32;
    let mut last_streaming_flag = false;
    let mut last_dest_code = 0u8;
    let mut last_err_code = 0u8;
    let mut host_ts = 0u32;
    let anim_epoch = Instant::now();
    let mut last_rms_level = 0.0f32;
    let mut last_led_anim_at: Option<Instant> = None;

    let mut pcm_in_scratch = [0.0f32; (512 + 16) * 2];
    let mut pcm_opus_480 = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];
    let mut opus_out = [0u8; DS5_OPUS_FRAME_BYTES];
    let mut haptics_64 = [0u8; HAPTICS_FRAME_BYTES];
    let mut native_hap = [0.0f32; HAPTICS_FRAME_BYTES];
    let mut state_buf = [0u8; DS5_SET_STATE_LEN];
    let mut bt_state_rep = [0u8; DS5_BT_OUTPUT_STATE_LEN];
    let mut bt_prime_rep = [0u8; DS5_BT_PRIME_LEN];
    let mut bt_audio_rep = [0u8; DS5_BT_SPEAKER_LEN];
    let mut bt_comb_rep = [0u8; DS5_BT_COMBINED_LEN];
    let mut usb_rep = [0u8; DS5_EDGE_USB_OUTPUT_LEN];

    while !slot.stop.load(Ordering::Relaxed) && !core.shutting_down.load(Ordering::Relaxed) {
        let estop = core.emergency_stop.load(Ordering::Relaxed);
        let profile = Arc::clone(&*slot.profile.read());
        let (ov, pending_chirp_flags, pending_chirp_route) = {
            let mut g = slot.overrides.lock();
            if estop {
                g.test_rumble_lr = [0, 0];
                g.chirp_pending_flags = 0;
                g.chirp_route_override = None;
            }
            let snap = *g;
            let flags = g.chirp_pending_flags;
            let route_ov = g.chirp_route_override;
            g.chirp_pending_flags = 0;
            g.chirp_route_override = None;
            (snap, flags, route_ov)
        };

        // Run USB chirp join/spawn strictly OUTSIDE `slot.overrides` lock so E-STOP stays wait-free!
        if pending_chirp_flags != 0 && !estop {
            if is_bt {
                chirp_remaining_ticks = 45; // 45 * 10.667 ms ~= 480 ms
                chirp_haptics = (pending_chirp_flags & 0x02) != 0;
                chirp_route_ov = pending_chirp_route;
                chirp_phase = 0.0;
                chirp_hap_phase = 0.0;
            } else if let Some(ep) = &usb_render_ep {
                usb_chirp_cancel.store(true, Ordering::SeqCst);
                if let Some(th) = usb_chirp_thread.take() {
                    let _ = th.join();
                }
                usb_chirp_cancel = Arc::new(AtomicBool::new(false));
                usb_chirp_thread = spawn_usb_test_chirp(
                    ep.clone(),
                    (pending_chirp_flags & 0x02) != 0,
                    Arc::clone(&usb_chirp_cancel),
                    Arc::clone(&core.emergency_stop),
                );
            }
        }

        if estop {
            chirp_remaining_ticks = 0;
            usb_chirp_cancel.store(true, Ordering::SeqCst);
        }

        let effective_route = if estop {
            AudioRouteTarget::Off
        } else if chirp_remaining_ticks > 0 {
            chirp_route_ov
                .or(ov.route_override)
                .unwrap_or(if profile.audio.route == AudioRouteTarget::Off {
                    AudioRouteTarget::AutoFollowJack
                } else {
                    profile.audio.route
                })
        } else {
            ov.route_override.unwrap_or(profile.audio.route)
        };

        let jack_hp = slot.jack_headphones.load(Ordering::Relaxed);
        let bt_dest = if is_bt && !ov.all_audio_muted {
            resolve_ds5_bt_destination(effective_route, jack_hp)
        } else {
            None
        };
        let want_bt_streaming = is_bt && bt_dest.is_some();
        let mut bt_budget_denied = false;
        if want_bt_streaming {
            if bt_lease.is_none() {
                bt_lease = BtAudioLease::try_acquire(
                    &core.bt_audio_active_count,
                    MAX_CONCURRENT_BT_AUDIO_STREAMS,
                );
                if bt_lease.is_some() {
                    core.bump_structural_seq();
                } else {
                    bt_budget_denied = true;
                }
            }
        } else if bt_lease.take().is_some() {
            core.bump_structural_seq();
        }
        let bt_streaming = want_bt_streaming && bt_lease.is_some();

        // USB opt-in mirror lifecycle (never mutating USB DAC unless explicitly requested)
        let want_usb_mirror = !is_bt
            && !estop
            && !ov.all_audio_muted
            && profile.audio.usb_wasapi_mirror
            && effective_route != AudioRouteTarget::Off
            && usb_render_ep.is_some();
        if want_usb_mirror {
            if usb_mirror_guard.is_none()
                && let Some(ep) = &usb_render_ep
            {
                usb_mirror_guard = Some(core.audio_hub.register_active_mirror(ep));
            }
            let cap = audio_cap.get_or_insert_with(|| {
                AudioDspCapture::new(Arc::clone(&core.audio_hub), jitter.target())
            });
            let pid = if ov.session_target_pid > 0 {
                ov.session_target_pid
            } else {
                profile.audio.target_pid
            };
            let capture_rebound = cap.ensure_capture(
                pid,
                profile.audio.source_endpoint_id.as_deref().unwrap_or(""),
            );
            if capture_rebound {
                if let Some(mut old_mirror) = usb_mirror.take() {
                    old_mirror.stop();
                }
                usb_mirror_retry_at = None;
            }
            if usb_mirror.as_ref().is_some_and(|m| !m.is_alive()) {
                if let Some(mut dead) = usb_mirror.take() {
                    dead.stop();
                }
                usb_mirror_retry_at = Some(Instant::now() + Duration::from_secs(2));
            }
            if usb_mirror.is_none()
                && usb_mirror_retry_at.is_none_or(|t| Instant::now() >= t)
                && let Some(ep) = &usb_render_ep
                && let (Some(ring), Some(sil_flag)) = (cap.ring(), cap.is_silent_flag())
            {
                match WasapiRenderHandle::start(
                    ep.clone(),
                    Arc::clone(ring),
                    sil_flag,
                    profile.haptics_dsp,
                    Arc::clone(&core.emergency_stop),
                ) {
                    Ok(h) => {
                        usb_mirror = Some(h);
                        usb_mirror_retry_at = None;
                    }
                    Err(_) => {
                        usb_mirror_retry_at = Some(Instant::now() + Duration::from_secs(2));
                    }
                }
            } else if let Some(m) = &usb_mirror {
                m.update_haptics_config(profile.haptics_dsp);
            }
        } else {
            usb_mirror_retry_at = None;
            if let Some(mut m) = usb_mirror.take() {
                m.stop();
            }
            usb_mirror_guard = None;
        }

        let packed_game = slot.game_rumble_packed.load(Ordering::Relaxed);
        let game_l = ((packed_game >> 8) & 0xFF) as u8;
        let game_r = (packed_game & 0xFF) as u8;
        let desired_rumble_l = if estop {
            0
        } else {
            ov.test_rumble_lr[0].max(game_l)
        };
        let desired_rumble_r = if estop {
            0
        } else {
            ov.test_rumble_lr[1].max(game_r)
        };

        let cue = if estop {
            Default::default()
        } else {
            cuebus.current_modulation()
        };
        let mut eff_haptics = profile.haptics_dsp;
        if cue.active {
            if cue.pre_drop_blackout {
                eff_haptics.intensity_ceiling = 0.0;
            } else if cue.drop_boost > 0.0 {
                let scale = 1.0 + cue.drop_boost * 0.45;
                eff_haptics.sub_bass_gain = (eff_haptics.sub_bass_gain * scale).min(2.0);
                eff_haptics.kick_gain = (eff_haptics.kick_gain * scale).min(2.0);
            }
        }

        let bat_packed = slot.battery_packed.load(Ordering::Relaxed);
        let bat_pct = (bat_packed & 0xFF) as u8;
        let bat_charging = ((bat_packed >> 8) & 0xFF) == 1;
        let game_lb = slot.game_lightbar_packed.load(Ordering::Relaxed);
        let game_lb_active = profile.leds.allow_game_lightbar && (game_lb & 0x0100_0000) != 0;
        let anim_active = !estop
            && !profile.competitive_low_latency
            && !game_lb_active
            && profile.leds.needs_host_animation(false, bat_pct, bat_charging);

        let mut leds = profile.leds;
        if let Some([r, g, b]) = cue.flash_rgb {
            leds.r = r;
            leds.g = g;
            leds.b = b;
        } else if game_lb_active {
            leds.r = ((game_lb >> 16) & 0xFF) as u8;
            leds.g = ((game_lb >> 8) & 0xFF) as u8;
            leds.b = (game_lb & 0xFF) as u8;
        } else if !profile.competitive_low_latency {
            // Throttle animated RGB transitions to ~20 Hz so 10.667 ms BT audio ticks don't churn SetStateData.
            let should_step_anim = !anim_active
                || last_led_anim_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(48));
            if should_step_anim {
                let (r, g, b, _, _) = profile.leds.evaluate_frame(
                    anim_epoch.elapsed().as_millis() as u64,
                    bat_pct,
                    bat_charging,
                    last_rms_level,
                    false,
                );
                leds.r = r;
                leds.g = g;
                leds.b = b;
                if anim_active {
                    last_led_anim_at = Some(Instant::now());
                }
            } else if let Some(prev) = last_params.as_ref() {
                leds.r = prev.leds.r;
                leds.g = prev.leds.g;
                leds.b = prev.leds.b;
            }
        }
        if ov.all_audio_muted {
            leds.mute_led = MuteLedMode::Breathing;
        } else if ov.software_mic_muted {
            leds.mute_led = MuteLedMode::Solid;
        }

        let is_usb_native_only = !is_bt
            && effective_virtual_mode(model, profile.virtual_mode)
                == VirtualControllerMode::NativeOnly;

        let params = DualSenseOutputParams {
            transport,
            rumble_right: if bt_streaming { 0 } else { desired_rumble_r },
            rumble_left: if bt_streaming { 0 } else { desired_rumble_l },
            improved_rumble_emu: profile.haptics_dsp.ds5_improved_rumble,
            haptic_lpf: profile.haptics_dsp.ds5_haptic_lpf,
            haptic_power_reduction: profile.haptics_dsp.ds5_haptic_power_reduction.min(7),
            trigger_power_reduction: profile.haptics_dsp.ds5_trigger_power_reduction.min(7),
            trigger_left: if estop {
                TriggerEffectConfig::Off
            } else {
                profile.trigger_left
            },
            trigger_right: if estop {
                TriggerEffectConfig::Off
            } else {
                profile.trigger_right
            },
            leds,
            audio_route: effective_route,
            jack_headphones_plugged: jack_hp,
            speaker_volume_pct: profile.audio.speaker_volume_pct,
            headphone_volume_pct: profile.audio.headphone_volume_pct,
            mic_volume_pct: profile.audio.mic_volume_pct,
            speaker_preamp: profile.audio.speaker_preamp,
            mic_muted: ov.software_mic_muted || ov.all_audio_muted,
            all_audio_muted: ov.all_audio_muted,
            audio_contract: profile.audio.ds5_contract,
            host_timestamp: host_ts,
        };
        host_ts = host_ts.wrapping_add(1);

        let mut dirty = compute_dualsense_dirty(
            last_params.as_ref(),
            &params,
            is_usb_native_only,
            &mut armed_triggers,
            &mut armed_rumble,
            &mut armed_audio,
            bt_streaming,
            classic_rumble_latched,
        );

        if bt_streaming {
            let Some(dest) = bt_dest else {
                continue;
            };
            // Enter ActiveAudioRt governor state (MMCSS + lazy high-res pacer)
            let tick_us = match profile.audio.ds5_cadence {
                DualSenseCadenceMode::Cadence10667Us => 10_667,
                DualSenseCadenceMode::Bresenham15Of16 | DualSenseCadenceMode::Lockstep3200Hz => {
                    10_000
                }
            };
            if pacer.is_none() {
                mmcss = MmcssGuard::enter_pro_audio();
            }
            let active_pacer = pacer.get_or_insert_with(|| {
                HighResPacer::new(Duration::from_micros(tick_us))
            });
            active_pacer.set_interval(Duration::from_micros(tick_us));

            if !matches!(codec, Some(BtCodec::Ds5Opus(_))) {
                codec = DualSenseOpusEncoder::new()
                    .ok()
                    .map(|e| BtCodec::Ds5Opus(Box::new(e)));
            }
            let cap = audio_cap.get_or_insert_with(|| {
                AudioDspCapture::new(Arc::clone(&core.audio_hub), jitter.target())
            });
            cap.asrc.set_target_fill(jitter.target());
            if chirp_remaining_ticks == 0 {
                let pid = if ov.session_target_pid > 0 {
                    ov.session_target_pid
                } else {
                    profile.audio.target_pid
                };
                cap.ensure_capture(
                    pid,
                    profile.audio.source_endpoint_id.as_deref().unwrap_or(""),
                );
            }

            if !bt_audio_primed {
                // Empirically verified DualSense BT prime sequence: 0x31 -> 0x32 prime.
                // Perform two-stage BT LED takeover cleanly: send `LIGHT_OUT` (initial_bt_takeover)
                // WITHOUT `leds` here, then deliver custom RGB + dots + triggers 2 ticks (~21 ms)
                // later via `0x36` so Sony FW never cancels RGB with `LIGHT_OUT`!
                // Check both write results so transient BT timeouts retry next tick instead of
                // leaving audio unprimed or LED takeover skipped.
                let need_takeover = !bt_takeover_done;
                let prime_dirty = DualSenseDirtyFlags {
                    audio_route: true,
                    initial_bt_takeover: need_takeover,
                    ..Default::default()
                };
                build_dualsense_set_state(&params, prime_dirty, &mut state_buf);
                bt_seq = (bt_seq + 1) & 0x0F;
                build_dualsense_bt_state_report(bt_seq, &state_buf, &mut bt_state_rep);
                let step1_ok = match hid_out.write_report_timed(&bt_state_rep, Duration::from_millis(25)) {
                    Ok(us) => {
                        if us > 0 {
                            latency_win.push(us);
                        }
                        if need_takeover {
                            bt_takeover_done = true;
                            bt_leds_settle_ticks = 2;
                            bt_takeover_settle_until = None;
                        }
                        true
                    }
                    Err(e) if e.is_fatal_disconnect() => break,
                    Err(_) => {
                        dropped_tx = dropped_tx.saturating_add(1);
                        false
                    }
                };

                if step1_ok {
                    build_dualsense_set_state(
                        &params,
                        DualSenseDirtyFlags::audio_only(),
                        &mut state_buf,
                    );
                    build_dualsense_bt_prime_report(&state_buf, &mut bt_prime_rep);
                    match hid_out.write_report_timed(&bt_prime_rep, Duration::from_millis(25)) {
                        Ok(us) => {
                            if us > 0 {
                                latency_win.push(us);
                            }
                            bt_audio_primed = true;
                            // Do NOT overwrite `last_params` here — leave pending LEDs/triggers/mute_led
                            // dirty so the follow-up `0x36` report commits them reliably!
                            dirty.audio_route = false;
                        }
                        Err(e) if e.is_fatal_disconnect() => break,
                        Err(_) => {
                            dropped_tx = dropped_tx.saturating_add(1);
                        }
                    }
                }
            }

            let want_in_frames = match profile.audio.ds5_cadence {
                DualSenseCadenceMode::Cadence10667Us => 512usize,
                _ => 480usize,
            };
            let peek_cap = (want_in_frames + 12).min(528);

            // Generate either test chirp OR peek canonical 48 kHz PCM from PcmRing for closed-loop ASRC
            let has_native_rumble = rumble_synth.synthesize_32(
                desired_rumble_l,
                desired_rumble_r,
                &mut native_hap,
            );
            let chirp_active = chirp_remaining_ticks > 0;
            let chirp_hap_active = chirp_active && chirp_haptics;
            let target_fill_u = jitter.target_usize();
            let (in_frames_avail, ring_cursor) = if chirp_active {
                chirp_remaining_ticks -= 1;
                let gen_frames = (want_in_frames + 4).min(528);
                let step_tone = 2.0 * PI * 440.0 / 48_000.0;
                for i in 0..gen_frames {
                    let s = (chirp_phase + (i as f32) * step_tone).sin() * 0.40;
                    pcm_in_scratch[i * 2] = s;
                    pcm_in_scratch[i * 2 + 1] = s;
                }
                if chirp_hap_active {
                    let step_h = 2.0 * PI * 75.0 / HAPTICS_SAMPLE_RATE_HZ;
                    for i in 0..HAPTICS_FRAME_STEREO_SAMPLES {
                        let v = chirp_hap_phase.sin() * 0.60;
                        chirp_hap_phase = (chirp_hap_phase + step_h) % (2.0 * PI);
                        native_hap[i * 2] = v;
                        native_hap[i * 2 + 1] = v;
                    }
                }
                (gen_frames, None)
            } else if let Some(ring_arc) = cap.ring() {
                let (fill, peeked, sgen, head) = {
                    let mut ring = ring_arc.lock();
                    // Trim excess startup/post-pause lag (> target + 20 ms) immediately so latency
                    // locks onto the low-latency floor without waiting seconds for +-250 ppm ASRC.
                    if ring.len_frames() > target_fill_u + 960 {
                        ring.trim_oldest_to(target_fill_u);
                    }
                    let fill = ring.len_frames();
                    let (p, g, h) = ring.peek_with_cursor(&mut pcm_in_scratch[..peek_cap * 2]);
                    (fill, p, g, h)
                };
                if !cap.is_silent() {
                    cap.asrc.update(fill);
                }
                (peeked, Some((sgen, head)))
            } else {
                (0, None)
            };

            // Closed-loop stateful resampler (512 -> 480 @ step 1.0667 * ASRC) consuming EXACT frames!
            let base_step = (want_in_frames as f64) / (DS5_OPUS_FRAME_SAMPLES as f64);
            let step = if chirp_active {
                base_step
            } else {
                base_step * cap.asrc.ratio_multiplier()
            };
            let (consumed, w) = cap.out_resampler.process(
                &pcm_in_scratch[..in_frames_avail * 2],
                step,
                &mut pcm_opus_480,
            );
            if !chirp_active {
                jitter.record_tick(
                    w < DS5_OPUS_FRAME_SAMPLES,
                    cap.is_silent(),
                    Instant::now(),
                );
                cap.asrc.set_target_fill(jitter.target());
            }
            apply_underrun_fade(
                &mut pcm_opus_480,
                w,
                DS5_OPUS_FRAME_SAMPLES,
                &mut prev_underrun,
            );
            if let Some((sgen, head)) = ring_cursor {
                if let Some(ring_arc) = cap.ring() {
                    ring_arc.lock().consume_with_cursor(sgen, head, consumed);
                }
            } else {
                let step_tone = 2.0 * PI * 440.0 / 48_000.0;
                chirp_phase = (chirp_phase + (consumed as f32) * step_tone) % (2.0 * PI);
            }

            if consumed > 0 {
                cap.spectrum.analyze_stereo(&pcm_in_scratch[..consumed * 2]);
            }
            if consumed < want_in_frames {
                pcm_in_scratch[consumed * 2..want_in_frames * 2].fill(0.0);
            }
            let native_ref = if has_native_rumble || chirp_hap_active {
                Some(&native_hap)
            } else {
                None
            };
            let kind = cap.dsp.process_tick(
                &pcm_in_scratch[..want_in_frames * 2],
                profile.audio.ds5_cadence,
                &eff_haptics,
                native_ref,
                &mut haptics_64,
            );

            // Mono mixdown ONLY for built-in speaker (post-resample is LTI-equivalent and preserves stereo DSP!)
            if dest == BluetoothAudioDestination::DualSenseSpeaker {
                mix_mono_inplace(&mut pcm_opus_480);
            }

            let opus_ok = if let Some(BtCodec::Ds5Opus(enc)) = &mut codec {
                enc.encode_stereo_f32(&pcm_opus_480, &mut opus_out).is_ok()
            } else {
                false
            };
            let opus_ref = if opus_ok { Some(&opus_out) } else { None };

            // Let DualSense finish processing `LIGHT_OUT` takeover for 2 ticks (~21 ms) before
            // transmitting the first RGB/player-dot `0x36` state payload.
            if bt_leds_settle_ticks > 0 && !estop {
                bt_leds_settle_ticks -= 1;
                dirty = DualSenseDirtyFlags::default();
            }

            let send_combined = should_send_ds5_combined(
                kind,
                dirty.any(),
                estop,
                eff_haptics.mix_policy,
                eff_haptics.intensity_ceiling,
                profile.audio.ds5_cadence,
            );
            let sending_state = send_combined && dirty.any();
            if sending_state {
                build_dualsense_set_state(&params, dirty, &mut state_buf);
            } else {
                state_buf.fill(0);
            }

            bt_seq = (bt_seq + 1) & 0x0F;
            pkt_counter = pkt_counter.wrapping_add(1);
            let write_res = if send_combined {
                build_dualsense_bt_combined_report(
                    bt_seq,
                    pkt_counter,
                    profile.audio.ds5_contract,
                    dest,
                    false,
                    &state_buf,
                    &haptics_64,
                    opus_ref,
                    &mut bt_comb_rep,
                );
                hid_out.write_report_timed(&bt_comb_rep, Duration::from_millis(25))
            } else if let Some(op) = opus_ref {
                build_dualsense_bt_audio_report(
                    bt_seq,
                    pkt_counter,
                    profile.audio.ds5_contract,
                    dest,
                    false,
                    op,
                    &mut bt_audio_rep,
                );
                hid_out.write_report_timed(&bt_audio_rep, Duration::from_millis(20))
            } else {
                Ok(0)
            };

            let mut err_code = cap.last_error;
            match write_res {
                Ok(us) => {
                    consecutive_write_errs = 0;
                    if sending_state {
                        if dirty.rumble {
                            classic_rumble_latched = false;
                        }
                        last_params = Some(params);
                    }
                    if us > 0 {
                        latency_win.push(us);
                    }
                }
                Err(e) if e.is_fatal_disconnect() => break,
                Err(_) => {
                    dropped_tx = dropped_tx.saturating_add(1);
                    consecutive_write_errs = consecutive_write_errs.saturating_add(1);
                    err_code = AudioErrorCode::HidWriteError;
                    if consecutive_write_errs >= 4 {
                        // Self-heal BT audio link after consecutive transient radio write errors.
                        bt_audio_primed = false;
                        consecutive_write_errs = 0;
                    }
                }
            }

            let dest_code = if dest == BluetoothAudioDestination::DualSenseHeadset {
                2u8
            } else {
                1u8
            };
            last_rms_level = cap.dsp.last_rms_l.max(cap.dsp.last_rms_r);
            publish_output_telemetry(
                core,
                slot_idx,
                true,
                dest_code,
                err_code as u8,
                &latency_win,
                dropped_tx,
                cap.asrc.current_ppm() as f32,
                [cap.dsp.last_rms_l, cap.dsp.last_rms_r],
                cap.spectrum.bands,
                &mut last_streaming_flag,
                &mut last_dest_code,
                &mut last_err_code,
            );

            // Wait until next exact 10.667 / 10.0 ms deadline — wake early ONLY on `estop_wake`
            // (NEVER on 250 Hz ViGEm game rumble!). On OS scheduling stalls, trim ONLY excess stale
            // frames down to target fill instead of wiping the whole ring to silence!
            let stalled = active_pacer.wait_next_or_wake(Some(slot.wakes.estop_wake.0));
            if stalled {
                let ring_empty = if let Some(ring_arc) = cap.ring() {
                    let mut ring = ring_arc.lock();
                    ring.trim_oldest_to(jitter.target_usize());
                    ring.len_frames() == 0
                } else {
                    false
                };
                if ring_empty {
                    cap.out_resampler.reset();
                }
            }
        } else {
            // ActiveInput power mode: drop pacer + MMCSS, release BT audio codecs & capture if idle!
            bt_leds_settle_ticks = 0;
            consecutive_write_errs = 0;
            prev_underrun = false;
            jitter.reset();
            if pacer.take().is_some() {
                mmcss = None;
                bt_audio_primed = false;
                codec = None;
                if !want_usb_mirror && let Some(mut cap) = audio_cap.take() {
                    cap.stop_capture();
                }
            } else if !want_usb_mirror
                && let Some(mut cap) = audio_cap.take()
            {
                cap.stop_capture();
            }

            // Two-stage BT LED takeover when not streaming audio: send `LIGHT_OUT` first (without
            // `leds`), then enforce a monotonic 22 ms deadline (`bt_takeover_settle_until`) so early
            // `slot.wakes.output` signals never cut the settling delay short before custom RGB!
            let takeover_settling = bt_takeover_settle_until
                .is_some_and(|deadline| Instant::now() < deadline);
            if !takeover_settling {
                bt_takeover_settle_until = None;
            }
            if is_bt && !bt_takeover_done {
                let takeover_dirty = DualSenseDirtyFlags {
                    initial_bt_takeover: true,
                    ..Default::default()
                };
                build_dualsense_set_state(&params, takeover_dirty, &mut state_buf);
                bt_seq = (bt_seq + 1) & 0x0F;
                build_dualsense_bt_state_report(bt_seq, &state_buf, &mut bt_state_rep);
                match hid_out.write_report_timed(&bt_state_rep, Duration::from_millis(25)) {
                    Ok(us) => {
                        bt_takeover_done = true;
                        bt_takeover_settle_until = Some(Instant::now() + Duration::from_millis(22));
                        if us > 0 {
                            latency_win.push(us);
                        }
                    }
                    Err(e) if e.is_fatal_disconnect() => break,
                    Err(_) => dropped_tx = dropped_tx.saturating_add(1),
                }
            } else if dirty.any() && (!takeover_settling || estop) {
                if estop {
                    bt_takeover_settle_until = None;
                }
                build_dualsense_set_state(&params, dirty, &mut state_buf);
                let write_res = if is_bt {
                    bt_seq = (bt_seq + 1) & 0x0F;
                    build_dualsense_bt_state_report(bt_seq, &state_buf, &mut bt_state_rep);
                    hid_out.write_report_timed(&bt_state_rep, Duration::from_millis(25))
                } else {
                    let cap_len = hid_out.output_cap_len().min(DS5_EDGE_USB_OUTPUT_LEN);
                    if let Some(n) =
                        build_dualsense_usb_output_slice(&state_buf, is_edge, &mut usb_rep[..cap_len])
                    {
                        hid_out.write_report_timed(&usb_rep[..n], Duration::from_millis(25))
                    } else {
                        Ok(0)
                    }
                };
                match write_res {
                    Ok(us) => {
                        if dirty.rumble {
                            classic_rumble_latched =
                                params.rumble_left > 0 || params.rumble_right > 0;
                        }
                        last_params = Some(params);
                        if us > 0 {
                            latency_win.push(us);
                        }
                    }
                    Err(e) if e.is_fatal_disconnect() => break,
                    Err(_) => dropped_tx = dropped_tx.saturating_add(1),
                }
            }

            let usb_dest = if !is_bt && !estop && !ov.all_audio_muted {
                match effective_route {
                    AudioRouteTarget::UsbSplitBoth => 4u8,
                    AudioRouteTarget::Off => 0u8,
                    _ => 3u8,
                }
            } else {
                0u8
            };
            let mirror_live =
                want_usb_mirror && usb_mirror.as_ref().is_some_and(WasapiRenderHandle::is_alive);
            let mut err_code = if bt_budget_denied {
                AudioErrorCode::BtRadioBudgetFull as u8
            } else {
                audio_cap
                    .as_ref()
                    .map(|c| c.last_error as u8)
                    .unwrap_or(AudioErrorCode::Ok as u8)
            };
            if want_usb_mirror && !mirror_live && err_code == 0 {
                err_code = AudioErrorCode::EndpointLost as u8;
            }
            let mut bands = [0.0f32; 16];
            last_rms_level = 0.0;
            if mirror_live
                && let Some(cap) = audio_cap.as_mut()
                && let Some(ring_arc) = cap.ring()
            {
                let peeked = ring_arc.lock().peek_interleaved(&mut pcm_in_scratch[..512 * 2]);
                if peeked > 0 {
                    cap.spectrum.analyze_stereo(&pcm_in_scratch[..peeked * 2]);
                    bands = cap.spectrum.bands;
                    last_rms_level = bands[0].max(bands[1]).max(bands[2]).max(bands[3]);
                }
            }
            publish_output_telemetry(
                core,
                slot_idx,
                mirror_live && err_code == 0,
                usb_dest,
                err_code,
                &latency_win,
                dropped_tx,
                0.0,
                [0.0; 2],
                bands,
                &mut last_streaming_flag,
                &mut last_dest_code,
                &mut last_err_code,
            );

            // True zero-spin idle sleep (`250 ms`, `50 ms` when animated RGB active, `33 ms` USB mirror,
            // or remaining monotonic takeover settle duration when awaiting Sony FW `LIGHT_OUT`).
            let wait_ms = if let Some(deadline) = bt_takeover_settle_until {
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .clamp(1, 25) as u32
            } else if mirror_live {
                33
            } else if anim_active {
                50
            } else {
                250
            };
            let _ = unsafe { WaitForSingleObject(slot.wakes.output.0, wait_ms) };
        }
    }

    // Clean exit disarm (respecting NativeOnly USB passthrough!)
    usb_chirp_cancel.store(true, Ordering::SeqCst);
    if let Some(mut m) = usb_mirror.take() {
        m.stop();
    }
    drop(usb_mirror_guard);
    if let Some(mut cap) = audio_cap.take() {
        cap.stop_capture();
    }
    if let Some(th) = usb_chirp_thread.take() {
        let _ = th.join();
    }
    if bt_lease.take().is_some() {
        core.bump_structural_seq();
    }
    drop(pacer);
    drop(mmcss);

    let disarm_dirty = DualSenseDirtyFlags {
        rumble: armed_rumble || classic_rumble_latched,
        haptic_lpf: false,
        motor_power: false,
        triggers: armed_triggers,
        audio_route: is_bt && bt_audio_primed,
        mic_vol: false,
        mic_mute: false,
        leds: false,
        mute_led: false,
        initial_bt_takeover: false,
        restore_usb_unmute: false,
    };
    if disarm_dirty.any() {
        let disarm_params = DualSenseOutputParams {
            transport,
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
            speaker_volume_pct: 0,
            headphone_volume_pct: 0,
            mic_volume_pct: 0,
            speaker_preamp: 0,
            mic_muted: true,
            all_audio_muted: false,
            audio_contract: pulsepad_core::DualSenseAudioContract::DualSenseClient,
            host_timestamp: host_ts,
        };
        build_dualsense_set_state(&disarm_params, disarm_dirty, &mut state_buf);
        if is_bt {
            bt_seq = (bt_seq + 1) & 0x0F;
            build_dualsense_bt_state_report(bt_seq, &state_buf, &mut bt_state_rep);
            let _ = hid_out.write_report_timed(&bt_state_rep, Duration::from_millis(25));
        } else {
            let cap_len = hid_out.output_cap_len().min(DS5_EDGE_USB_OUTPUT_LEN);
            if let Some(n) =
                build_dualsense_usb_output_slice(&state_buf, is_edge, &mut usb_rep[..cap_len])
            {
                let _ = hid_out.write_report_timed(&usb_rep[..n], Duration::from_millis(25));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_dualsense_dirty(
    prev: Option<&DualSenseOutputParams>,
    cur: &DualSenseOutputParams,
    is_usb_native_only: bool,
    armed_triggers: &mut bool,
    armed_rumble: &mut bool,
    armed_audio: &mut bool,
    bt_streaming: bool,
    classic_rumble_latched: bool,
) -> DualSenseDirtyFlags {
    let mut dirty = DualSenseDirtyFlags::default();

    match prev {
        None => {
            if !is_usb_native_only || cur.trigger_left != TriggerEffectConfig::Off || cur.trigger_right != TriggerEffectConfig::Off {
                dirty.triggers = true;
                *armed_triggers = true;
            }
            if !bt_streaming && (!is_usb_native_only || cur.rumble_left > 0 || cur.rumble_right > 0) {
                dirty.rumble = true;
                *armed_rumble = true;
            }
            if !is_usb_native_only || cur.audio_route != AudioRouteTarget::Off || cur.all_audio_muted {
                dirty.audio_route = true;
                *armed_audio = true;
            }
            if cur.haptic_lpf {
                dirty.haptic_lpf = true;
            }
            if !is_usb_native_only
                || cur.haptic_power_reduction > 0
                || cur.trigger_power_reduction > 0
            {
                dirty.motor_power = true;
            }
            if !is_usb_native_only && cur.audio_route != AudioRouteTarget::Off {
                dirty.mic_vol = true;
            }
            dirty.leds = true;
            dirty.mute_led = true;
        }
        Some(p) => {
            if bt_streaming {
                if classic_rumble_latched {
                    dirty.rumble = true;
                }
            } else if p.rumble_left != cur.rumble_left
                || p.rumble_right != cur.rumble_right
                || p.improved_rumble_emu != cur.improved_rumble_emu
            {
                dirty.rumble = true;
                *armed_rumble = true;
            }
            if p.haptic_lpf != cur.haptic_lpf {
                dirty.haptic_lpf = true;
            }
            if p.haptic_power_reduction != cur.haptic_power_reduction
                || p.trigger_power_reduction != cur.trigger_power_reduction
            {
                dirty.motor_power = true;
            }
            if p.trigger_left != cur.trigger_left || p.trigger_right != cur.trigger_right {
                dirty.triggers = true;
                *armed_triggers = true;
            }
            if p.audio_route != cur.audio_route
                || p.jack_headphones_plugged != cur.jack_headphones_plugged
                || p.speaker_volume_pct != cur.speaker_volume_pct
                || p.headphone_volume_pct != cur.headphone_volume_pct
                || p.speaker_preamp != cur.speaker_preamp
                || p.audio_contract != cur.audio_contract
                || p.all_audio_muted != cur.all_audio_muted
            {
                dirty.audio_route = true;
                *armed_audio = true;
            }
            if p.mic_volume_pct != cur.mic_volume_pct
                && (!is_usb_native_only || cur.audio_route != AudioRouteTarget::Off)
            {
                dirty.mic_vol = true;
            }
            if p.all_audio_muted && !cur.all_audio_muted {
                dirty.restore_usb_unmute = true;
            }
            if p.mic_muted != cur.mic_muted || p.all_audio_muted != cur.all_audio_muted {
                dirty.mic_mute = true;
            }
            if p.leds.r != cur.leds.r
                || p.leds.g != cur.leds.g
                || p.leds.b != cur.leds.b
                || p.leds.brightness != cur.leds.brightness
                || p.leds.player_led_mask != cur.leds.player_led_mask
            {
                dirty.leds = true;
            }
            if p.leds.mute_led != cur.leds.mute_led {
                dirty.mute_led = true;
            }
        }
    }
    dirty
}

#[allow(clippy::too_many_arguments)]
fn run_ds4_output_loop(
    core: &Arc<PulsePadEngineCore>,
    slot_idx: usize,
    model: ControllerModel,
    transport: ControllerTransport,
    usb_render_ep: Option<String>,
    hid_out: &mut OverlappedHidHandle,
    cuebus: &CueBusReader,
) {
    let slot = &core.slots[slot_idx];
    let is_bt = transport == ControllerTransport::Bluetooth;
    // DS4 v1 (PID 0x05C4) lacks a USB UAC audio codec; only v2 (0x09CC) & Dongle (0x0BA0) support USB audio.
    let usb_audio_capable = !is_bt
        && matches!(
            model,
            ControllerModel::DualShock4V2 | ControllerModel::DualShock4Dongle
        );

    let mut pacer: Option<HighResPacer> = None;
    let mut mmcss: Option<MmcssGuard> = None;
    let mut bt_lease: Option<BtAudioLease> = None;
    let mut codec: Option<BtCodec> = None;
    let mut audio_cap: Option<AudioDspCapture> = None;
    let mut erm_engine = ErmHapticsEngine::new(48_000.0, ErmMotorProfile::DUALSHOCK4);
    let mut usb_mirror: Option<WasapiRenderHandle> = None;
    let mut usb_mirror_guard: Option<ActiveMirrorEndpointGuard> = None;
    let mut usb_mirror_retry_at: Option<Instant> = None;
    let mut usb_chirp_cancel = Arc::new(AtomicBool::new(false));
    let mut usb_chirp_thread: Option<JoinHandle<()>> = None;

    let mut ds4_armed = false;
    let mut ds4_silent_ticks = 0u32;
    let mut ds4_consecutive_write_errs = 0u32;
    let mut ds4_prev_underrun = false;
    let mut ds4_jitter = AdaptiveJitterTarget::new(1088.0, 1536.0, 96.0);
    let mut frame_num = 0u16;
    let mut last_ctrl_state: Option<(u8, u8, LedConfig, Ds4AudioOverlay)> = None;
    let mut last_erm_sent_at: Option<Instant> = None;
    let mut last_erm_lr = (0u8, 0u8);
    let mut last_dongle_seq = slot.dongle_reconnect_seq.load(Ordering::Acquire);

    let mut chirp_remaining_ticks = 0u32;
    let mut chirp_route_ov: Option<AudioRouteTarget> = None;
    let mut chirp_phase = 0.0f32;

    let mut latency_win = LatencyWindow::new();
    let mut dropped_tx = 0u32;
    let mut last_streaming_flag = false;
    let mut last_dest_code = 0u8;
    let mut last_err_code = 0u8;
    let anim_epoch = Instant::now();
    let mut last_rms_level = 0.0f32;
    let mut last_led_anim_at: Option<Instant> = None;

    let mut pcm_48k_scratch = [0.0f32; (768 + 16) * 2];
    let mut pcm_32k_512 = [0.0f32; (DS4_SBC_FRAME_SAMPLES * 4) * 2];
    let mut sbc_4frames = [0u8; DS4_SBC_FRAME_BYTES * 4];
    let mut bt_ctrl_rep = [0u8; DS4_BT_AUDIO_CONTROL_LEN];
    let mut bt_sbc_rep = [0u8; DS4_BT_AUDIO_4FRAME_LEN];
    let mut usb_rep = [0u8; DS4_USB_OUTPUT_LEN];

    while !slot.stop.load(Ordering::Relaxed) && !core.shutting_down.load(Ordering::Relaxed) {
        let estop = core.emergency_stop.load(Ordering::Relaxed);
        let cur_dongle_seq = slot.dongle_reconnect_seq.load(Ordering::Acquire);
        if cur_dongle_seq != last_dongle_seq {
            last_dongle_seq = cur_dongle_seq;
            last_ctrl_state = None; // Re-send LEDs & audio overlay when DS4 wireless dongle reconnects!
        }

        let profile = Arc::clone(&*slot.profile.read());
        let (ov, pending_chirp_flags, pending_chirp_route) = {
            let mut g = slot.overrides.lock();
            if estop {
                g.test_rumble_lr = [0, 0];
                g.chirp_pending_flags = 0;
                g.chirp_route_override = None;
            }
            let snap = *g;
            let flags = g.chirp_pending_flags;
            let route_ov = g.chirp_route_override;
            g.chirp_pending_flags = 0;
            g.chirp_route_override = None;
            (snap, flags, route_ov)
        };

        // Run USB chirp join/spawn strictly OUTSIDE `slot.overrides` lock so E-STOP stays wait-free!
        if pending_chirp_flags != 0 && !estop {
            if is_bt {
                chirp_remaining_ticks = 30; // 30 * 16 ms = 480 ms
                chirp_route_ov = pending_chirp_route;
                chirp_phase = 0.0;
            } else if usb_audio_capable
                && let Some(ep) = &usb_render_ep
            {
                usb_chirp_cancel.store(true, Ordering::SeqCst);
                if let Some(th) = usb_chirp_thread.take() {
                    let _ = th.join();
                }
                usb_chirp_cancel = Arc::new(AtomicBool::new(false));
                usb_chirp_thread = spawn_usb_test_chirp(
                    ep.clone(),
                    false,
                    Arc::clone(&usb_chirp_cancel),
                    Arc::clone(&core.emergency_stop),
                );
            }
        }

        if estop {
            chirp_remaining_ticks = 0;
            usb_chirp_cancel.store(true, Ordering::SeqCst);
            erm_engine.reset();
        }

        let effective_route = if estop {
            AudioRouteTarget::Off
        } else if chirp_remaining_ticks > 0 {
            chirp_route_ov
                .or(ov.route_override)
                .unwrap_or(if profile.audio.route == AudioRouteTarget::Off {
                    AudioRouteTarget::AutoFollowJack
                } else {
                    profile.audio.route
                })
        } else {
            ov.route_override.unwrap_or(profile.audio.route)
        };

        let jack_hp = slot.jack_headphones.load(Ordering::Relaxed);
        let bt_dest = if is_bt && effective_route != AudioRouteTarget::Off && !ov.all_audio_muted {
            match effective_route {
                AudioRouteTarget::ForceSpeaker => Some(BluetoothAudioDestination::DualShock4Speaker),
                AudioRouteTarget::ForceHeadsetJack => {
                    Some(BluetoothAudioDestination::DualShock4Headset)
                }
                AudioRouteTarget::AutoFollowJack | AudioRouteTarget::UsbSplitBoth => Some(
                    if jack_hp {
                        BluetoothAudioDestination::DualShock4Headset
                    } else {
                        BluetoothAudioDestination::DualShock4Speaker
                    },
                ),
                AudioRouteTarget::Off => None,
            }
        } else {
            None
        };
        let want_bt_streaming = is_bt && bt_dest.is_some();
        let mut bt_budget_denied = false;
        if want_bt_streaming {
            if bt_lease.is_none() {
                bt_lease = BtAudioLease::try_acquire(
                    &core.bt_audio_active_count,
                    MAX_CONCURRENT_BT_AUDIO_STREAMS,
                );
                if bt_lease.is_some() {
                    core.bump_structural_seq();
                } else {
                    bt_budget_denied = true;
                }
            }
        } else if bt_lease.take().is_some() {
            core.bump_structural_seq();
        }
        let bt_streaming = want_bt_streaming && bt_lease.is_some();

        // Optional USB mirror strictly on DS4 v2 / Dongle (NEVER DS4 v1!)
        let want_usb_mirror = usb_audio_capable
            && !estop
            && !ov.all_audio_muted
            && profile.audio.usb_wasapi_mirror
            && effective_route != AudioRouteTarget::Off
            && usb_render_ep.is_some();
        if want_usb_mirror {
            if usb_mirror_guard.is_none()
                && let Some(ep) = &usb_render_ep
            {
                usb_mirror_guard = Some(core.audio_hub.register_active_mirror(ep));
            }
            let cap = audio_cap
                .get_or_insert_with(|| AudioDspCapture::new(Arc::clone(&core.audio_hub), 1536.0));
            let pid = if ov.session_target_pid > 0 {
                ov.session_target_pid
            } else {
                profile.audio.target_pid
            };
            let capture_rebound = cap.ensure_capture(
                pid,
                profile.audio.source_endpoint_id.as_deref().unwrap_or(""),
            );
            if capture_rebound {
                if let Some(mut old_mirror) = usb_mirror.take() {
                    old_mirror.stop();
                }
                usb_mirror_retry_at = None;
            }
            if usb_mirror.as_ref().is_some_and(|m| !m.is_alive()) {
                if let Some(mut dead) = usb_mirror.take() {
                    dead.stop();
                }
                usb_mirror_retry_at = Some(Instant::now() + Duration::from_secs(2));
            }
            if usb_mirror.is_none()
                && usb_mirror_retry_at.is_none_or(|t| Instant::now() >= t)
                && let Some(ep) = &usb_render_ep
                && let (Some(ring), Some(sil_flag)) = (cap.ring(), cap.is_silent_flag())
            {
                match WasapiRenderHandle::start(
                    ep.clone(),
                    Arc::clone(ring),
                    sil_flag,
                    profile.haptics_dsp,
                    Arc::clone(&core.emergency_stop),
                ) {
                    Ok(h) => {
                        usb_mirror = Some(h);
                        usb_mirror_retry_at = None;
                    }
                    Err(_) => {
                        usb_mirror_retry_at = Some(Instant::now() + Duration::from_secs(2));
                    }
                }
            } else if let Some(m) = &usb_mirror {
                m.update_haptics_config(profile.haptics_dsp);
            }
        } else {
            usb_mirror_retry_at = None;
            if let Some(mut m) = usb_mirror.take() {
                m.stop();
            }
            usb_mirror_guard = None;
        }

        let packed_game = slot.game_rumble_packed.load(Ordering::Relaxed);
        let rumble_scale = profile.haptics_dsp.rumble_strength_pct.min(100) as u16;
        let scaled_game_l = ((((packed_game >> 8) & 0xFF) as u16) * rumble_scale / 100) as u8;
        let scaled_game_r = (((packed_game & 0xFF) as u16) * rumble_scale / 100) as u8;
        let base_rumble_l = if estop {
            0
        } else {
            ov.test_rumble_lr[0].max(scaled_game_l)
        };
        let base_rumble_r = if estop {
            0
        } else {
            ov.test_rumble_lr[1].max(scaled_game_r)
        };

        let cue = if estop {
            Default::default()
        } else {
            cuebus.current_modulation()
        };
        let mut eff_haptics = profile.haptics_dsp;
        if cue.active {
            if cue.pre_drop_blackout {
                eff_haptics.intensity_ceiling = 0.0;
            } else if cue.drop_boost > 0.0 {
                let scale = 1.0 + cue.drop_boost * 0.45;
                eff_haptics.sub_bass_gain = (eff_haptics.sub_bass_gain * scale).min(2.0);
                eff_haptics.kick_gain = (eff_haptics.kick_gain * scale).min(2.0);
            }
        }
        let bat_packed = slot.battery_packed.load(Ordering::Relaxed);
        let bat_pct = (bat_packed & 0xFF) as u8;
        let bat_charging = ((bat_packed >> 8) & 0xFF) == 1;
        let game_lb = slot.game_lightbar_packed.load(Ordering::Relaxed);
        let game_lb_active = profile.leds.allow_game_lightbar && (game_lb & 0x0100_0000) != 0;
        let ds4_anim_active = !estop
            && !profile.competitive_low_latency
            && !game_lb_active
            && profile.leds.needs_host_animation(true, bat_pct, bat_charging);

        let mut eff_leds = profile.leds;
        if let Some([r, g, b]) = cue.flash_rgb {
            eff_leds.r = r;
            eff_leds.g = g;
            eff_leds.b = b;
            eff_leds.ds4_flash_on = 0;
            eff_leds.ds4_flash_off = 0;
        } else if game_lb_active {
            eff_leds.r = ((game_lb >> 16) & 0xFF) as u8;
            eff_leds.g = ((game_lb >> 8) & 0xFF) as u8;
            eff_leds.b = (game_lb & 0xFF) as u8;
            eff_leds.ds4_flash_on = 0;
            eff_leds.ds4_flash_off = 0;
        } else if !profile.competitive_low_latency {
            let should_step_anim = !ds4_anim_active
                || last_led_anim_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(48));
            if should_step_anim {
                let (r, g, b, fon, foff) = profile.leds.evaluate_frame(
                    anim_epoch.elapsed().as_millis() as u64,
                    bat_pct,
                    bat_charging,
                    last_rms_level,
                    true,
                );
                eff_leds.r = r;
                eff_leds.g = g;
                eff_leds.b = b;
                eff_leds.ds4_flash_on = fon;
                eff_leds.ds4_flash_off = foff;
                if ds4_anim_active {
                    last_led_anim_at = Some(Instant::now());
                }
            } else if let Some((_, _, prev_l, _)) = last_ctrl_state {
                eff_leds.r = prev_l.r;
                eff_leds.g = prev_l.g;
                eff_leds.b = prev_l.b;
                eff_leds.ds4_flash_on = prev_l.ds4_flash_on;
                eff_leds.ds4_flash_off = prev_l.ds4_flash_off;
            }
        } else {
            eff_leds.ds4_flash_on = 0;
            eff_leds.ds4_flash_off = 0;
        }

        let ds4_poll_ms = profile.audio.ds4_audio_poll_ms.clamp(4, 16);
        let hp_raw = Ds4AudioOverlay::pct_to_ds4_vol(profile.audio.headphone_volume_pct);
        let spk_raw = Ds4AudioOverlay::pct_to_ds4_vol(profile.audio.speaker_volume_pct);
        let bal = profile.audio.headphone_balance.clamp(-100, 100);
        let hp_l_scale = if bal > 0 { (100 - bal) as u16 } else { 100u16 };
        let hp_r_scale = if bal < 0 { (100 + bal) as u16 } else { 100u16 };
        // Zero the inactive output channel cleanly per selected AudioRouteTarget + jack state!
        let (hp_vol, spk_vol) = match effective_route {
            AudioRouteTarget::Off => (0, 0),
            AudioRouteTarget::ForceSpeaker => (0, spk_raw),
            AudioRouteTarget::ForceHeadsetJack => (hp_raw, 0),
            AudioRouteTarget::AutoFollowJack => {
                if jack_hp {
                    (hp_raw, 0)
                } else {
                    (0, spk_raw)
                }
            }
            AudioRouteTarget::UsbSplitBoth => (hp_raw, spk_raw),
        };
        let overlay = Ds4AudioOverlay {
            speaker_enabled: bt_streaming
                || (usb_audio_capable && effective_route != AudioRouteTarget::Off && !ov.all_audio_muted),
            mic_enabled: false,
            headphone_vol_l: ((hp_vol as u16 * hp_l_scale) / 100) as u8,
            headphone_vol_r: ((hp_vol as u16 * hp_r_scale) / 100) as u8,
            mic_vol: 0,
            speaker_vol: spk_vol,
            poll_interval_ms: if bt_streaming { ds4_poll_ms } else { 0 },
        };

        if bt_streaming {
            let Some(dest) = bt_dest else {
                continue;
            };
            if !matches!(codec, Some(BtCodec::Ds4Sbc(_))) {
                codec = DualShock4SbcEncoder::new_32khz()
                    .ok()
                    .map(|e| BtCodec::Ds4Sbc(Box::new(e)));
            }
            let cap = audio_cap.get_or_insert_with(|| {
                AudioDspCapture::new(Arc::clone(&core.audio_hub), ds4_jitter.target())
            });
            cap.asrc.set_target_fill(ds4_jitter.target());
            let chirp_active = chirp_remaining_ticks > 0;
            if !chirp_active {
                let pid = if ov.session_target_pid > 0 {
                    ov.session_target_pid
                } else {
                    profile.audio.target_pid
                };
                cap.ensure_capture(
                    pid,
                    profile.audio.source_endpoint_id.as_deref().unwrap_or(""),
                );
            }

            let target_fill_u = ds4_jitter.target_usize();
            let (in_frames_avail, ring_cursor) = if chirp_active {
                chirp_remaining_ticks -= 1;
                ds4_silent_ticks = 0;
                let gen_frames = 776usize;
                let step_tone = 2.0 * PI * 440.0 / 48_000.0;
                for i in 0..gen_frames {
                    let s = (chirp_phase + (i as f32) * step_tone).sin() * 0.40;
                    pcm_48k_scratch[i * 2] = s;
                    pcm_48k_scratch[i * 2 + 1] = s;
                }
                (gen_frames, None)
            } else if let Some(ring_arc) = cap.ring() {
                let (fill, peeked, sgen, head) = {
                    let mut ring = ring_arc.lock();
                    if ring.len_frames() > target_fill_u + 960 {
                        ring.trim_oldest_to(target_fill_u);
                    }
                    let fill = ring.len_frames();
                    let (p, g, h) = ring.peek_with_cursor(&mut pcm_48k_scratch);
                    (fill, p, g, h)
                };
                if !cap.is_silent() {
                    cap.asrc.update(fill);
                }
                let check_frames = peeked.min(768);
                let peak = pcm_48k_scratch[..check_frames * 2]
                    .iter()
                    .fold(0.0f32, |m, &x| m.max(x.abs()));
                if peak < 1e-4 {
                    ds4_silent_ticks = ds4_silent_ticks.saturating_add(1);
                } else {
                    ds4_silent_ticks = 0;
                }
                (peeked, Some((sgen, head)))
            } else {
                (0, None)
            };

            // Auto-disarm DS4 BT audio cleanly after `ds4_idle_disarm_secs` of silence
            let disarm_threshold_ticks =
                (profile.audio.ds4_idle_disarm_secs as u32).saturating_mul(62);
            let idle_disarmed =
                disarm_threshold_ticks > 0 && ds4_silent_ticks >= disarm_threshold_ticks;

            if idle_disarmed {
                if let Some((sgen, head)) = ring_cursor
                    && let Some(ring_arc) = cap.ring()
                {
                    ring_arc
                        .lock()
                        .consume_with_cursor(sgen, head, in_frames_avail.min(768));
                }
                // Drop ActiveAudioRt resources (MMCSS + 1 ms timer pacer) during idle silence!
                mmcss = None;
                pacer = None;
                erm_engine.reset();
                ds4_prev_underrun = false;
                if ds4_armed {
                    let disarmed = Ds4AudioOverlay {
                        speaker_enabled: false,
                        mic_enabled: false,
                        poll_interval_ms: 0,
                        ..overlay
                    };
                    build_ds4_bt_control_report_dirty(
                        base_rumble_r,
                        base_rumble_l,
                        eff_leds,
                        disarmed,
                        Ds4DirtyFlags::all_no_mic(),
                        &mut bt_ctrl_rep,
                    );
                    let _ = hid_out.write_report_timed(&bt_ctrl_rep, Duration::from_millis(25));
                    ds4_armed = false;
                    last_ctrl_state = Some((base_rumble_r, base_rumble_l, eff_leds, disarmed));
                    last_erm_lr = (base_rumble_l, base_rumble_r);
                    cap.out_resampler.reset();
                    cap.asrc.reset();
                }
                publish_output_telemetry(
                    core,
                    slot_idx,
                    false,
                    0,
                    cap.last_error as u8,
                    &latency_win,
                    dropped_tx,
                    0.0,
                    [0.0; 2],
                    [0.0; 16],
                    &mut last_streaming_flag,
                    &mut last_dest_code,
                    &mut last_err_code,
                );
                let _ = unsafe { WaitForSingleObject(slot.wakes.output.0, 64) };
                continue;
            }

            if pacer.is_none() {
                mmcss = MmcssGuard::enter_pro_audio();
            }
            let active_pacer = pacer.get_or_insert_with(|| HighResPacer::new(Duration::from_millis(16)));

            if !ds4_armed {
                cap.out_resampler.reset();
                cap.asrc.reset();
                if let Some(BtCodec::Ds4Sbc(enc)) = &mut codec {
                    let _ = enc.reset();
                }
                build_ds4_bt_control_report_dirty(
                    base_rumble_r,
                    base_rumble_l,
                    eff_leds,
                    overlay,
                    Ds4DirtyFlags::all_no_mic(),
                    &mut bt_ctrl_rep,
                );
                let _ = hid_out.write_report_timed(&bt_ctrl_rep, Duration::from_millis(25));
                ds4_armed = true;
                last_ctrl_state = Some((base_rumble_r, base_rumble_l, eff_leds, overlay));
            }

            // Closed-loop 48 -> 32 kHz (step = 1.5 * ASRC) with automatic 4th-order Butterworth AA LPF!
            let step = if chirp_active {
                1.5
            } else {
                1.5 * cap.asrc.ratio_multiplier()
            };
            let (consumed, w) = cap.out_resampler.process(
                &pcm_48k_scratch[..in_frames_avail * 2],
                step,
                &mut pcm_32k_512,
            );
            if !chirp_active {
                ds4_jitter.record_tick(
                    w < DS4_SBC_FRAME_SAMPLES * 4,
                    cap.is_silent(),
                    Instant::now(),
                );
                cap.asrc.set_target_fill(ds4_jitter.target());
            }
            apply_underrun_fade(
                &mut pcm_32k_512,
                w,
                DS4_SBC_FRAME_SAMPLES * 4,
                &mut ds4_prev_underrun,
            );
            if let Some((sgen, head)) = ring_cursor {
                if let Some(ring_arc) = cap.ring() {
                    ring_arc.lock().consume_with_cursor(sgen, head, consumed);
                }
            } else {
                let step_tone = 2.0 * PI * 440.0 / 48_000.0;
                chirp_phase = (chirp_phase + (consumed as f32) * step_tone) % (2.0 * PI);
            }

            let consumed_slice = &pcm_48k_scratch[..consumed * 2];
            if consumed > 0 {
                cap.spectrum.analyze_stereo(consumed_slice);
            }

            // Compute physics-calibrated DS4 ERM bass/kick rumble (kickstart + stiction remap + peak-hold!).
            // Peek without clearing until an HID control report is actually transmitted so short
            // `< 50 ms` drum kicks arriving on rate-limited ticks are never discarded.
            let mut erm_l = base_rumble_l;
            let mut erm_r = base_rumble_r;
            let mut erm_rms = [0.0f32; 2];
            if eff_haptics.mix_policy != HapticsMixPolicy::Off && !chirp_active {
                if cap.last_error != AudioErrorCode::Ok || cap.ring().is_none() {
                    erm_engine.reset();
                } else if consumed > 0 {
                    erm_engine.process_stereo_chunk(consumed_slice, &eff_haptics);
                }
                erm_rms = [erm_engine.last_rms_l, erm_engine.last_rms_r];
                last_rms_level = erm_rms[0].max(erm_rms[1]);
                let (bl, br) = erm_engine.peek_latched_rumble();
                erm_l = erm_l.max(((bl as u16 * rumble_scale) / 100) as u8);
                erm_r = erm_r.max(((br as u16 * rumble_scale) / 100) as u8);
            }

            // DS4 BT ERM cadence: 28 ms / |Δ| >= 5 + instant 0-stop, using rumble-only dirty flag (`0x01`)
            // when LEDs/audio didn't change so BT audio frames never stall on volume/LED re-init!
            let delta = erm_l.abs_diff(last_erm_lr.0).max(erm_r.abs_diff(last_erm_lr.1));
            let stop_needed = (erm_l == 0 && erm_r == 0) && (last_erm_lr != (0, 0));
            let rate_ok = last_erm_sent_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(28));
            let non_rumble_changed = last_ctrl_state
                .is_none_or(|(_, _, l, o)| l != eff_leds || o != overlay);
            if non_rumble_changed || stop_needed || (delta >= 5 && rate_ok) {
                let dflags = if non_rumble_changed {
                    Ds4DirtyFlags::all_no_mic()
                } else {
                    Ds4DirtyFlags::rumble_only()
                };
                build_ds4_bt_control_report_dirty(
                    erm_r,
                    erm_l,
                    eff_leds,
                    overlay,
                    dflags,
                    &mut bt_ctrl_rep,
                );
                if hid_out
                    .write_report_timed(&bt_ctrl_rep, Duration::from_millis(20))
                    .is_ok()
                {
                    erm_engine.clear_latched_rumble();
                    last_ctrl_state = Some((erm_r, erm_l, eff_leds, overlay));
                    last_erm_lr = (erm_l, erm_r);
                    last_erm_sent_at = Some(Instant::now());
                }
            }

            if dest == BluetoothAudioDestination::DualShock4Speaker {
                mix_mono_inplace(&mut pcm_32k_512);
            }

            if let Some(BtCodec::Ds4Sbc(enc)) = &mut codec {
                for f in 0..4 {
                    let pcm_chunk = &pcm_32k_512
                        [f * DS4_SBC_FRAME_SAMPLES * 2..(f + 1) * DS4_SBC_FRAME_SAMPLES * 2];
                    if let Ok(dst_frame) = (&mut sbc_4frames
                        [f * DS4_SBC_FRAME_BYTES..(f + 1) * DS4_SBC_FRAME_BYTES])
                        .try_into()
                    {
                        let _ = enc.encode_stereo_f32(pcm_chunk, dst_frame);
                    }
                }
            }

            let mut err_code = cap.last_error;
            if let Some(len) = build_ds4_bt_sbc_report(
                &sbc_4frames,
                4,
                frame_num,
                ds4_poll_ms,
                dest,
                false,
                &mut bt_sbc_rep,
            ) {
                frame_num = frame_num.wrapping_add(4);
                match hid_out.write_report_timed(&bt_sbc_rep[..len], Duration::from_millis(20)) {
                    Ok(us) => {
                        ds4_consecutive_write_errs = 0;
                        latency_win.push(us);
                    }
                    Err(e) if e.is_fatal_disconnect() => break,
                    Err(_) => {
                        dropped_tx = dropped_tx.saturating_add(1);
                        ds4_consecutive_write_errs = ds4_consecutive_write_errs.saturating_add(1);
                        err_code = AudioErrorCode::HidWriteError;
                        if ds4_consecutive_write_errs >= 4 {
                            ds4_armed = false;
                            ds4_consecutive_write_errs = 0;
                        }
                    }
                }
            }

            let dest_code = if dest == BluetoothAudioDestination::DualShock4Headset {
                2u8
            } else {
                1u8
            };
            publish_output_telemetry(
                core,
                slot_idx,
                true,
                dest_code,
                err_code as u8,
                &latency_win,
                dropped_tx,
                cap.asrc.current_ppm() as f32,
                erm_rms,
                cap.spectrum.bands,
                &mut last_streaming_flag,
                &mut last_dest_code,
                &mut last_err_code,
            );

            // Wake early ONLY on `estop_wake` — NEVER on 250 Hz game rumble!
            // On scheduling stalls, trim ONLY excess stale frames to target fill (no full silence wipe!).
            let stalled = active_pacer.wait_next_or_wake(Some(slot.wakes.estop_wake.0));
            if stalled {
                let ring_empty = if let Some(ring_arc) = cap.ring() {
                    let mut ring = ring_arc.lock();
                    ring.trim_oldest_to(ds4_jitter.target_usize());
                    ring.len_frames() == 0
                } else {
                    false
                };
                if ring_empty {
                    cap.out_resampler.reset();
                }
            }
        } else {
            // Auto-disarm DS4 BT audio cleanly when transitioning ActiveAudioRt -> ActiveInput
            ds4_silent_ticks = 0;
            ds4_consecutive_write_errs = 0;
            ds4_prev_underrun = false;
            ds4_jitter.reset();
            if ds4_armed {
                let disarmed = Ds4AudioOverlay {
                    speaker_enabled: false,
                    mic_enabled: false,
                    poll_interval_ms: 0,
                    ..overlay
                };
                build_ds4_bt_control_report_dirty(
                    0,
                    0,
                    eff_leds,
                    disarmed,
                    Ds4DirtyFlags::all_no_mic(),
                    &mut bt_ctrl_rep,
                );
                let _ = hid_out.write_report_timed(&bt_ctrl_rep, Duration::from_millis(25));
                ds4_armed = false;
                last_ctrl_state = Some((0, 0, eff_leds, disarmed));
                last_erm_lr = (0, 0);
            }
            if pacer.take().is_some() {
                mmcss = None;
                codec = None;
            } else {
                mmcss = None;
            }

            // Support standalone ERM bass-to-rumble on DS4 USB AND DS4 BT when Audio Route == Off!
            let want_standalone_erm = !estop && eff_haptics.mix_policy != HapticsMixPolicy::Off;
            let mut bass_lr = (0u8, 0u8);
            let mut rms = [0.0f32; 2];
            let mut bands = [0.0f32; 16];

            if want_standalone_erm {
                let cap = audio_cap
                    .get_or_insert_with(|| AudioDspCapture::new(Arc::clone(&core.audio_hub), 1536.0));
                if !want_usb_mirror {
                    let pid = if ov.session_target_pid > 0 {
                        ov.session_target_pid
                    } else {
                        profile.audio.target_pid
                    };
                    cap.ensure_capture(
                        pid,
                        profile.audio.source_endpoint_id.as_deref().unwrap_or(""),
                    );
                }
                let frames_read = if let Some(ring_arc) = cap.ring() {
                    if want_usb_mirror {
                        ring_arc
                            .lock()
                            .peek_interleaved(&mut pcm_48k_scratch[..768 * 2])
                    } else {
                        ring_arc
                            .lock()
                            .pop_interleaved(&mut pcm_48k_scratch[..768 * 2])
                    }
                } else {
                    0
                };
                if cap.last_error != AudioErrorCode::Ok || cap.ring().is_none() {
                    erm_engine.reset();
                } else if frames_read > 0 {
                    let slice = &pcm_48k_scratch[..frames_read * 2];
                    cap.spectrum.analyze_stereo(slice);
                    erm_engine.process_stereo_chunk(slice, &eff_haptics);
                }
                // Always peek current latched ERM state even on 0-frame ring polls so we never
                // inject false `(0,0)` stop chatter between WASAPI deliveries!
                bass_lr = erm_engine.peek_latched_rumble();
                rms = [erm_engine.last_rms_l, erm_engine.last_rms_r];
                last_rms_level = rms[0].max(rms[1]);
                bands = cap.spectrum.bands;
            } else {
                erm_engine.reset();
                last_rms_level = 0.0;
                if !want_usb_mirror
                    && let Some(mut cap) = audio_cap.take()
                {
                    cap.stop_capture();
                }
            }

            let scaled_bass_l = ((bass_lr.0 as u16 * rumble_scale) / 100) as u8;
            let scaled_bass_r = ((bass_lr.1 as u16 * rumble_scale) / 100) as u8;
            let erm_l = base_rumble_l.max(scaled_bass_l);
            let erm_r = base_rumble_r.max(scaled_bass_r);
            let desired_ctrl = (erm_r, erm_l, eff_leds, overlay);
            let delta = erm_l.abs_diff(last_erm_lr.0).max(erm_r.abs_diff(last_erm_lr.1));
            let stop_needed = (erm_l == 0 && erm_r == 0) && (last_erm_lr != (0, 0));
            // Transport-aware ERM cadence: DS4 USB 12 ms / |Δ| >= 3; DS4 BT 28 ms / |Δ| >= 5
            let (min_interval_ms, min_delta) = if is_bt { (28u64, 5u8) } else { (12u64, 3u8) };
            let rate_ok = last_erm_sent_at
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(min_interval_ms));
            let non_rumble_changed = last_ctrl_state
                .is_none_or(|(_, _, l, o)| l != eff_leds || o != overlay);
            let base_rumble_changed =
                !want_standalone_erm && last_ctrl_state != Some(desired_ctrl);

            if non_rumble_changed
                || stop_needed
                || base_rumble_changed
                || (delta >= min_delta && rate_ok)
            {
                let dflags = if non_rumble_changed {
                    Ds4DirtyFlags::all_no_mic()
                } else {
                    Ds4DirtyFlags::rumble_only()
                };
                let write_res = if is_bt {
                    build_ds4_bt_control_report_dirty(
                        erm_r,
                        erm_l,
                        eff_leds,
                        overlay,
                        dflags,
                        &mut bt_ctrl_rep,
                    );
                    hid_out.write_report_timed(&bt_ctrl_rep, Duration::from_millis(25))
                } else {
                    let usb_audio = if !usb_audio_capable || effective_route == AudioRouteTarget::Off
                    {
                        None
                    } else {
                        Some(overlay)
                    };
                    build_ds4_usb_output_dirty(
                        erm_r,
                        erm_l,
                        eff_leds,
                        usb_audio,
                        dflags,
                        &mut usb_rep,
                    );
                    hid_out.write_report_timed(&usb_rep, Duration::from_millis(25))
                };
                match write_res {
                    Ok(us) => {
                        latency_win.push(us);
                        erm_engine.clear_latched_rumble();
                        last_ctrl_state = Some(desired_ctrl);
                        last_erm_lr = (erm_l, erm_r);
                        last_erm_sent_at = Some(Instant::now());
                    }
                    Err(e) if e.is_fatal_disconnect() => break,
                    Err(_) => dropped_tx = dropped_tx.saturating_add(1),
                }
            }

            let usb_dest = if usb_audio_capable && !estop && effective_route != AudioRouteTarget::Off
            {
                3u8
            } else {
                0u8
            };
            let mirror_live =
                want_usb_mirror && usb_mirror.as_ref().is_some_and(WasapiRenderHandle::is_alive);
            let mut err_code = if bt_budget_denied {
                AudioErrorCode::BtRadioBudgetFull as u8
            } else {
                audio_cap
                    .as_ref()
                    .map(|c| c.last_error as u8)
                    .unwrap_or(AudioErrorCode::Ok as u8)
            };
            if want_usb_mirror && !mirror_live && err_code == 0 {
                err_code = AudioErrorCode::EndpointLost as u8;
            }
            publish_output_telemetry(
                core,
                slot_idx,
                (mirror_live || want_standalone_erm) && err_code == 0,
                usb_dest,
                err_code,
                &latency_win,
                dropped_tx,
                0.0,
                rms,
                bands,
                &mut last_streaming_flag,
                &mut last_dest_code,
                &mut last_err_code,
            );

            let wait_ms = if want_standalone_erm {
                if is_bt { 16 } else { 10 }
            } else if ds4_anim_active {
                50
            } else {
                250
            };
            let _ = unsafe { WaitForSingleObject(slot.wakes.output.0, wait_ms) };
        }
    }

    // Unconditional DS4 exit disarm (USB 0x05 and BT 0x11 — never setting bit 0x40 mic mute!)
    usb_chirp_cancel.store(true, Ordering::SeqCst);
    if let Some(mut m) = usb_mirror.take() {
        m.stop();
    }
    drop(usb_mirror_guard);
    if let Some(mut cap) = audio_cap.take() {
        cap.stop_capture();
    }
    if let Some(th) = usb_chirp_thread.take() {
        let _ = th.join();
    }
    if bt_lease.take().is_some() {
        core.bump_structural_seq();
    }
    drop(pacer);
    drop(mmcss);
    if is_bt {
        build_ds4_bt_control_report_dirty(
            0,
            0,
            LedConfig::default(),
            Ds4AudioOverlay::default(),
            Ds4DirtyFlags::all_no_mic(),
            &mut bt_ctrl_rep,
        );
        let _ = hid_out.write_report_timed(&bt_ctrl_rep, Duration::from_millis(25));
    } else {
        build_ds4_usb_output_dirty(
            0,
            0,
            LedConfig::default(),
            None,
            Ds4DirtyFlags::rumble_only(),
            &mut usb_rep,
        );
        let _ = hid_out.write_report_timed(&usb_rep, Duration::from_millis(25));
    }
}

pub(crate) fn run_xbox_output_worker(
    core: Arc<PulsePadEngineCore>,
    slot_idx: usize,
    _generation: ControllerGeneration,
    xinput_idx: u32,
) {
    let slot = &core.slots[slot_idx];
    let is_bt = slot.meta.read().transport == ControllerTransport::Bluetooth;
    let mut audio_cap: Option<AudioDspCapture> = None;
    let mut erm_engine = ErmHapticsEngine::new(48_000.0, ErmMotorProfile::XBOX);
    let mut last_sent = (0u8, 0u8);
    let mut last_sent_at: Option<Instant> = None;
    let mut pcm_48k = [0.0f32; 768 * 2];
    let mut last_streaming = false;
    let mut last_dest = 0u8;
    let mut last_err = 0u8;
    let latency_win = LatencyWindow::new();

    while !slot.stop.load(Ordering::Relaxed) && !core.shutting_down.load(Ordering::Relaxed) {
        let estop = core.emergency_stop.load(Ordering::Relaxed);
        let profile = Arc::clone(&*slot.profile.read());
        let ov = {
            let mut g = slot.overrides.lock();
            if estop {
                g.test_rumble_lr = [0, 0];
                g.chirp_pending_flags = 0;
                g.chirp_route_override = None;
            }
            *g
        };

        let want_bass_erm =
            !estop && profile.haptics_dsp.mix_policy != HapticsMixPolicy::Off;
        let mut bass_lr = (0u8, 0u8);
        let mut rms = [0.0f32; 2];
        let mut bands = [0.0f32; 16];
        let mut err_code = AudioErrorCode::Ok as u8;

        if want_bass_erm {
            let cap = audio_cap
                .get_or_insert_with(|| AudioDspCapture::new(Arc::clone(&core.audio_hub), 1536.0));
            let pid = if ov.session_target_pid > 0 {
                ov.session_target_pid
            } else {
                profile.audio.target_pid
            };
            cap.ensure_capture(
                pid,
                profile.audio.source_endpoint_id.as_deref().unwrap_or(""),
            );
            err_code = cap.last_error as u8;
            let popped = cap
                .ring()
                .map(|r| r.lock().pop_interleaved(&mut pcm_48k))
                .unwrap_or(0);
            if cap.last_error != AudioErrorCode::Ok || cap.ring().is_none() {
                erm_engine.reset();
            } else if popped > 0 {
                let slice = &pcm_48k[..popped * 2];
                cap.spectrum.analyze_stereo(slice);
                erm_engine.process_stereo_chunk(slice, &profile.haptics_dsp);
            }
            // Peek without clearing on empty polls to eliminate 50-100 Hz false `(0,0)` chatter.
            bass_lr = erm_engine.peek_latched_rumble();
            rms = [erm_engine.last_rms_l, erm_engine.last_rms_r];
            bands = cap.spectrum.bands;
        } else {
            erm_engine.reset();
            if let Some(mut cap) = audio_cap.take() {
                cap.stop_capture();
            }
        }

        let packed_game = slot.game_rumble_packed.load(Ordering::Relaxed);
        let rumble_scale = profile.haptics_dsp.rumble_strength_pct.min(100) as u16;
        let game_l = ((((packed_game >> 8) & 0xFF) as u16) * rumble_scale / 100) as u8;
        let game_r = (((packed_game & 0xFF) as u16) * rumble_scale / 100) as u8;
        let scaled_bass_l = ((bass_lr.0 as u16 * rumble_scale) / 100) as u8;
        let scaled_bass_r = ((bass_lr.1 as u16 * rumble_scale) / 100) as u8;
        let desired = if estop {
            (0, 0)
        } else {
            (
                ov.test_rumble_lr[0].max(game_l).max(scaled_bass_l),
                ov.test_rumble_lr[1].max(game_r).max(scaled_bass_r),
            )
        };

        // Transport-aware Xbox ERM cadence: USB 12 ms / |Δ| >= 3; BT/BLE 30 ms / |Δ| >= 6 + instant 0-stop!
        let (min_interval_ms, min_delta) = if is_bt { (30u64, 6u8) } else { (12u64, 3u8) };
        let delta = desired
            .0
            .abs_diff(last_sent.0)
            .max(desired.1.abs_diff(last_sent.1));
        let stop_needed = desired == (0, 0) && last_sent != (0, 0);
        let rate_ok =
            last_sent_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(min_interval_ms));
        let direct_change = !want_bass_erm && desired != last_sent;
        if stop_needed || direct_change || (delta >= min_delta && rate_ok) {
            let _ = set_xinput_rumble(xinput_idx, desired.0, desired.1);
            erm_engine.clear_latched_rumble();
            last_sent = desired;
            last_sent_at = Some(Instant::now());
        }

        publish_output_telemetry(
            &core,
            slot_idx,
            want_bass_erm && err_code == 0,
            0,
            err_code,
            &latency_win,
            0,
            0.0,
            rms,
            bands,
            &mut last_streaming,
            &mut last_dest,
            &mut last_err,
        );

        let wait_ms = if want_bass_erm {
            if is_bt { 16 } else { 10 }
        } else {
            250
        };
        let _ = unsafe { WaitForSingleObject(slot.wakes.output.0, wait_ms) };
    }

    if let Some(mut cap) = audio_cap.take() {
        cap.stop_capture();
    }
    let _ = set_xinput_rumble(xinput_idx, 0, 0);
}

#[allow(clippy::too_many_arguments)]
fn publish_output_telemetry(
    core: &Arc<PulsePadEngineCore>,
    slot_idx: usize,
    streaming_live: bool,
    active_dest: u8,
    audio_error_code: u8,
    latency: &LatencyWindow,
    dropped_tx: u32,
    asrc_ppm: f32,
    haptic_rms_lr: [f32; 2],
    fft_bands: [f32; 16],
    last_streaming: &mut bool,
    last_dest: &mut u8,
    last_err: &mut u8,
) {
    let structural_changed = streaming_live != *last_streaming
        || active_dest != *last_dest
        || audio_error_code != *last_err;
    if structural_changed {
        *last_streaming = streaming_live;
        *last_dest = active_dest;
        *last_err = audio_error_code;
        core.bump_structural_seq();
    }
    if let Some(mut tel) = core.slots[slot_idx].output_tel.try_lock() {
        let (p50, p95) = latency.percentiles();
        tel.audio_streaming_live = streaming_live;
        tel.active_audio_dest = active_dest;
        tel.audio_error_code = audio_error_code;
        tel.p50_write_us = p50;
        tel.p95_write_us = p95;
        tel.dropped_tx = dropped_tx;
        tel.asrc_ppm = asrc_ppm;
        tel.haptic_rms_lr = haptic_rms_lr;
        tel.fft_bands = fft_bands;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_res_pacer_resets_deadline_on_stall_without_catchup_burst() {
        let mut pacer = HighResPacer::new(Duration::from_millis(10));
        // Simulate a 60 ms OS stall (> 2x interval)
        std::thread::sleep(Duration::from_millis(60));
        assert!(pacer.wait_next(), "stall must be reported");
        // Next tick MUST sleep ~10 ms rather than returning immediately in a catchup burst!
        let t0 = Instant::now();
        assert!(!pacer.wait_next());
        assert!(
            t0.elapsed() >= Duration::from_millis(6),
            "post-stall pacer burst-fired too early: {:?}",
            t0.elapsed()
        );
    }

    #[test]
    fn ds5_combined_delivers_dirty_leds_when_haptics_off_and_defers_only_bresenham_skip() {
        // Core regression guard: when BT audio streams with mix_policy == Off, BassHapticsDsp
        // emits AudioOnly0x35 on every tick. Dirty LEDs/triggers/route MUST promote to 0x36!
        assert!(should_send_ds5_combined(
            CadencePacketKind::AudioOnly0x35,
            true,
            false,
            HapticsMixPolicy::Off,
            0.85,
            DualSenseCadenceMode::Cadence10667Us,
        ));
        assert!(should_send_ds5_combined(
            CadencePacketKind::AudioOnly0x35,
            true,
            false,
            HapticsMixPolicy::Off,
            0.85,
            DualSenseCadenceMode::Bresenham15Of16,
        ));
        assert!(should_send_ds5_combined(
            CadencePacketKind::AudioOnly0x35,
            true,
            false,
            HapticsMixPolicy::MixPreserveNative,
            0.0,
            DualSenseCadenceMode::Bresenham15Of16,
        ));
        // No dirty state + AudioOnly0x35 stays lightweight 0x35
        assert!(!should_send_ds5_combined(
            CadencePacketKind::AudioOnly0x35,
            false,
            false,
            HapticsMixPolicy::Off,
            0.85,
            DualSenseCadenceMode::Cadence10667Us,
        ));
        // Active Bresenham 15:16 tick 16/16 defers non-E-STOP dirty by 1 tick (10 ms)
        assert!(!should_send_ds5_combined(
            CadencePacketKind::AudioOnly0x35,
            true,
            false,
            HapticsMixPolicy::MixPreserveNative,
            0.85,
            DualSenseCadenceMode::Bresenham15Of16,
        ));
        // E-STOP overrides even Bresenham tick 16/16
        assert!(should_send_ds5_combined(
            CadencePacketKind::AudioOnly0x35,
            true,
            true,
            HapticsMixPolicy::MixPreserveNative,
            0.85,
            DualSenseCadenceMode::Bresenham15Of16,
        ));
    }

    #[test]
    fn adaptive_jitter_target_steps_up_on_underruns_and_clamps() {
        let mut j = AdaptiveJitterTarget::new(720.0, 1152.0, 96.0);
        let t0 = Instant::now();
        assert_eq!(j.target(), 720.0);
        // Playback pauses (underruns followed by silence) must NEVER bump latency!
        for pause_idx in 0..5 {
            let base = t0 + Duration::from_millis(pause_idx * 100);
            j.record_tick(true, false, base);
            j.record_tick(true, false, base + Duration::from_millis(11));
            j.record_tick(true, true, base + Duration::from_millis(40));
            j.record_tick(false, false, base + Duration::from_millis(60));
        }
        assert_eq!(
            j.target(),
            720.0,
            "audio pauses transitioning to silence must not ratchet jitter target"
        );
        // Single isolated mid-stream dropout (underrun followed by live audio) does not bump yet
        let t1 = t0 + Duration::from_secs(1);
        j.record_tick(true, false, t1);
        j.record_tick(false, false, t1 + Duration::from_millis(11));
        assert_eq!(j.target(), 720.0);
        // Second confirmed mid-stream dropout within 5 s steps up +96 frames (+2 ms)
        j.record_tick(true, false, t1 + Duration::from_millis(500));
        j.record_tick(false, false, t1 + Duration::from_millis(511));
        assert_eq!(j.target(), 816.0);
        // Repeated confirmed dropouts clamp strictly at max_frames
        for k in 2..20 {
            let tk = t1 + Duration::from_millis(1000 + k * 50);
            j.record_tick(true, false, tk);
            j.record_tick(false, false, tk + Duration::from_millis(11));
        }
        assert_eq!(j.target(), 1152.0);
    }

    #[test]
    fn underrun_fade_ramps_smoothly_out_and_back_in() {
        let mut pcm = [1.0f32; 128 * 2];
        let mut prev_underrun = false;
        apply_underrun_fade(&mut pcm, 64, 128, &mut prev_underrun);
        assert!(prev_underrun);
        // Untouched lead stays 1.0, fade tail ramps down smoothly to 0.0, unwritten tail is 0.0
        assert_eq!(pcm[0], 1.0);
        assert!(pcm[40 * 2] < 1.0 && pcm[40 * 2] > 0.0);
        assert_eq!(pcm[63 * 2], 0.0);
        assert!(pcm[64 * 2..].iter().all(|&x| x == 0.0));

        // First full recovery frame ramps smoothly from ~0.03 up to 1.0 and clears flag
        let mut next = [1.0f32; 128 * 2];
        apply_underrun_fade(&mut next, 128, 128, &mut prev_underrun);
        assert!(!prev_underrun);
        assert!(next[0] > 0.0 && next[0] < 0.05);
        assert_eq!(next[31 * 2], 1.0);
        assert_eq!(next[64 * 2], 1.0);
    }
}
