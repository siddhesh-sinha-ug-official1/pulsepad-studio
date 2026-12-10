//! Zero-allocation real-time DSP engine for PulsePad Studio:
//! - Finite-guarded Dual-band Sub-Bass (25–85 Hz) + Kick Punch (85–160 Hz) Butterworth biquads
//! - 15 Hz DC-blocking HPF at active haptic rate (3000/3200 Hz) protecting linear voice coils
//! - Resonant voice-coil harmonic fold-up (55–180 Hz) for DualSense linear actuators
//! - Configurable Phase-Alignment Delay Line (0–80 ms) compensating Opus algorithmic lookahead
//! - Float32 native + bass-DSP mixer (passing ViGEm native haptics even when `mix_policy == Off`),
//!   soft-knee `tanh` limiter, and HP-shaped 1-LSB TPDF `i8` dithering
//! - Exact `10.6667 ms` (512->480 + 512/16=32) & Bresenham `15:16` (`0x36`/`0x35`) cadence scheduler
//! - EWMA-smoothed $C^0$ anti-windup PI micro-ASRC clock-drift controller (`±500 ppm` clamp)
//! - 16-band log-spaced real-time audio spectrum analyzer for the Flutter UI

use pulsepad_core::{DualSenseCadenceMode, HapticsDspConfig, HapticsMixPolicy};
use std::f32::consts::{FRAC_1_SQRT_2, PI};
use zeroize::Zeroize;

pub const HAPTICS_SAMPLE_RATE_HZ: f32 = 3_000.0;
pub const HAPTICS_LOCKSTEP_RATE_HZ: f32 = 3_200.0;
pub const HAPTICS_FRAME_STEREO_SAMPLES: usize = 32;
pub const HAPTICS_FRAME_BYTES: usize = 64;
const MAX_DELAY_FRAMES: usize = 300; // >= 93 ms @ 3.2 kHz, 100 ms @ 3 kHz

#[inline]
fn sanitize_finite(x: f32, default_val: f32) -> f32 {
    if x.is_finite() { x } else { default_val }
}

/// Direct Form II Transposed 2nd-order biquad filter (finite-guarded, denormal-flushed, allocation-free).
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn safe_params(sample_rate: f32, freq_hz: f32, q: f32) -> (f32, f32, f32) {
        let sr = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        let f = if freq_hz.is_finite() && freq_hz > 0.0 {
            freq_hz
        } else {
            100.0
        };
        let q_safe = if q.is_finite() && q > 0.0 {
            q.max(0.1)
        } else {
            FRAC_1_SQRT_2
        };
        let w0 = 2.0 * PI * (f / sr).clamp(0.0001, 0.49);
        (w0, w0.cos(), w0.sin() / (2.0 * q_safe))
    }

    pub fn lowpass(sample_rate: f32, cutoff_hz: f32, q: f32) -> Self {
        let (_w0, cos_w0, alpha) = Self::safe_params(sample_rate, cutoff_hz, q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_w0) * 0.5) / a0,
            b1: (1.0 - cos_w0) / a0,
            b2: ((1.0 - cos_w0) * 0.5) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn highpass(sample_rate: f32, cutoff_hz: f32, q: f32) -> Self {
        let (_w0, cos_w0, alpha) = Self::safe_params(sample_rate, cutoff_hz, q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + cos_w0) * 0.5) / a0,
            b1: -(1.0 + cos_w0) / a0,
            b2: ((1.0 + cos_w0) * 0.5) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn bandpass(sample_rate: f32, center_hz: f32, q: f32) -> Self {
        let (_w0, cos_w0, alpha) = Self::safe_params(sample_rate, center_hz, q);
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b1: 0.0,
            b2: -alpha / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        // Clamp extreme finite spikes (e.g. f32::MAX) BEFORE recursion so z1/z2 never latch Inf/NaN.
        let input = if x.is_finite() {
            x.clamp(-1.0e6, 1.0e6)
        } else {
            0.0
        };
        let y = self.b0 * input + self.z1;
        let z1 = self.b1 * input - self.a1 * y + self.z2;
        let z2 = self.b2 * input - self.a2 * y;
        if !y.is_finite() || !z1.is_finite() || !z2.is_finite() {
            self.z1 = 0.0;
            self.z2 = 0.0;
            return 0.0;
        }
        // Flush denormals to zero to avoid x86 FPU slowdowns.
        self.z1 = if z1.abs() < 1e-24 { 0.0 } else { z1 };
        self.z2 = if z2.abs() < 1e-24 { 0.0 } else { z2 };
        y
    }

    pub fn reset(&mut self) {
        self.z1.zeroize();
        self.z2.zeroize();
    }
}

/// Stereo filter channel pair.
#[derive(Clone, Copy, Debug)]
struct StereoBiquad {
    l: Biquad,
    r: Biquad,
}

impl StereoBiquad {
    fn new(proto: Biquad) -> Self {
        Self { l: proto, r: proto }
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        (self.l.process(l), self.r.process(r))
    }

    fn reset(&mut self) {
        self.l.reset();
        self.r.reset();
    }
}

/// Output decision from the DualSense cadence scheduler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CadencePacketKind {
    /// Emit `0x36` carrying both the Opus audio frame and 64 B (`32` stereo s8 frames) of `0x92` haptics.
    Combined0x36,
    /// Emit `0x35` carrying Opus audio only (tick 16 of 16 in Bresenham `15:16` mode, or haptics off).
    AudioOnly0x35,
}

/// Zero-allocation DualSense Audio-to-Haptics Bass DSP & Phase-Aligned `0x92` Synthesizer.
pub struct BassHapticsDsp {
    sub_hp: StereoBiquad,
    sub_lp: StereoBiquad,
    kick_bp: StereoBiquad,
    anti_alias: StereoBiquad,
    /// 15 Hz DC-blocking HPF running at active haptic output rate (3000 Hz or 3200 Hz).
    dc_block: StereoBiquad,
    /// 15 Hz DC-blocking HPF running at host sample rate for 4-ch USB mirror voice coils.
    dc_block_fullrate: StereoBiquad,
    // Circular phase-alignment delay line at active haptic rate stereo
    delay_l: [f32; MAX_DELAY_FRAMES],
    delay_r: [f32; MAX_DELAY_FRAMES],
    delay_write_idx: usize,
    // Bresenham 15:16 accumulator ring (holds up to 64 stereo f32 frames)
    haptic_fifo_l: [f32; 64],
    haptic_fifo_r: [f32; 64],
    fifo_head: usize,
    fifo_len: usize,
    // Fast xorshift32 PRNG + high-pass error state for 1-LSB TPDF dithering
    rng_state: u32,
    prev_dither_l: f32,
    prev_dither_r: f32,
    // Telemetry RMS meters (0..=1)
    pub last_rms_l: f32,
    pub last_rms_r: f32,
    pub last_sub_energy: f32,
    pub last_kick_energy: f32,
    last_cadence: Option<DualSenseCadenceMode>,
}

impl BassHapticsDsp {
    pub fn new(host_sample_rate: f32) -> Self {
        let q = FRAC_1_SQRT_2;
        Self {
            sub_hp: StereoBiquad::new(Biquad::highpass(host_sample_rate, 25.0, q)),
            sub_lp: StereoBiquad::new(Biquad::lowpass(host_sample_rate, 85.0, q)),
            kick_bp: StereoBiquad::new(Biquad::bandpass(host_sample_rate, 118.0, 1.35)),
            anti_alias: StereoBiquad::new(Biquad::lowpass(host_sample_rate, 950.0, q)),
            dc_block: StereoBiquad::new(Biquad::highpass(HAPTICS_SAMPLE_RATE_HZ, 15.0, q)),
            dc_block_fullrate: StereoBiquad::new(Biquad::highpass(host_sample_rate, 15.0, q)),
            delay_l: [0.0; MAX_DELAY_FRAMES],
            delay_r: [0.0; MAX_DELAY_FRAMES],
            delay_write_idx: 0,
            haptic_fifo_l: [0.0; 64],
            haptic_fifo_r: [0.0; 64],
            fifo_head: 0,
            fifo_len: 0,
            rng_state: 0x1357_9BDF,
            prev_dither_l: 0.0,
            prev_dither_r: 0.0,
            last_rms_l: 0.0,
            last_rms_r: 0.0,
            last_sub_energy: 0.0,
            last_kick_energy: 0.0,
            last_cadence: None,
        }
    }

    pub fn reset(&mut self) {
        self.sub_hp.reset();
        self.sub_lp.reset();
        self.kick_bp.reset();
        self.anti_alias.reset();
        self.dc_block.reset();
        self.dc_block_fullrate.reset();
        self.delay_l.zeroize();
        self.delay_r.zeroize();
        self.haptic_fifo_l.zeroize();
        self.haptic_fifo_r.zeroize();
        self.delay_write_idx = 0;
        self.fifo_head = 0;
        self.fifo_len = 0;
        self.prev_dither_l = 0.0;
        self.prev_dither_r = 0.0;
        self.last_rms_l = 0.0;
        self.last_rms_r = 0.0;
        self.last_sub_energy = 0.0;
        self.last_kick_energy = 0.0;
        self.last_cadence = None;
    }

    #[inline]
    fn active_haptic_rate(cadence: DualSenseCadenceMode) -> f32 {
        match cadence {
            DualSenseCadenceMode::Lockstep3200Hz => HAPTICS_LOCKSTEP_RATE_HZ,
            DualSenseCadenceMode::Cadence10667Us | DualSenseCadenceMode::Bresenham15Of16 => {
                HAPTICS_SAMPLE_RATE_HZ
            }
        }
    }

    fn sync_cadence(&mut self, cadence: DualSenseCadenceMode) {
        if self.last_cadence != Some(cadence) {
            if self.last_cadence.is_some() {
                self.reset();
            }
            let rate = Self::active_haptic_rate(cadence);
            self.dc_block = StereoBiquad::new(Biquad::highpass(rate, 15.0, FRAC_1_SQRT_2));
            self.last_cadence = Some(cadence);
        }
    }

    /// Process one host stereo audio block (48 kHz interleaved f32):
    /// - `Cadence10667Us`: expects **512** stereo frames (1024 floats), decimates 1:16 -> exact 32 haptic frames (`Combined0x36`).
    /// - `Bresenham15Of16`: expects **480** stereo frames (960 floats), decimates 1:16 -> 30 haptic frames pushed into FIFO; emits `Combined0x36` when `fifo_len >= 32` (15/16 ticks) and `AudioOnly0x35` on tick 16/16 (exact 3,000.000 Hz, 0.00% drift!).
    /// - `Lockstep3200Hz`: expects **480** stereo frames (960 floats), decimates 1:15 -> exact 32 haptic frames (`Combined0x36`).
    ///
    /// When `cfg.mix_policy == HapticsMixPolicy::Off` AND `native_haptics_f32.is_some()` (e.g. ViGEm
    /// game rumble synthesized at 3 kHz), passes the DC-blocked native signal through cleanly without
    /// mixing audio bass.
    pub fn process_tick(
        &mut self,
        pcm_48k_stereo: &[f32],
        cadence: DualSenseCadenceMode,
        cfg: &HapticsDspConfig,
        native_haptics_f32: Option<&[f32; HAPTICS_FRAME_BYTES]>,
        out_haptics_64b: &mut [u8; HAPTICS_FRAME_BYTES],
    ) -> CadencePacketKind {
        out_haptics_64b.fill(0);
        let ceiling_raw = sanitize_finite(cfg.intensity_ceiling, 0.0);
        let ceiling = ceiling_raw.clamp(0.0, 1.0);

        if ceiling <= 0.001 {
            if self.fifo_len > 0
                || self.last_rms_l > 0.0
                || self.last_rms_r > 0.0
                || self.last_sub_energy > 0.0
                || self.last_kick_energy > 0.0
            {
                self.reset();
            }
            return CadencePacketKind::AudioOnly0x35;
        }

        self.sync_cadence(cadence);

        // Pass native game rumble (`native_haptics_f32`) through even when audio-to-haptics bass is Off!
        if cfg.mix_policy == HapticsMixPolicy::Off {
            let Some(nat) = native_haptics_f32 else {
                if self.fifo_len > 0
                    || self.last_rms_l > 0.0
                    || self.last_rms_r > 0.0
                    || self.last_sub_energy > 0.0
                    || self.last_kick_energy > 0.0
                {
                    self.reset();
                }
                return CadencePacketKind::AudioOnly0x35;
            };
            self.last_sub_energy = 0.0;
            self.last_kick_energy = 0.0;
            let mut rms_l = 0.0f32;
            let mut rms_r = 0.0f32;
            for i in 0..HAPTICS_FRAME_STEREO_SAMPLES {
                let nl = sanitize_finite(nat[i * 2], 0.0).clamp(-1.0, 1.0);
                let nr = sanitize_finite(nat[i * 2 + 1], 0.0).clamp(-1.0, 1.0);
                let (dc_l, dc_r) = self.dc_block.process(nl, nr);
                let mix_l = (dc_l * 1.35).tanh() * ceiling;
                let mix_r = (dc_r * 1.35).tanh() * ceiling;
                rms_l += mix_l * mix_l;
                rms_r += mix_r * mix_r;
                out_haptics_64b[i * 2] =
                    self.quantize_i8(mix_l, true, cfg.enable_tpdf_dither) as u8;
                out_haptics_64b[i * 2 + 1] =
                    self.quantize_i8(mix_r, false, cfg.enable_tpdf_dither) as u8;
            }
            self.last_rms_l = (rms_l / HAPTICS_FRAME_STEREO_SAMPLES as f32).sqrt().min(1.0);
            self.last_rms_r = (rms_r / HAPTICS_FRAME_STEREO_SAMPLES as f32).sqrt().min(1.0);
            return CadencePacketKind::Combined0x36;
        }

        let decim = match cadence {
            DualSenseCadenceMode::Lockstep3200Hz => 15usize,
            DualSenseCadenceMode::Cadence10667Us | DualSenseCadenceMode::Bresenham15Of16 => 16usize,
        };
        let in_frames = pcm_48k_stereo.len() / 2;
        let produced = in_frames / decim;

        let sub_gain = sanitize_finite(cfg.sub_bass_gain, 0.0).clamp(0.0, 2.5);
        let kick_gain = sanitize_finite(cfg.kick_gain, 0.0).clamp(0.0, 2.5);
        let fold = sanitize_finite(cfg.harmonic_fold, 0.0).clamp(0.0, 1.0);
        let phase_ms = sanitize_finite(cfg.phase_delay_ms, 0.0).clamp(0.0, 80.0);
        let haptic_rate = Self::active_haptic_rate(cadence);
        let delay_frames = ((phase_ms * haptic_rate) / 1000.0).round() as usize;
        let delay_frames = delay_frames.min(MAX_DELAY_FRAMES - 1);

        let mut sub_acc = 0.0f32;
        let mut kick_acc = 0.0f32;

        for chunk in 0..produced {
            let mut sum_l = 0.0f32;
            let mut sum_r = 0.0f32;
            for k in 0..decim {
                let idx = (chunk * decim + k) * 2;
                let raw_l = pcm_48k_stereo[idx];
                let raw_r = pcm_48k_stereo[idx + 1];

                // Extract Sub-Bass (25-85 Hz) and Kick Punch (85-160 Hz)
                let (hp_l, hp_r) = self.sub_hp.process(raw_l, raw_r);
                let (sub_l, sub_r) = self.sub_lp.process(hp_l, hp_r);
                let (kick_l, kick_r) = self.kick_bp.process(raw_l, raw_r);

                sub_acc += (sub_l * sub_l + sub_r * sub_r) * 0.5;
                kick_acc += (kick_l * kick_l + kick_r * kick_r) * 0.5;

                // Soft harmonic fold-up pushes deep 30-55 Hz sub into DualSense's resonant 70-150 Hz band.
                let fold_l = sub_l * sub_l.abs() * fold * 1.4;
                let fold_r = sub_r * sub_r.abs() * fold * 1.4;

                let comb_l = sub_l * sub_gain + kick_l * kick_gain + fold_l;
                let comb_r = sub_r * sub_gain + kick_r * kick_gain + fold_r;

                let (aa_l, aa_r) = self.anti_alias.process(comb_l, comb_r);
                sum_l += aa_l;
                sum_r += aa_r;
            }
            let dec_l = sum_l / (decim as f32);
            let dec_r = sum_r / (decim as f32);

            // Push into phase-alignment delay line and pull delayed sample
            self.delay_l[self.delay_write_idx] = dec_l;
            self.delay_r[self.delay_write_idx] = dec_r;
            let read_idx =
                (self.delay_write_idx + MAX_DELAY_FRAMES - delay_frames) % MAX_DELAY_FRAMES;
            let aligned_l = self.delay_l[read_idx];
            let aligned_r = self.delay_r[read_idx];
            self.delay_write_idx = (self.delay_write_idx + 1) % MAX_DELAY_FRAMES;

            // Overwrite oldest sample on FIFO overflow so latest transients are never dropped.
            if self.fifo_len == 64 {
                self.fifo_head = (self.fifo_head + 1) % 64;
                self.fifo_len -= 1;
            }
            let tail = (self.fifo_head + self.fifo_len) % 64;
            self.haptic_fifo_l[tail] = aligned_l;
            self.haptic_fifo_r[tail] = aligned_r;
            self.fifo_len += 1;
        }

        if in_frames > 0 {
            self.last_sub_energy = (sub_acc / in_frames as f32).sqrt().min(1.0);
            self.last_kick_energy = (kick_acc / in_frames as f32).sqrt().min(1.0);
        }

        if self.fifo_len < HAPTICS_FRAME_STEREO_SAMPLES {
            return CadencePacketKind::AudioOnly0x35;
        }

        let mut rms_l = 0.0f32;
        let mut rms_r = 0.0f32;

        for i in 0..HAPTICS_FRAME_STEREO_SAMPLES {
            let bass_l = self.haptic_fifo_l[self.fifo_head];
            let bass_r = self.haptic_fifo_r[self.fifo_head];
            self.fifo_head = (self.fifo_head + 1) % 64;
            self.fifo_len -= 1;

            let (raw_mix_l, raw_mix_r) = match (cfg.mix_policy, native_haptics_f32) {
                (HapticsMixPolicy::MixPreserveNative, Some(nat)) => {
                    let nl = sanitize_finite(nat[i * 2], 0.0).clamp(-1.0, 1.0);
                    let nr = sanitize_finite(nat[i * 2 + 1], 0.0).clamp(-1.0, 1.0);
                    let duck = 1.0 - (nl.abs().max(nr.abs()) * 0.45).min(0.45);
                    (nl + bass_l * duck, nr + bass_r * duck)
                }
                _ => (bass_l, bass_r),
            };

            // 15 Hz DC-blocking HPF protects linear voice coils from asymmetric fold/input DC bias
            let (dc_l, dc_r) = self.dc_block.process(raw_mix_l, raw_mix_r);

            // Soft-knee tanh limiter clamped strictly inside ceiling
            let mix_l = (dc_l * 1.35).tanh() * ceiling;
            let mix_r = (dc_r * 1.35).tanh() * ceiling;

            rms_l += mix_l * mix_l;
            rms_r += mix_r * mix_r;

            let ql = self.quantize_i8(mix_l, true, cfg.enable_tpdf_dither);
            let qr = self.quantize_i8(mix_r, false, cfg.enable_tpdf_dither);
            out_haptics_64b[i * 2] = ql as u8;
            out_haptics_64b[i * 2 + 1] = qr as u8;
        }

        self.last_rms_l = (rms_l / HAPTICS_FRAME_STEREO_SAMPLES as f32).sqrt().min(1.0);
        self.last_rms_r = (rms_r / HAPTICS_FRAME_STEREO_SAMPLES as f32).sqrt().min(1.0);
        CadencePacketKind::Combined0x36
    }

    /// Generate 48 kHz stereo float32 pre-decimation bass haptics for optional USB 4-ch DualSense mirror
    /// (channels 2 & 3 of 4-ch UAC stream) and ERM bass extraction on non-DualSense pads.
    pub fn process_stereo_48k_f32(
        &mut self,
        pcm_48k_stereo: &[f32],
        cfg: &HapticsDspConfig,
        out_haptics_48k: &mut [f32],
    ) {
        let frames = (pcm_48k_stereo.len() / 2).min(out_haptics_48k.len() / 2);
        let ceiling = sanitize_finite(cfg.intensity_ceiling, 0.0).clamp(0.0, 1.0);
        if frames == 0 || cfg.mix_policy == HapticsMixPolicy::Off || ceiling <= 0.001 {
            out_haptics_48k.fill(0.0);
            self.last_rms_l = 0.0;
            self.last_rms_r = 0.0;
            self.last_sub_energy = 0.0;
            self.last_kick_energy = 0.0;
            return;
        }
        let sub_gain = sanitize_finite(cfg.sub_bass_gain, 0.0).clamp(0.0, 2.5);
        let kick_gain = sanitize_finite(cfg.kick_gain, 0.0).clamp(0.0, 2.5);
        let fold = sanitize_finite(cfg.harmonic_fold, 0.0).clamp(0.0, 1.0);
        let mut sub_acc = 0.0f32;
        let mut kick_acc = 0.0f32;
        let mut rms_l = 0.0f32;
        let mut rms_r = 0.0f32;
        for f in 0..frames {
            let (hp_l, hp_r) = self.sub_hp.process(pcm_48k_stereo[f * 2], pcm_48k_stereo[f * 2 + 1]);
            let (sub_l, sub_r) = self.sub_lp.process(hp_l, hp_r);
            let (kick_l, kick_r) =
                self.kick_bp.process(pcm_48k_stereo[f * 2], pcm_48k_stereo[f * 2 + 1]);
            sub_acc += (sub_l * sub_l + sub_r * sub_r) * 0.5;
            kick_acc += (kick_l * kick_l + kick_r * kick_r) * 0.5;
            let raw_hl = ((sub_l * sub_gain + kick_l * kick_gain + sub_l * sub_l.abs() * fold * 1.4)
                * 1.35)
                .tanh()
                * ceiling;
            let raw_hr = ((sub_r * sub_gain + kick_r * kick_gain + sub_r * sub_r.abs() * fold * 1.4)
                * 1.35)
                .tanh()
                * ceiling;
            // Remove DC bias introduced by asymmetric harmonic fold-up before feeding USB voice coils.
            let (hl, hr) = self.dc_block_fullrate.process(raw_hl, raw_hr);
            let hl = hl.clamp(-ceiling, ceiling);
            let hr = hr.clamp(-ceiling, ceiling);
            out_haptics_48k[f * 2] = hl;
            out_haptics_48k[f * 2 + 1] = hr;
            rms_l += hl * hl;
            rms_r += hr * hr;
        }
        if frames * 2 < out_haptics_48k.len() {
            out_haptics_48k[frames * 2..].fill(0.0);
        }
        let inv = 1.0 / (frames as f32);
        self.last_sub_energy = (sub_acc * inv).sqrt().min(1.0);
        self.last_kick_energy = (kick_acc * inv).sqrt().min(1.0);
        self.last_rms_l = (rms_l * inv).sqrt().min(1.0);
        self.last_rms_r = (rms_r * inv).sqrt().min(1.0);
    }

    /// Translate bass/kick energy into dual-band ERM rumble `(left_heavy, right_fast)` for DS4 & Xbox.
    pub fn ds4_erm_rumble_fallback(&self, cfg: &HapticsDspConfig) -> (u8, u8) {
        if cfg.mix_policy == HapticsMixPolicy::Off {
            return (0, 0);
        }
        let ceil = sanitize_finite(cfg.intensity_ceiling, 0.0).clamp(0.0, 1.0);
        let sub_gain = sanitize_finite(cfg.sub_bass_gain, 0.0).clamp(0.0, 2.5);
        let kick_gain = sanitize_finite(cfg.kick_gain, 0.0).clamp(0.0, 2.5);
        let heavy = ((self.last_sub_energy * sub_gain * 1.8).tanh() * ceil * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        let fast = ((self.last_kick_energy * kick_gain * 1.8).tanh() * ceil * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        (heavy, fast)
    }

    #[inline]
    fn next_uniform_f32(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        (x as f32) * (1.0 / u32::MAX as f32) - 0.5
    }

    #[inline]
    fn quantize_i8(&mut self, sample: f32, is_left: bool, dither: bool) -> i8 {
        if !sample.is_finite() || sample.abs() < 1e-6 {
            return 0;
        }
        let scaled = sample * 127.0;
        let d = if dither {
            let r = self.next_uniform_f32();
            if is_left {
                let tpdf = r - self.prev_dither_l;
                self.prev_dither_l = r;
                tpdf
            } else {
                let tpdf = r - self.prev_dither_r;
                self.prev_dither_r = r;
                tpdf
            }
        } else {
            0.0
        };
        (scaled + d).round().clamp(-127.0, 127.0) as i8
    }
}

impl Drop for BassHapticsDsp {
    fn drop(&mut self) {
        self.reset();
    }
}

/// Physical brushed-DC Eccentric Rotating Mass (ERM) motor model parameters for DS4 and Xbox pads.
/// Unlike DualSense linear voice coils (~1 ms rise, 0 stiction), ERM rotors have asymmetric mass,
/// spin-up inertia, and a Coulomb static-friction deadband below which low PWM only buzzes/stalls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ErmMotorProfile {
    pub heavy_stiction_floor: u8,
    pub fast_stiction_floor: u8,
    pub kickstart_ms: f32,
    pub heavy_release_ms: f32,
    pub fast_release_ms: f32,
}

impl ErmMotorProfile {
    pub const DUALSHOCK4: Self = Self {
        heavy_stiction_floor: 38,
        fast_stiction_floor: 24,
        kickstart_ms: 24.0,
        heavy_release_ms: 135.0,
        fast_release_ms: 48.0,
    };

    pub const XBOX: Self = Self {
        heavy_stiction_floor: 34,
        fast_stiction_floor: 22,
        kickstart_ms: 22.0,
        heavy_release_ms: 125.0,
        fast_release_ms: 44.0,
    };
}

/// Dedicated physics-aware ERM audio-to-rumble engine for DualShock 4 & Xbox controllers:
/// - Separate sub-bass (28–82 Hz -> Left heavy rotor) and punch/kick (85–230 Hz -> Right fast rotor) bands.
/// - Adaptive slow noise-floor tracker + half-wave onset flux detector so steady music beds do not drone
///   monotonously while explosions, drops, footsteps, and kicks pop cleanly.
/// - Rest-to-spin kickstart overdrive pulse (`22–24 ms`) to break Coulomb stiction immediately.
/// - Per-motor stiction gate (`0` below deadband, smooth remap onto `[floor..=255]`) + peak-hold latch
///   across HID report windows so `< 50 ms` transients are never dropped between packets.
pub struct ErmHapticsEngine {
    sample_rate: f32,
    profile: ErmMotorProfile,
    sub_hp: Biquad,
    sub_lp: Biquad,
    kick_bp: Biquad,
    sub_slow_floor: f32,
    kick_slow_floor: f32,
    prev_sub_rms: f32,
    prev_kick_rms: f32,
    env_heavy: f32,
    env_fast: f32,
    heavy_kickstart_rem_ms: f32,
    fast_kickstart_rem_ms: f32,
    heavy_was_active: bool,
    fast_was_active: bool,
    pending_peak_l: u8,
    pending_peak_r: u8,
    last_out_l: u8,
    last_out_r: u8,
    pub last_rms_l: f32,
    pub last_rms_r: f32,
}

impl ErmHapticsEngine {
    pub fn new(sample_rate: f32, profile: ErmMotorProfile) -> Self {
        let sr = if sample_rate.is_finite() && sample_rate >= 8_000.0 {
            sample_rate
        } else {
            48_000.0
        };
        let q = FRAC_1_SQRT_2;
        Self {
            sample_rate: sr,
            profile,
            sub_hp: Biquad::highpass(sr, 28.0, q),
            sub_lp: Biquad::lowpass(sr, 82.0, q),
            kick_bp: Biquad::bandpass(sr, 138.0, 1.15),
            sub_slow_floor: 0.0,
            kick_slow_floor: 0.0,
            prev_sub_rms: 0.0,
            prev_kick_rms: 0.0,
            env_heavy: 0.0,
            env_fast: 0.0,
            heavy_kickstart_rem_ms: 0.0,
            fast_kickstart_rem_ms: 0.0,
            heavy_was_active: false,
            fast_was_active: false,
            pending_peak_l: 0,
            pending_peak_r: 0,
            last_out_l: 0,
            last_out_r: 0,
            last_rms_l: 0.0,
            last_rms_r: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.sub_hp.reset();
        self.sub_lp.reset();
        self.kick_bp.reset();
        self.sub_slow_floor = 0.0;
        self.kick_slow_floor = 0.0;
        self.prev_sub_rms = 0.0;
        self.prev_kick_rms = 0.0;
        self.env_heavy = 0.0;
        self.env_fast = 0.0;
        self.heavy_kickstart_rem_ms = 0.0;
        self.fast_kickstart_rem_ms = 0.0;
        self.heavy_was_active = false;
        self.fast_was_active = false;
        self.pending_peak_l = 0;
        self.pending_peak_r = 0;
        self.last_out_l = 0;
        self.last_out_r = 0;
        self.last_rms_l = 0.0;
        self.last_rms_r = 0.0;
    }

    /// Analyze an interleaved stereo PCM block and advance the ERM rotor envelopes + peak-hold latch.
    pub fn process_stereo_chunk(&mut self, pcm_stereo: &[f32], cfg: &HapticsDspConfig) -> (u8, u8) {
        let frames = pcm_stereo.len() / 2;
        let ceil = sanitize_finite(cfg.intensity_ceiling, 0.0).clamp(0.0, 1.0);
        if frames == 0 || cfg.mix_policy == HapticsMixPolicy::Off || ceil <= 0.001 {
            self.reset();
            return (0, 0);
        }

        let dt_ms = ((frames as f32) * 1000.0 / self.sample_rate).clamp(1.0, 100.0);
        let sub_gain = sanitize_finite(cfg.sub_bass_gain, 1.0).clamp(0.0, 2.5);
        let kick_gain = sanitize_finite(cfg.kick_gain, 0.85).clamp(0.0, 2.5);

        let mut sub_acc = 0.0f32;
        let mut kick_acc = 0.0f32;
        for f in 0..frames {
            let mono = 0.5 * (pcm_stereo[f * 2] + pcm_stereo[f * 2 + 1]);
            let hp = self.sub_hp.process(mono);
            let sub = self.sub_lp.process(hp);
            let kick = self.kick_bp.process(mono);
            sub_acc += sub * sub;
            kick_acc += kick * kick;
        }
        let inv = 1.0 / (frames as f32);
        let sub_rms = (sub_acc * inv).sqrt();
        let kick_rms = (kick_acc * inv).sqrt();

        // Slow adaptive noise floor (tau ~ 420 ms) separates steady drone from real bass hits/drops
        let floor_alpha = 1.0 - (-dt_ms / 420.0).exp();
        self.sub_slow_floor += (sub_rms - self.sub_slow_floor) * floor_alpha;
        self.kick_slow_floor += (kick_rms - self.kick_slow_floor) * floor_alpha;

        let sub_flux = (sub_rms - self.prev_sub_rms).max(0.0);
        let kick_flux = (kick_rms - self.prev_kick_rms).max(0.0);
        self.prev_sub_rms = sub_rms;
        self.prev_kick_rms = kick_rms;

        // Heavy motor: above-floor sub-bass + sub onset punch (keeps true bass drops strong without droning)
        let sub_excess = (sub_rms - self.sub_slow_floor * 0.58).max(0.0);
        let heavy_drive = ((sub_excess * 2.4 + sub_flux * 2.8) * sub_gain).tanh();

        // Fast motor: sharp transient kick/snare/gunshot energy (high-contrast punch!)
        let kick_excess = (kick_rms - self.kick_slow_floor * 0.72).max(0.0);
        let fast_drive = ((kick_excess * 2.1 + kick_flux * 4.2) * kick_gain).tanh();

        // Asymmetric attack / release envelopes tuned for heavy vs light eccentric weights
        let heavy_rel = (-dt_ms / self.profile.heavy_release_ms).exp();
        self.env_heavy = if heavy_drive > self.env_heavy {
            let atk = 1.0 - (-dt_ms / 12.0).exp();
            self.env_heavy + (heavy_drive - self.env_heavy) * atk
        } else {
            self.env_heavy * heavy_rel
        };

        let fast_rel = (-dt_ms / self.profile.fast_release_ms).exp();
        self.env_fast = if fast_drive > self.env_fast {
            let atk = 1.0 - (-dt_ms / 4.0).exp();
            self.env_fast + (fast_drive - self.env_fast) * atk
        } else {
            self.env_fast * fast_rel
        };

        const ACTIVE_THRESH: f32 = 0.08;
        let heavy_active = self.env_heavy >= ACTIVE_THRESH;
        if heavy_active && !self.heavy_was_active {
            self.heavy_kickstart_rem_ms = self.profile.kickstart_ms;
        }
        self.heavy_was_active = heavy_active;

        let fast_active = self.env_fast >= ACTIVE_THRESH;
        if fast_active && !self.fast_was_active {
            self.fast_kickstart_rem_ms = self.profile.kickstart_ms * 0.75;
        }
        self.fast_was_active = fast_active;

        let heavy_norm = if heavy_active {
            let boost = if self.heavy_kickstart_rem_ms > 0.0 {
                self.heavy_kickstart_rem_ms = (self.heavy_kickstart_rem_ms - dt_ms).max(0.0);
                0.35
            } else {
                0.0
            };
            (self.env_heavy + boost).min(1.0)
        } else {
            self.heavy_kickstart_rem_ms = 0.0;
            0.0
        };

        let fast_norm = if fast_active {
            let boost = if self.fast_kickstart_rem_ms > 0.0 {
                self.fast_kickstart_rem_ms = (self.fast_kickstart_rem_ms - dt_ms).max(0.0);
                0.30
            } else {
                0.0
            };
            (self.env_fast + boost).min(1.0)
        } else {
            self.fast_kickstart_rem_ms = 0.0;
            0.0
        };

        let map_motor = |norm: f32, floor: u8| -> u8 {
            if norm < ACTIVE_THRESH {
                return 0;
            }
            let frac = ((norm - ACTIVE_THRESH) / (1.0 - ACTIVE_THRESH)).clamp(0.0, 1.0);
            let f = floor as f32;
            let raw = f + frac * (255.0 - f);
            (raw * ceil).round().clamp(0.0, 255.0) as u8
        };

        let out_l = map_motor(heavy_norm, self.profile.heavy_stiction_floor);
        let out_r = map_motor(fast_norm, self.profile.fast_stiction_floor);

        self.last_out_l = out_l;
        self.last_out_r = out_r;
        self.pending_peak_l = self.pending_peak_l.max(out_l);
        self.pending_peak_r = self.pending_peak_r.max(out_r);
        self.last_rms_l = (out_l as f32) / 255.0;
        self.last_rms_r = (out_r as f32) / 255.0;
        (out_l, out_r)
    }

    /// Inspect the latched peak rumble without consuming it, so rate-limited ticks never discard
    /// short `< 50 ms` drum kicks before a report is actually transmitted.
    pub fn peek_latched_rumble(&self) -> (u8, u8) {
        (
            self.pending_peak_l.max(self.last_out_l),
            self.pending_peak_r.max(self.last_out_r),
        )
    }

    /// Clear the latched transient peaks strictly after an HID/XInput rumble report is sent.
    pub fn clear_latched_rumble(&mut self) {
        self.pending_peak_l = 0;
        self.pending_peak_r = 0;
    }

    /// Consume the latched peak rumble accumulated since the last HID output packet so short
    /// `< 50 ms` drum kicks and impacts are never dropped between report intervals.
    pub fn take_latched_rumble(&mut self) -> (u8, u8) {
        let out = self.peek_latched_rumble();
        self.clear_latched_rumble();
        out
    }
}

/// EWMA-smoothed, $C^0$ continuous PI micro-ASRC clock-drift regulator keeping a ring buffer
/// centered at `target_fill` while clamping pitch adjustment to `±max_ppm` (default `±250 ppm`).
#[derive(Clone, Copy, Debug)]
pub struct MicroAsrcController {
    target_fill_frames: f64,
    smoothed_fill: f64,
    max_ppm: f64,
    integral_ppm: f64,
    current_ppm: f64,
}

impl MicroAsrcController {
    const EWMA_ALPHA: f64 = 0.05;
    const DEADBAND_NORM: f64 = 0.06;
    /// Critically-damped integral gain (`zeta ~= 0.64` for `g ~= 5e-7`, `Kp_outer = 180`).
    const INTEGRAL_GAIN_PPM: f64 = 0.010;

    pub fn new(target_fill_frames: f64, max_ppm: f64) -> Self {
        let target = if target_fill_frames.is_finite() && target_fill_frames >= 16.0 {
            target_fill_frames
        } else {
            1152.0
        };
        let max_p = if max_ppm.is_finite() {
            max_ppm.clamp(50.0, 500.0)
        } else {
            250.0
        };
        Self {
            target_fill_frames: target,
            smoothed_fill: target,
            max_ppm: max_p,
            integral_ppm: 0.0,
            current_ppm: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.smoothed_fill = self.target_fill_frames;
        self.integral_ppm = 0.0;
        self.current_ppm = 0.0;
    }

    pub fn target_fill_frames(&self) -> f64 {
        self.target_fill_frames
    }

    /// Smoothly retarget the ASRC equilibrium fill depth (used by the adaptive low-latency jitter
    /// buffer to drop latency on healthy hosts and absorb DPC spikes without pitch glitches).
    pub fn set_target_fill(&mut self, target_fill_frames: f64) {
        if target_fill_frames.is_finite() && target_fill_frames >= 16.0 {
            self.target_fill_frames = target_fill_frames;
        }
    }

    /// Update controller with current ring-buffer fill depth (stereo frames); returns adjusted ppm.
    /// Uses EWMA fill smoothing (`alpha = 0.05`), continuous $C^0$ proportional gain across `±6%`,
    /// frozen integral inside deadband (no deadband leak), and clamping anti-windup.
    pub fn update(&mut self, current_fill_frames: usize) -> f64 {
        self.smoothed_fill = self.smoothed_fill * (1.0 - Self::EWMA_ALPHA)
            + (current_fill_frames as f64) * Self::EWMA_ALPHA;
        let norm_err =
            (self.smoothed_fill - self.target_fill_frames) / self.target_fill_frames.max(1.0);
        let abs_e = norm_err.abs();

        let p_term = if abs_e <= Self::DEADBAND_NORM {
            norm_err * 60.0
        } else {
            norm_err.signum()
                * (Self::DEADBAND_NORM * 60.0 + (abs_e - Self::DEADBAND_NORM) * 180.0)
        };

        let tentative = p_term + self.integral_ppm;
        if abs_e > Self::DEADBAND_NORM {
            let saturated_same_sign = (tentative >= self.max_ppm && norm_err > 0.0)
                || (tentative <= -self.max_ppm && norm_err < 0.0);
            if !saturated_same_sign {
                self.integral_ppm = (self.integral_ppm + norm_err * Self::INTEGRAL_GAIN_PPM)
                    .clamp(-self.max_ppm, self.max_ppm);
            }
        }

        let ppm = (p_term + self.integral_ppm).clamp(-self.max_ppm, self.max_ppm);
        self.current_ppm = if ppm.is_finite() { ppm } else { 0.0 };
        self.current_ppm
    }

    pub fn ratio_multiplier(&self) -> f64 {
        1.0 + self.current_ppm * 1e-6
    }

    pub fn current_ppm(&self) -> f64 {
        self.current_ppm
    }
}

/// Lightweight 16-band logarithmic Goertzel/biquad spectrum analyzer for real-time Flutter visualizers.
pub struct Spectrum16 {
    filters: [Biquad; 16],
    pub bands: [f32; 16],
}

impl Spectrum16 {
    const CENTER_HZ: [f32; 16] = [
        32.0, 48.0, 68.0, 96.0, 135.0, 190.0, 270.0, 380.0, 540.0, 760.0, 1080.0, 1520.0, 2150.0,
        3050.0, 4300.0, 6100.0,
    ];

    pub fn new(sample_rate: f32) -> Self {
        // Filter at half-rate (`sample_rate * 0.5`) paired with 2-tap boxcar decimation in `analyze_stereo`
        // while clamping band centers strictly below `0.45 * eff_sr` (safe down to 16 kHz inputs).
        let sr = if sample_rate.is_finite() {
            sample_rate.max(16_000.0)
        } else {
            48_000.0
        };
        let eff_sr = sr * 0.5;
        let nyquist_cap = eff_sr * 0.45;
        let mut filters = [Biquad::bandpass(eff_sr, 100.0, 2.2); 16];
        for (i, &hz) in Self::CENTER_HZ.iter().enumerate() {
            filters[i] = Biquad::bandpass(eff_sr, hz.min(nyquist_cap), 2.4);
        }
        Self {
            filters,
            bands: [0.0; 16],
        }
    }

    pub fn reset(&mut self) {
        for f in &mut self.filters {
            f.reset();
        }
        self.bands.zeroize();
    }

    pub fn analyze_stereo(&mut self, pcm_interleaved: &[f32]) {
        let frames = pcm_interleaved.len() / 2;
        if frames == 0 {
            return;
        }
        let s = |v: f32| if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
        let mut energy = [0.0f32; 16];
        let mut count = 0usize;
        let mut f = 0usize;
        while f < frames {
            let m0 = (s(pcm_interleaved[f * 2]) + s(pcm_interleaved[f * 2 + 1])) * 0.5;
            let mono = if f + 1 < frames {
                let m1 = (s(pcm_interleaved[(f + 1) * 2]) + s(pcm_interleaved[(f + 1) * 2 + 1]))
                    * 0.5;
                (m0 + m1) * 0.5
            } else {
                m0
            };
            for b in 0..16 {
                let y = self.filters[b].process(mono);
                energy[b] += y * y;
            }
            count += 1;
            f += 2;
        }
        let inv = 1.0 / (count.max(1) as f32);
        for b in 0..16 {
            let rms = (energy[b] * inv).sqrt();
            let norm = (rms * 4.0).tanh().clamp(0.0, 1.0);
            self.bands[b] = if norm > self.bands[b] {
                self.bands[b] * 0.3 + norm * 0.7
            } else {
                self.bands[b] * 0.82 + norm * 0.18
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bresenham_15_of_16_achieves_zero_drift_over_1600_ticks() {
        let mut dsp = BassHapticsDsp::new(48_000.0);
        let cfg = HapticsDspConfig {
            phase_delay_ms: 0.0,
            ..Default::default()
        };
        let mut pcm = [0.0f32; 480 * 2];
        let mut out = [0u8; HAPTICS_FRAME_BYTES];
        let mut combined_count = 0usize;
        let mut audio_only_count = 0usize;

        for tick in 0..1600 {
            for s in 0..480 {
                let t = (tick * 480 + s) as f32 / 48_000.0;
                let v = (2.0 * PI * 60.0 * t).sin() * 0.8;
                pcm[s * 2] = v;
                pcm[s * 2 + 1] = v;
            }
            match dsp.process_tick(&pcm, DualSenseCadenceMode::Bresenham15Of16, &cfg, None, &mut out)
            {
                CadencePacketKind::Combined0x36 => combined_count += 1,
                CadencePacketKind::AudioOnly0x35 => audio_only_count += 1,
            }
        }
        assert_eq!(combined_count, 1500);
        assert_eq!(audio_only_count, 100);
    }

    #[test]
    fn cadence_10667us_emits_combined_every_tick_and_clamps_ceiling() {
        let mut dsp = BassHapticsDsp::new(48_000.0);
        let cfg = HapticsDspConfig {
            sub_bass_gain: 2.5,
            intensity_ceiling: 0.5,
            phase_delay_ms: 0.0,
            enable_tpdf_dither: false,
            ..Default::default()
        };
        let mut pcm = [0.0f32; 512 * 2];
        let mut out = [0u8; HAPTICS_FRAME_BYTES];

        for tick in 0..50 {
            for s in 0..512 {
                let t = (tick * 512 + s) as f32 / 48_000.0;
                let v = (2.0 * PI * 55.0 * t).sin();
                pcm[s * 2] = v;
                pcm[s * 2 + 1] = v;
            }
            let kind =
                dsp.process_tick(&pcm, DualSenseCadenceMode::Cadence10667Us, &cfg, None, &mut out);
            assert_eq!(kind, CadencePacketKind::Combined0x36);
            for &byte in &out {
                let val = byte as i8;
                assert!(val.abs() <= 65, "exceeded ceiling: {val}");
            }
        }
        assert!(dsp.last_rms_l > 0.05);
    }

    #[test]
    fn biquad_survives_f32_max_and_nan_without_latching() {
        let mut bq = Biquad::lowpass(48_000.0, 85.0, 0.707);
        assert!(bq.process(f32::MAX).is_finite());
        assert!(bq.process(-f32::MAX).is_finite());
        assert!(bq.process(f32::NAN).is_finite());
        assert!(bq.process(f32::INFINITY).is_finite());
        // Feed normal sine afterward — must remain finite and non-zero!
        let mut energy = 0.0f32;
        for i in 0..2000 {
            let v = (2.0 * PI * 50.0 * (i as f32) / 48_000.0).sin() * 0.5;
            let y = bq.process(v);
            assert!(y.is_finite());
            energy += y * y;
        }
        assert!(energy > 1.0);

        // Non-finite constructor args must still yield a safe finite filter
        let mut bq_bad = Biquad::bandpass(f32::NAN, f32::INFINITY, -1.0);
        assert!(bq_bad.process(0.5).is_finite());
    }

    #[test]
    fn bass_haptics_dc_blocker_removes_dc_and_passes_native_rumble_when_mix_policy_off() {
        let mut dsp = BassHapticsDsp::new(48_000.0);
        let cfg = HapticsDspConfig {
            mix_policy: HapticsMixPolicy::Off,
            intensity_ceiling: 0.85,
            enable_tpdf_dither: false,
            ..Default::default()
        };
        let silence = [0.0f32; 512 * 2];
        let mut out = [0u8; HAPTICS_FRAME_BYTES];

        // Pure DC native signal must decay toward zero via the 15 Hz DC blocker
        let dc_native = [0.8f32; HAPTICS_FRAME_BYTES];
        for _ in 0..120 {
            let kind = dsp.process_tick(
                &silence,
                DualSenseCadenceMode::Cadence10667Us,
                &cfg,
                Some(&dc_native),
                &mut out,
            );
            assert_eq!(kind, CadencePacketKind::Combined0x36);
        }
        let max_dc_tail = out.iter().map(|&b| (b as i8).abs()).max().unwrap();
        assert!(max_dc_tail <= 2, "15 Hz DC blocker failed to strip DC (tail={max_dc_tail})");

        // 60 Hz AC native rumble MUST pass through cleanly even when mix_policy == Off!
        let mut ac_native = [0.0f32; HAPTICS_FRAME_BYTES];
        let mut peak = 0i8;
        for tick in 0..20 {
            for i in 0..HAPTICS_FRAME_STEREO_SAMPLES {
                let t = (tick * HAPTICS_FRAME_STEREO_SAMPLES + i) as f32 / HAPTICS_SAMPLE_RATE_HZ;
                let v = (2.0 * PI * 60.0 * t).sin() * 0.7;
                ac_native[i * 2] = v;
                ac_native[i * 2 + 1] = v;
            }
            let kind = dsp.process_tick(
                &silence,
                DualSenseCadenceMode::Cadence10667Us,
                &cfg,
                Some(&ac_native),
                &mut out,
            );
            assert_eq!(kind, CadencePacketKind::Combined0x36);
            peak = peak.max(out.iter().map(|&b| (b as i8).abs()).max().unwrap());
        }
        assert!(peak > 40, "60 Hz native ViGEm rumble should pass when mix_policy == Off (peak={peak})");
    }

    #[test]
    fn micro_asrc_converges_under_crystal_offset_without_deadband_limit_cycle() {
        let mut asrc = MicroAsrcController::new(1536.0, 250.0);
        // Simulate a constant +120 ppm crystal clock offset with ±48-frame WASAPI sawtooth jitter
        let mut fill = 1536.0f64;
        let mut tail_min_ppm = f64::INFINITY;
        let mut tail_max_ppm = f64::NEG_INFINITY;
        for tick in 0..150_000 {
            let sawtooth = if tick % 2 == 0 { 48.0 } else { -48.0 };
            let ppm = asrc.update((fill + sawtooth).max(0.0).round() as usize);
            assert!((-250.0..=250.0).contains(&ppm));
            fill += 768.0 * (1.0 + 120e-6) - 768.0 * asrc.ratio_multiplier();
            if tick >= 120_000 {
                tail_min_ppm = tail_min_ppm.min(ppm);
                tail_max_ppm = tail_max_ppm.max(ppm);
            }
        }
        assert!(
            (asrc.current_ppm() - 120.0).abs() < 2.0,
            "ASRC failed to track +120 ppm offset (got {} ppm, fill={fill})",
            asrc.current_ppm()
        );
        assert!(
            (tail_max_ppm - tail_min_ppm) < 2.0,
            "ASRC limit-cycled in steady state (span {}..{})",
            tail_min_ppm,
            tail_max_ppm
        );
        assert!((fill - 1536.0).abs() < 120.0, "buffer fill drifted: {fill}");

        // Bad constructor values must not produce NaN
        let mut bad = MicroAsrcController::new(f64::NAN, f64::INFINITY);
        assert!(bad.update(1000).is_finite());
    }

    #[test]
    fn spectrum16_440hz_peaks_in_380_540hz_isolates_nan_and_resets() {
        let mut spec = Spectrum16::new(48_000.0);
        let mut pcm = [0.0f32; 480 * 2];
        for tick in 0..15 {
            for s in 0..480 {
                let t = (tick * 480 + s) as f32 / 48_000.0;
                let v = (2.0 * PI * 440.0 * t).sin() * 0.8;
                pcm[s * 2] = v;
                // Inject NaN on R channel — L channel must still drive spectrum!
                pcm[s * 2 + 1] = if s % 10 == 0 { f32::NAN } else { v };
            }
            spec.analyze_stereo(&pcm);
        }
        let peak_bin = spec
            .bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap();
        assert!(
            peak_bin == 7 || peak_bin == 8,
            "440 Hz peaked in wrong bin {peak_bin} (bands={:?})",
            spec.bands
        );
        spec.reset();
        assert!(spec.bands.iter().all(|&b| b == 0.0));
    }

    #[test]
    fn silence_quantizes_to_exact_zero_even_with_dither_enabled() {
        let mut dsp = BassHapticsDsp::new(48_000.0);
        let cfg = HapticsDspConfig {
            enable_tpdf_dither: true,
            ..Default::default()
        };
        let silence = [0.0f32; 512 * 2];
        let mut out = [0x55u8; HAPTICS_FRAME_BYTES];
        dsp.process_tick(
            &silence,
            DualSenseCadenceMode::Cadence10667Us,
            &cfg,
            None,
            &mut out,
        );
        assert!(out.iter().all(|&b| b == 0));
    }

    #[test]
    fn erm_haptics_engine_distinguishes_impacts_applies_stiction_floor_and_peak_holds() {
        let mut erm = ErmHapticsEngine::new(48_000.0, ErmMotorProfile::DUALSHOCK4);
        let cfg = HapticsDspConfig {
            mix_policy: HapticsMixPolicy::MixPreserveNative,
            sub_bass_gain: 1.2,
            kick_gain: 1.2,
            intensity_ceiling: 1.0,
            ..Default::default()
        };

        // 1. Quiet silence -> exact 0 (never buzzes below stiction floor)
        let silence = [0.0f32; 480 * 2];
        assert_eq!(erm.process_stereo_chunk(&silence, &cfg), (0, 0));

        // 2. Sharp 135 Hz kick burst (10 ms) -> drives right fast rotor above stiction floor
        let mut kick = [0.0f32; 480 * 2];
        for i in 0..480 {
            let v = (2.0 * PI * 135.0 * (i as f32) / 48_000.0).sin() * 0.85;
            kick[i * 2] = v;
            kick[i * 2 + 1] = v;
        }
        let (_, r_hit) = erm.process_stereo_chunk(&kick, &cfg);
        assert!(
            r_hit >= ErmMotorProfile::DUALSHOCK4.fast_stiction_floor,
            "kick transient must overcome fast rotor stiction (got {r_hit})"
        );
        // Peak-hold must preserve that kick across a subsequent quiet chunk before HID send
        let _ = erm.process_stereo_chunk(&silence, &cfg);
        let (_, latched_r) = erm.take_latched_rumble();
        assert!(latched_r >= r_hit);

        // 3. After ~350 ms of silence (draining per HID tick), both rotors decay cleanly to exact 0
        let mut final_out = (1u8, 1u8);
        for _ in 0..35 {
            let _ = erm.process_stereo_chunk(&silence, &cfg);
            final_out = erm.take_latched_rumble();
        }
        assert_eq!(final_out, (0, 0));

        // 4. Deep 55 Hz sub-bass hit -> drives left heavy rotor above heavy stiction floor
        let mut sub = [0.0f32; 768 * 2];
        for i in 0..768 {
            let v = (2.0 * PI * 55.0 * (i as f32) / 48_000.0).sin() * 0.90;
            sub[i * 2] = v;
            sub[i * 2 + 1] = v;
        }
        let (l_hit, _) = erm.process_stereo_chunk(&sub, &cfg);
        assert!(
            l_hit >= ErmMotorProfile::DUALSHOCK4.heavy_stiction_floor,
            "sub-bass boom must overcome heavy rotor stiction (got {l_hit})"
        );
    }

    #[test]
    fn usb_4ch_haptics_dc_blocker_prevents_dc_offset_with_harmonic_fold() {
        let mut dsp = BassHapticsDsp::new(48_000.0);
        let cfg = HapticsDspConfig {
            mix_policy: HapticsMixPolicy::MixPreserveNative,
            sub_bass_gain: 1.0,
            kick_gain: 0.5,
            intensity_ceiling: 0.9,
            harmonic_fold: 1.0,
            ..Default::default()
        };
        let mut pcm = [0.0f32; 1024 * 2];
        let mut out = [0.0f32; 1024 * 2];
        let mut dc_sum = 0.0f32;
        for blk in 0..15 {
            for i in 0..1024 {
                let t = (blk * 1024 + i) as f32 / 48_000.0;
                // Asymmetric bass waveform that would otherwise carry DC bias
                let v = (2.0 * PI * 55.0 * t).sin() * 0.7 + 0.15;
                pcm[i * 2] = v;
                pcm[i * 2 + 1] = v;
            }
            dsp.process_stereo_48k_f32(&pcm, &cfg, &mut out);
            if blk >= 8 {
                for i in 0..1024 {
                    dc_sum += out[i * 2];
                }
            }
        }
        let mean_dc = (dc_sum / (7.0 * 1024.0)).abs();
        assert!(mean_dc < 0.05, "USB 4-ch voice-coil DC offset too high: {mean_dc}");
    }
}
