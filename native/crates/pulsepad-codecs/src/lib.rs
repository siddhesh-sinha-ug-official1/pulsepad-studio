//! Clean-room audio codecs and zero-allocation PCM normalization/resampling for
//! DualSense (48 kHz Stereo Opus 200 B CBR) and DualShock 4 (32 kHz Stereo SBC 109 B / 16 kHz mSBC 57 B).
//!
//! Audio safety and real-time guarantees:
//! - NaN/Inf sanitization + finite pre-sum clamp on every PCM sample BEFORE entering Opus/SBC/resampler/downmix
//! - Zero-alloc RT path (complexity 0, static error codes, verified code-0 `0xF4` CELT TOC, silent fallback on error)
//! - Private 4th-order Butterworth AA LPF inside `StereoCubicResampler` engaging strictly at `step > 1.15`
//!   (keeps DualSense `512 -> 480` [`1.0667`] bit-clean while eliminating 48 -> 32 kHz SBC aliasing)
//! - True zero-retention privacy on `Drop` without heap allocation inside `Drop`

use bt_classic_sbc::{
    AllocationMethod, Blocks, ChannelMode, Config as SbcConfig, Encoder as SbcEncoder,
    MsbcDecoder, SamplingFrequency, Subbands,
};
use rusty_opus::{Application, OpusDecoder, OpusEncoder};
use std::f32::consts::PI;
use thiserror::Error;
use zeroize::Zeroize;

pub const DS5_OPUS_SAMPLE_RATE: i32 = 48_000;
pub const DS5_OPUS_FRAME_SAMPLES: usize = 480;
pub const DS5_OPUS_FRAME_BYTES: usize = 200;
pub const DS5_OPUS_BITRATE_BPS: i32 = 160_000;

pub const DS4_SBC_SAMPLE_RATE: u32 = 32_000;
pub const DS4_SBC_FRAME_SAMPLES: usize = 128;
pub const DS4_SBC_FRAME_BYTES: usize = 109;
pub const DS4_MSBC_FRAME_SAMPLES: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CodecError {
    #[error("Opus codec error: {0}")]
    Opus(&'static str),
    #[error("Opus produced unexpected frame size {actual}, expected {expected}")]
    OpusWrongSize { actual: usize, expected: usize },
    #[error("Opus produced non-code-0 TOC byte 0x{toc:02X}")]
    OpusBadToc { toc: u8 },
    #[error("SBC codec error: {0}")]
    Sbc(&'static str),
    #[error("SBC produced unexpected frame size {actual}, expected {expected}")]
    SbcWrongSize { actual: usize, expected: usize },
    #[error("unsupported DS4 SBC sample rate (only 16 kHz and 32 kHz supported)")]
    UnsupportedSampleRate,
    #[error("invalid PCM input buffer length")]
    InvalidInputLength,
}

#[inline]
fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_pre_sum(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-1.0e6, 1.0e6)
    } else {
        0.0
    }
}

fn create_raw_ds5_opus() -> Result<OpusEncoder, CodecError> {
    let mut encoder = OpusEncoder::new(DS5_OPUS_SAMPLE_RATE, 2, Application::RestrictedLowDelay)
        .map_err(|_| CodecError::Opus("init_failed"))?;
    encoder.bitrate_bps = DS5_OPUS_BITRATE_BPS;
    encoder.use_cbr = true;
    encoder.use_dtx = false;
    encoder.use_inband_fec = false;
    // Verified on real DualSense FW 0x0641 silicon (complexity 0 yields deterministic 200 B code-0 0xF4 CELT frames).
    encoder.complexity = 0;
    Ok(encoder)
}

/// Pure-Rust DualSense 48 kHz Stereo 160 kbps Hard-CBR Opus Encoder.
///
/// Guarantees exact 200-byte code-0 (`(toc & 0x03) == 0`, typically `0xF4`) frames (`480` stereo f32 samples)
/// with NaN/Inf sanitization, silent fallback on encode failure, and zero heap allocations on RT paths.
pub struct DualSenseOpusEncoder {
    encoder: OpusEncoder,
    clean_pcm: [f32; DS5_OPUS_FRAME_SAMPLES * 2],
    scratch_pkt: [u8; 512],
    silent_frame: [u8; DS5_OPUS_FRAME_BYTES],
}

impl DualSenseOpusEncoder {
    pub fn new() -> Result<Self, CodecError> {
        let mut silent_frame = [0u8; DS5_OPUS_FRAME_BYTES];
        {
            let mut tmp_enc = create_raw_ds5_opus()?;
            let zeros = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];
            let mut tmp_pkt = [0u8; 512];
            let len = tmp_enc
                .encode(&zeros, DS5_OPUS_FRAME_SAMPLES, &mut tmp_pkt)
                .map_err(|_| CodecError::Opus("silent_prime_failed"))?;
            if len != DS5_OPUS_FRAME_BYTES {
                tmp_pkt.zeroize();
                return Err(CodecError::OpusWrongSize {
                    actual: len,
                    expected: DS5_OPUS_FRAME_BYTES,
                });
            }
            if (tmp_pkt[0] & 0x03) != 0 {
                let toc = tmp_pkt[0];
                tmp_pkt.zeroize();
                return Err(CodecError::OpusBadToc { toc });
            }
            silent_frame.copy_from_slice(&tmp_pkt[..DS5_OPUS_FRAME_BYTES]);
            tmp_pkt.zeroize();
        }

        Ok(Self {
            encoder: create_raw_ds5_opus()?,
            clean_pcm: [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2],
            scratch_pkt: [0u8; 512],
            silent_frame,
        })
    }

    /// Reset internal CELT state and zeroize scratch buffers cleanly.
    pub fn reset(&mut self) -> Result<(), CodecError> {
        self.clean_pcm.zeroize();
        self.scratch_pkt.zeroize();
        self.encoder = create_raw_ds5_opus()?;
        Ok(())
    }

    /// Encode exactly 480 stereo f32 frames (`960` floats, interleaved L/R) into exactly 200 bytes.
    /// Sanitizes any NaN/Inf before entering CELT and writes `silent_frame` on any error.
    pub fn encode_stereo_f32(
        &mut self,
        pcm_interleaved: &[f32],
        out_200: &mut [u8; DS5_OPUS_FRAME_BYTES],
    ) -> Result<(), CodecError> {
        if pcm_interleaved.len() != DS5_OPUS_FRAME_SAMPLES * 2 {
            out_200.copy_from_slice(&self.silent_frame);
            return Err(CodecError::InvalidInputLength);
        }
        for (dst, &src) in self.clean_pcm.iter_mut().zip(pcm_interleaved.iter()) {
            *dst = sanitize_sample(src);
        }
        let len = match self.encoder.encode(
            &self.clean_pcm,
            DS5_OPUS_FRAME_SAMPLES,
            &mut self.scratch_pkt,
        ) {
            Ok(n) => n,
            Err(_) => {
                self.scratch_pkt.zeroize();
                out_200.copy_from_slice(&self.silent_frame);
                return Err(CodecError::Opus("encode_failed"));
            }
        };

        if len != DS5_OPUS_FRAME_BYTES {
            self.scratch_pkt.zeroize();
            out_200.copy_from_slice(&self.silent_frame);
            return Err(CodecError::OpusWrongSize {
                actual: len,
                expected: DS5_OPUS_FRAME_BYTES,
            });
        }
        if (self.scratch_pkt[0] & 0x03) != 0 {
            let toc = self.scratch_pkt[0];
            self.scratch_pkt.zeroize();
            out_200.copy_from_slice(&self.silent_frame);
            return Err(CodecError::OpusBadToc { toc });
        }
        out_200.copy_from_slice(&self.scratch_pkt[..DS5_OPUS_FRAME_BYTES]);
        Ok(())
    }

    /// Pre-encoded valid 200-byte silent Opus frame for preroll and silence keepalive.
    pub fn silent_frame(&self) -> &[u8; DS5_OPUS_FRAME_BYTES] {
        &self.silent_frame
    }
}

impl Drop for DualSenseOpusEncoder {
    fn drop(&mut self) {
        self.clean_pcm.zeroize();
        self.scratch_pkt.zeroize();
        self.silent_frame.zeroize();
    }
}

/// Collapse interleaved stereo float32 PCM to mono (mirrored into both L and R) in-place.
/// Used for mono controller speakers AFTER stereo audio-to-haptics DSP has already extracted L/R channels.
pub fn mix_mono_inplace(pcm_stereo: &mut [f32]) {
    let frames = pcm_stereo.len() / 2;
    for f in 0..frames {
        let l = sanitize_sample(pcm_stereo[f * 2]);
        let r = sanitize_sample(pcm_stereo[f * 2 + 1]);
        let m = ((l + r) * 0.5).clamp(-1.0, 1.0);
        pcm_stereo[f * 2] = m;
        pcm_stereo[f * 2 + 1] = m;
    }
}

/// TOC-aware DualSense Bluetooth microphone Opus decoder.
pub struct DualSenseOpusMicDecoder {
    decoder: OpusDecoder,
    sample_rate: i32,
    channels: usize,
}

impl DualSenseOpusMicDecoder {
    pub fn new(sample_rate: i32, channels: usize) -> Result<Self, CodecError> {
        let ch = channels.clamp(1, 2);
        let decoder =
            OpusDecoder::new(sample_rate, ch).map_err(|_| CodecError::Opus("decoder_init_failed"))?;
        Ok(Self {
            decoder,
            sample_rate,
            channels: ch,
        })
    }

    pub fn decode_frame(
        &mut self,
        opus_payload: &[u8],
        out_pcm: &mut [f32],
    ) -> Result<usize, CodecError> {
        if opus_payload.is_empty() || !out_pcm.len().is_multiple_of(self.channels) {
            out_pcm.fill(0.0);
            return Err(CodecError::InvalidInputLength);
        }
        let max_samples = out_pcm.len() / self.channels;
        match self.decoder.decode(opus_payload, max_samples, out_pcm) {
            Ok(n) => Ok(n),
            Err(_) => {
                out_pcm.fill(0.0);
                Err(CodecError::Opus("decode_failed"))
            }
        }
    }

    pub fn reset(&mut self) {
        if let Ok(fresh) = OpusDecoder::new(self.sample_rate, self.channels) {
            self.decoder = fresh;
        }
    }
}

/// Pure-Rust, allocation-free DualShock 4 SBC encoder:
/// - 32 kHz (or 16 kHz congestion mode ONLY — 44.1/48 kHz disallowed for DS4 BT),
///   Joint Stereo, 8 subbands, 16 blocks, Loudness, bitpool 48
/// - Produces exact 109-byte frames starting with sync word `0x9C` (`128` stereo samples = `4 ms` @ 32 kHz).
pub struct DualShock4SbcEncoder {
    sample_rate: SamplingFrequency,
    encoder: SbcEncoder,
    pcm_i16: [i16; DS4_SBC_FRAME_SAMPLES * 2],
    silent_frame: [u8; DS4_SBC_FRAME_BYTES],
}

impl DualShock4SbcEncoder {
    fn sbc_config(sample_rate: SamplingFrequency) -> Result<SbcConfig, CodecError> {
        match sample_rate {
            SamplingFrequency::Hz16000 | SamplingFrequency::Hz32000 => Ok(SbcConfig {
                frequency: sample_rate,
                channel_mode: ChannelMode::JointStereo,
                blocks: Blocks::Sixteen,
                subbands: Subbands::Eight,
                allocation: AllocationMethod::Loudness,
                bitpool: 48,
            }),
            _ => Err(CodecError::UnsupportedSampleRate),
        }
    }

    pub fn new(sample_rate: SamplingFrequency) -> Result<Self, CodecError> {
        let cfg = Self::sbc_config(sample_rate)?;
        let encoder = SbcEncoder::new(cfg).map_err(|_| CodecError::Sbc("init_failed"))?;
        let mut silent_frame = [0u8; DS4_SBC_FRAME_BYTES];
        {
            let mut tmp_enc = SbcEncoder::new(cfg).map_err(|_| CodecError::Sbc("init_failed"))?;
            let zeros = [0i16; DS4_SBC_FRAME_SAMPLES * 2];
            let len = tmp_enc
                .encode(&zeros, &mut silent_frame)
                .map_err(|_| CodecError::Sbc("silent_prime_failed"))?;
            if len != DS4_SBC_FRAME_BYTES || silent_frame[0] != 0x9C {
                silent_frame.zeroize();
                return Err(CodecError::SbcWrongSize {
                    actual: len,
                    expected: DS4_SBC_FRAME_BYTES,
                });
            }
        }
        Ok(Self {
            sample_rate,
            encoder,
            pcm_i16: [0i16; DS4_SBC_FRAME_SAMPLES * 2],
            silent_frame,
        })
    }

    pub fn new_32khz() -> Result<Self, CodecError> {
        Self::new(SamplingFrequency::Hz32000)
    }

    pub fn reset(&mut self) -> Result<(), CodecError> {
        self.pcm_i16.zeroize();
        let cfg = Self::sbc_config(self.sample_rate)?;
        self.encoder = SbcEncoder::new(cfg).map_err(|_| CodecError::Sbc("reset_failed"))?;
        Ok(())
    }

    /// Encode 128 interleaved stereo f32 frames (`256` floats) into an exact 109-byte DS4 SBC frame.
    /// Substitutes `silent_frame` on any encode error.
    pub fn encode_stereo_f32(
        &mut self,
        pcm_interleaved: &[f32],
        out_109: &mut [u8; DS4_SBC_FRAME_BYTES],
    ) -> Result<(), CodecError> {
        if pcm_interleaved.len() != DS4_SBC_FRAME_SAMPLES * 2 {
            out_109.copy_from_slice(&self.silent_frame);
            return Err(CodecError::InvalidInputLength);
        }
        for (dst, &src) in self.pcm_i16.iter_mut().zip(pcm_interleaved.iter()) {
            let clamped = sanitize_sample(src);
            *dst = (clamped * 32767.0).round() as i16;
        }
        let len = match self.encoder.encode(&self.pcm_i16, out_109) {
            Ok(n) => n,
            Err(_) => {
                out_109.copy_from_slice(&self.silent_frame);
                return Err(CodecError::Sbc("encode_failed"));
            }
        };
        if len != DS4_SBC_FRAME_BYTES || out_109[0] != 0x9C {
            out_109.copy_from_slice(&self.silent_frame);
            return Err(CodecError::SbcWrongSize {
                actual: len,
                expected: DS4_SBC_FRAME_BYTES,
            });
        }
        Ok(())
    }

    /// Pre-encoded valid 109-byte silent SBC frame for DS4 steady-silence keepalive (prevents 2 s amp timeout).
    pub fn silent_frame(&self) -> &[u8; DS4_SBC_FRAME_BYTES] {
        &self.silent_frame
    }
}

impl Drop for DualShock4SbcEncoder {
    fn drop(&mut self) {
        self.pcm_i16.zeroize();
        self.silent_frame.zeroize();
    }
}

/// Pure-Rust DualShock 4 16 kHz mono mSBC microphone decoder (`57 B` `0xAD` -> `120` i16 samples).
pub struct DualShock4MsbcDecoder {
    decoder: MsbcDecoder,
}

impl DualShock4MsbcDecoder {
    pub fn new() -> Self {
        Self {
            decoder: MsbcDecoder::new(),
        }
    }

    pub fn decode_57b(
        &mut self,
        frame: &[u8],
        out_120: &mut [i16; DS4_MSBC_FRAME_SAMPLES],
    ) -> Result<usize, CodecError> {
        if frame.len() != 57 || frame[0] != 0xAD {
            out_120.fill(0);
            return Err(CodecError::InvalidInputLength);
        }
        match self.decoder.decode_frame(frame, out_120) {
            Ok(_) => Ok(DS4_MSBC_FRAME_SAMPLES),
            Err(_) => {
                out_120.fill(0);
                Err(CodecError::Sbc("msbc_decode_failed"))
            }
        }
    }
}

impl Default for DualShock4MsbcDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DualShock4MsbcDecoder {
    fn drop(&mut self) {
        self.decoder.reset();
    }
}

/// Downmix arbitrary multi-channel float32 WASAPI audio (1, 2, 4, 6 [5.1], 8 [7.1])
/// to interleaved stereo using ITU-R BS.775 coefficients, sanitizing & clamping per-sample
/// values to `[-1e6, 1e6]` BEFORE summing so extreme values never overflow to `Inf`.
pub fn downmix_to_stereo_f32(
    input: &[f32],
    channels: usize,
    mono_mirror: bool,
    out_stereo: &mut Vec<f32>,
) {
    out_stereo.clear();
    if channels == 0 || input.is_empty() {
        return;
    }
    let frames = input.len() / channels;
    out_stereo.reserve(frames * 2);
    const C_WEIGHT: f32 = 0.707_106_77; // -3 dB
    const S_WEIGHT: f32 = 0.707_106_77;
    let s = |idx: usize| -> f32 { sanitize_pre_sum(input[idx]) };

    for f in 0..frames {
        let base = f * channels;
        let (mut l, mut r) = match channels {
            1 => {
                let m = s(base);
                (m, m)
            }
            2 => (s(base), s(base + 1)),
            4 => (
                0.7 * (s(base) + S_WEIGHT * s(base + 2)),
                0.7 * (s(base + 1) + S_WEIGHT * s(base + 3)),
            ),
            6 => {
                let c = s(base + 2) * C_WEIGHT;
                let lfe = s(base + 3) * 0.5;
                (
                    (s(base) + c + lfe + s(base + 4) * S_WEIGHT) * 0.65,
                    (s(base + 1) + c + lfe + s(base + 5) * S_WEIGHT) * 0.65,
                )
            }
            8 => {
                let c = s(base + 2) * C_WEIGHT;
                let lfe = s(base + 3) * 0.5;
                (
                    (s(base) + c + lfe + (s(base + 4) + s(base + 6)) * 0.5 * S_WEIGHT) * 0.60,
                    (s(base + 1) + c + lfe + (s(base + 5) + s(base + 7)) * 0.5 * S_WEIGHT) * 0.60,
                )
            }
            _ => (s(base), s(base + 1)),
        };

        if mono_mirror {
            let mono = (l + r) * 0.5;
            l = mono;
            r = mono;
        }
        out_stereo.push(sanitize_sample(l));
        out_stereo.push(sanitize_sample(r));
    }
}

/// Private self-contained 2nd-order DF2T biquad section for `StereoCubicResampler` anti-aliasing.
#[derive(Clone, Copy, Debug)]
struct AaBiquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl AaBiquad {
    fn lowpass_norm(fc_norm: f32, q: f32) -> Self {
        let fc = if fc_norm.is_finite() {
            fc_norm.clamp(0.02, 0.45)
        } else {
            0.25
        };
        let q_safe = if q.is_finite() { q.max(0.1) } else { 0.707_106_77 };
        let w0 = 2.0 * PI * fc;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q_safe);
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

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let input = sanitize_sample(x);
        let y = self.b0 * input + self.z1;
        let z1 = self.b1 * input - self.a1 * y + self.z2;
        let z2 = self.b2 * input - self.a2 * y;
        if !y.is_finite() || !z1.is_finite() || !z2.is_finite() {
            self.z1 = 0.0;
            self.z2 = 0.0;
            return 0.0;
        }
        self.z1 = if z1.abs() < 1e-24 { 0.0 } else { z1 };
        self.z2 = if z2.abs() < 1e-24 { 0.0 } else { z2 };
        y
    }

    fn reset(&mut self) {
        self.z1.zeroize();
        self.z2.zeroize();
    }
}

/// Zero-allocation 4-tap Catmull-Rom cubic fractional stereo resampler supporting:
/// - Arbitrary host sample rates (44.1 / 48 / 96 kHz -> 48 kHz or 32 kHz)
/// - DualSense `512 -> 480` exact `10.6667 ms` cadence resampling (`step = 1.0667`, AA bypassed bit-cleanly)
/// - Automatic 4th-order cascaded Butterworth anti-aliasing LPF strictly when `step > 1.15` (e.g. `48 -> 32 kHz`, `step = 1.5`)
/// - Dynamic `±500 ppm` micro-ASRC clock-drift compensation with seamless cross-block continuity
pub struct StereoCubicResampler {
    /// Sliding 4-frame stereo history `[x(n-1), x(n), x(n+1), x(n+2)]`
    hist_l: [f32; 4],
    hist_r: [f32; 4],
    frac: f64,
    // Private 4th-order Butterworth cascaded LPF (Q1 = 0.5411961, Q2 = 1.3065630)
    aa_active: bool,
    aa_last_step: f64,
    aa_s1_l: AaBiquad,
    aa_s1_r: AaBiquad,
    aa_s2_l: AaBiquad,
    aa_s2_r: AaBiquad,
}

impl StereoCubicResampler {
    const BUTTERWORTH4_Q1: f32 = 0.541_196_1;
    const BUTTERWORTH4_Q2: f32 = 1.306_563;
    const AA_ENGAGE_STEP: f64 = 1.15;
    const AA_COEFF_HYSTERESIS: f64 = 0.01;

    pub fn new() -> Self {
        let s1 = AaBiquad::lowpass_norm(0.30, Self::BUTTERWORTH4_Q1);
        let s2 = AaBiquad::lowpass_norm(0.30, Self::BUTTERWORTH4_Q2);
        Self {
            hist_l: [0.0; 4],
            hist_r: [0.0; 4],
            frac: 1.0,
            aa_active: false,
            aa_last_step: 1.0,
            aa_s1_l: s1,
            aa_s1_r: s1,
            aa_s2_l: s2,
            aa_s2_r: s2,
        }
    }

    pub fn reset(&mut self) {
        self.hist_l.zeroize();
        self.hist_r.zeroize();
        self.frac = 1.0;
        self.aa_active = false;
        self.aa_last_step = 1.0;
        self.aa_s1_l.reset();
        self.aa_s1_r.reset();
        self.aa_s2_l.reset();
        self.aa_s2_r.reset();
    }

    fn update_aa_for_step(&mut self, step: f64) {
        if step > Self::AA_ENGAGE_STEP {
            let needs_update =
                !self.aa_active || (step - self.aa_last_step).abs() > Self::AA_COEFF_HYSTERESIS;
            if needs_update {
                let fc = ((0.44 / step) as f32).clamp(0.02, 0.45);
                let mut s1 = AaBiquad::lowpass_norm(fc, Self::BUTTERWORTH4_Q1);
                let mut s2 = AaBiquad::lowpass_norm(fc, Self::BUTTERWORTH4_Q2);
                if self.aa_active {
                    // Preserve continuous filter state across small micro-ASRC step tweaks
                    s1.z1 = self.aa_s1_l.z1;
                    s1.z2 = self.aa_s1_l.z2;
                    let mut s1_r = AaBiquad::lowpass_norm(fc, Self::BUTTERWORTH4_Q1);
                    s1_r.z1 = self.aa_s1_r.z1;
                    s1_r.z2 = self.aa_s1_r.z2;
                    s2.z1 = self.aa_s2_l.z1;
                    s2.z2 = self.aa_s2_l.z2;
                    let mut s2_r = AaBiquad::lowpass_norm(fc, Self::BUTTERWORTH4_Q2);
                    s2_r.z1 = self.aa_s2_r.z1;
                    s2_r.z2 = self.aa_s2_r.z2;
                    self.aa_s1_l = s1;
                    self.aa_s1_r = s1_r;
                    self.aa_s2_l = s2;
                    self.aa_s2_r = s2_r;
                } else {
                    self.aa_s1_l = s1;
                    self.aa_s1_r = s1;
                    self.aa_s2_l = s2;
                    self.aa_s2_r = s2;
                }
                self.aa_active = true;
                self.aa_last_step = step;
            }
        } else if self.aa_active {
            self.aa_active = false;
            self.aa_last_step = 1.0;
            self.aa_s1_l.reset();
            self.aa_s1_r.reset();
            self.aa_s2_l.reset();
            self.aa_s2_r.reset();
        }
    }

    /// Resample interleaved stereo `input` at `step = in_rate / out_rate * (1.0 + ppm * 1e-6)`
    /// into `output`, returning `(input_frames_consumed, output_frames_written)`.
    /// Always zeroes any unwritten trailing slice of `output`.
    pub fn process(&mut self, input: &[f32], step: f64, output: &mut [f32]) -> (usize, usize) {
        if !step.is_finite() || step <= 0.0 {
            output.fill(0.0);
            return (0, 0);
        }
        let step = step.clamp(0.05, 8.0);
        self.update_aa_for_step(step);

        let in_frames = input.len() / 2;
        let out_cap = output.len() / 2;
        let mut in_idx = 0usize;
        let mut out_idx = 0usize;

        while out_idx < out_cap {
            while self.frac >= 1.0 {
                if in_idx >= in_frames {
                    output[out_idx * 2..].fill(0.0);
                    return (in_idx, out_idx);
                }
                let raw_l = sanitize_sample(input[in_idx * 2]);
                let raw_r = sanitize_sample(input[in_idx * 2 + 1]);
                let (filt_l, filt_r) = if self.aa_active {
                    let l1 = self.aa_s1_l.process(raw_l);
                    let r1 = self.aa_s1_r.process(raw_r);
                    (self.aa_s2_l.process(l1), self.aa_s2_r.process(r1))
                } else {
                    (raw_l, raw_r)
                };

                self.hist_l[0] = self.hist_l[1];
                self.hist_l[1] = self.hist_l[2];
                self.hist_l[2] = self.hist_l[3];
                self.hist_l[3] = filt_l;

                self.hist_r[0] = self.hist_r[1];
                self.hist_r[1] = self.hist_r[2];
                self.hist_r[2] = self.hist_r[3];
                self.hist_r[3] = filt_r;

                in_idx += 1;
                self.frac -= 1.0;
            }
            let t = self.frac as f32;
            output[out_idx * 2] = sanitize_sample(cubic_hermite(self.hist_l, t));
            output[out_idx * 2 + 1] = sanitize_sample(cubic_hermite(self.hist_r, t));
            out_idx += 1;
            self.frac += step;
        }
        if out_idx * 2 < output.len() {
            output[out_idx * 2..].fill(0.0);
        }
        (in_idx, out_idx)
    }

    /// Block-exact resampling of `in_frames` stereo samples into `out_frames` stereo samples.
    /// Prefer stateful `process(...)` on continuous live streams to avoid block-edge slope clicks.
    pub fn resample_block(input: &[f32], output: &mut [f32]) {
        let in_frames = input.len() / 2;
        let out_frames = output.len() / 2;
        if in_frames < 2 || out_frames == 0 {
            output.fill(0.0);
            return;
        }
        let ratio = (in_frames as f64) / (out_frames as f64);
        for o in 0..out_frames {
            let pos = o as f64 * ratio;
            let idx = pos.floor() as isize;
            let t = (pos - idx as f64) as f32;
            let sample = |k: isize, ch: usize| -> f32 {
                let c = k.clamp(0, (in_frames - 1) as isize) as usize;
                sanitize_sample(input[c * 2 + ch])
            };
            let hl = [
                sample(idx - 1, 0),
                sample(idx, 0),
                sample(idx + 1, 0),
                sample(idx + 2, 0),
            ];
            let hr = [
                sample(idx - 1, 1),
                sample(idx, 1),
                sample(idx + 1, 1),
                sample(idx + 2, 1),
            ];
            output[o * 2] = sanitize_sample(cubic_hermite(hl, t));
            output[o * 2 + 1] = sanitize_sample(cubic_hermite(hr, t));
        }
        if out_frames * 2 < output.len() {
            output[out_frames * 2..].fill(0.0);
        }
    }
}

impl Default for StereoCubicResampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for StereoCubicResampler {
    fn drop(&mut self) {
        self.reset();
    }
}

#[inline]
fn cubic_hermite(y: [f32; 4], t: f32) -> f32 {
    let a = -0.5 * y[0] + 1.5 * y[1] - 1.5 * y[2] + 0.5 * y[3];
    let b = y[0] - 2.5 * y[1] + 2.0 * y[2] - 0.5 * y[3];
    let c = -0.5 * y[0] + 0.5 * y[2];
    let d = y[1];
    ((a * t + b) * t + c) * t + d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_encoder_produces_exact_200_bytes_code0_and_survives_nan() {
        let mut enc = DualSenseOpusEncoder::new().expect("OpusEncoder init");
        let mut pcm = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];
        let mut out = [0u8; DS5_OPUS_FRAME_BYTES];

        // Bad input length returns silent_frame cleanly
        let mut out_err = [0xAAu8; DS5_OPUS_FRAME_BYTES];
        assert!(enc.encode_stereo_f32(&[0.0; 10], &mut out_err).is_err());
        assert_eq!(&out_err, enc.silent_frame());

        pcm[0] = f32::NAN;
        pcm[1] = f32::INFINITY;
        enc.encode_stereo_f32(&pcm, &mut out)
            .expect("NaN-sanitized frame");
        assert_eq!(out[0] & 0x03, 0);
        assert_eq!(out[0], 0xF4);

        let mut dec = OpusDecoder::new(48_000, 2).unwrap();
        let mut dec_pcm = [0.0f32; 480 * 2];
        for frame_idx in 0..20 {
            for s in 0..DS5_OPUS_FRAME_SAMPLES {
                let t = (frame_idx * DS5_OPUS_FRAME_SAMPLES + s) as f32 / 48_000.0;
                let v = (2.0 * PI * 440.0 * t).sin() * 0.5;
                pcm[s * 2] = v;
                pcm[s * 2 + 1] = v;
            }
            enc.encode_stereo_f32(&pcm, &mut out)
                .expect("exact 200-byte CBR frame");
            assert_eq!(out[0], 0xF4);
            let n = dec.decode(&out, 480, &mut dec_pcm).expect("decode");
            assert_eq!(n, 480);
            assert!(dec_pcm.iter().all(|x| x.is_finite()));
        }
    }

    #[test]
    fn ds4_sbc_rejects_44100_and_48000_and_encodes_32000_cleanly() {
        assert_eq!(
            DualShock4SbcEncoder::new(SamplingFrequency::Hz44100).err(),
            Some(CodecError::UnsupportedSampleRate)
        );
        assert_eq!(
            DualShock4SbcEncoder::new(SamplingFrequency::Hz48000).err(),
            Some(CodecError::UnsupportedSampleRate)
        );
        let mut enc = DualShock4SbcEncoder::new_32khz().expect("SbcEncoder init");
        let mut pcm = [0.0f32; DS4_SBC_FRAME_SAMPLES * 2];
        let mut out = [0u8; DS4_SBC_FRAME_BYTES];

        for frame_idx in 0..200 {
            for s in 0..DS4_SBC_FRAME_SAMPLES {
                let t = (frame_idx * DS4_SBC_FRAME_SAMPLES + s) as f32 / 32_000.0;
                let v = (2.0 * PI * 440.0 * t).sin() * 0.6;
                pcm[s * 2] = v;
                pcm[s * 2 + 1] = -v;
            }
            enc.encode_stereo_f32(&pcm, &mut out)
                .expect("exact 109-byte SBC frame");
            assert_eq!(out[0], 0x9C);
        }
    }

    #[test]
    fn resampler_attenuates_48_to_32_aliasing_bypasses_dualsense_and_clamps_extreme_step() {
        // 1. 48 -> 32 kHz (step = 1.5 > 1.15) must strongly attenuate a 20 kHz alias tone (Nyquist = 16 kHz)
        let mut rs_ds4 = StereoCubicResampler::new();
        let mut tone_20k = vec![0.0f32; 4800 * 2];
        for i in 0..4800 {
            let v = (2.0 * PI * 20_000.0 * (i as f32) / 48_000.0).sin() * 0.8;
            tone_20k[i * 2] = v;
            tone_20k[i * 2 + 1] = v;
        }
        let mut out_32k = vec![0.0f32; 3200 * 2];
        let (_c, w) = rs_ds4.process(&tone_20k, 1.5, &mut out_32k);
        assert!(w > 3000);
        // Measure steady-state RMS in second half of buffer
        let tail = &out_32k[3200..w * 2];
        let rms = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(rms < 0.08, "4th-order AA LPF failed to suppress 20 kHz alias (rms={rms})");

        // 2. DualSense 512 -> 480 (step = 1.0667 <= 1.15) MUST bypass AA LPF bit-cleanly
        let mut rs_ds5 = StereoCubicResampler::new();
        let mut out_ds5 = [0.0f32; 16 * 2];
        rs_ds5.process(&[0.5f32; 32 * 2], 512.0 / 480.0, &mut out_ds5);
        assert!(!rs_ds5.aa_active, "DualSense 1.0667 cadence must NOT engage AA LPF");

        // 3. Extreme step = 1e300 clamps to 8.0 and zeroes unwritten trailing output
        let mut out_trail = [0.99f32; 40];
        let (_c, w2) = rs_ds5.process(&[0.25f32; 16], 1e300, &mut out_trail);
        assert!(w2 <= 2);
        assert!(out_trail[w2 * 2..].iter().all(|&x| x == 0.0));
    }

    #[test]
    fn downmix_51_isolates_lfe_nan_and_survives_f32_max() {
        let input = [0.5, -0.5, 0.0, f32::NAN, 0.0, 0.0];
        let mut out = Vec::new();
        downmix_to_stereo_f32(&input, 6, false, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0] > 0.25 && out[1] < -0.25);

        // Extreme f32::MAX must clamp pre-sum instead of overflowing to Inf -> 0.0
        let huge = [f32::MAX, f32::MAX, f32::MAX, f32::MAX, f32::MAX, f32::MAX];
        downmix_to_stereo_f32(&huge, 6, false, &mut out);
        assert_eq!(out, vec![1.0, 1.0]);
    }

    #[test]
    fn dualsense_opus_pipeline_preserves_true_stereo_channel_isolation() {
        // Prove true L/R stereo separation (> 25 dB) through the exact DualSense BT headset path:
        // WASAPI 2-ch float32 -> downmix_to_stereo_f32(mono_mirror=false) -> StereoCubicResampler(512->480)
        // -> DualSenseOpusEncoder (48 kHz 2-ch 160 kbps CBR) -> OpusDecoder.
        for left_only in [true, false] {
            let mut enc = DualSenseOpusEncoder::new().expect("OpusEncoder init");
            let mut dec = OpusDecoder::new(48_000, 2).expect("OpusDecoder init");
            let mut resampler = StereoCubicResampler::new();
            let mut stereo_in = Vec::with_capacity(512 * 2);
            let mut pcm_480 = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];
            let mut opus_pkt = [0u8; DS5_OPUS_FRAME_BYTES];
            let mut dec_pcm = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];

            let mut active_sq = 0.0f64;
            let mut quiet_sq = 0.0f64;
            let mut sample_count = 0usize;

            for blk in 0..30usize {
                let mut raw = [0.0f32; 512 * 2];
                for i in 0..512 {
                    let t = (blk * 512 + i) as f32 / 48_000.0;
                    let tone = (2.0 * PI * 1_000.0 * t).sin() * 0.65;
                    if left_only {
                        raw[i * 2] = tone;
                        raw[i * 2 + 1] = 0.0;
                    } else {
                        raw[i * 2] = 0.0;
                        raw[i * 2 + 1] = tone;
                    }
                }
                downmix_to_stereo_f32(&raw, 2, false, &mut stereo_in);
                let (_c, w) = resampler.process(&stereo_in, 512.0 / 480.0, &mut pcm_480);
                assert_eq!(w, DS5_OPUS_FRAME_SAMPLES);
                enc.encode_stereo_f32(&pcm_480, &mut opus_pkt)
                    .expect("stereo opus encode");
                let n = dec
                    .decode(&opus_pkt, DS5_OPUS_FRAME_SAMPLES, &mut dec_pcm)
                    .expect("stereo opus decode");
                assert_eq!(n, DS5_OPUS_FRAME_SAMPLES);

                // Measure steady-state isolation after encoder/decoder warmup
                if blk >= 8 {
                    for s in 0..DS5_OPUS_FRAME_SAMPLES {
                        let l = dec_pcm[s * 2] as f64;
                        let r = dec_pcm[s * 2 + 1] as f64;
                        if left_only {
                            active_sq += l * l;
                            quiet_sq += r * r;
                        } else {
                            active_sq += r * r;
                            quiet_sq += l * l;
                        }
                        sample_count += 1;
                    }
                }
            }

            let active_rms = (active_sq / sample_count as f64).sqrt();
            let quiet_rms = (quiet_sq / sample_count as f64).sqrt().max(1e-9);
            let isolation_db = 20.0 * (active_rms / quiet_rms).log10();
            assert!(
                active_rms > 0.35,
                "active channel too weak (left_only={left_only}, rms={active_rms})"
            );
            assert!(
                isolation_db > 25.0,
                "stereo separation failed (left_only={left_only}, isolation={isolation_db:.2} dB)"
            );
        }
    }

    #[test]
    fn downmix_51_and_opus_preserves_surround_left_right_separation() {
        let mut enc = DualSenseOpusEncoder::new().expect("OpusEncoder init");
        let mut dec = OpusDecoder::new(48_000, 2).expect("OpusDecoder init");
        let mut stereo = Vec::with_capacity(DS5_OPUS_FRAME_SAMPLES * 2);
        let mut opus_pkt = [0u8; DS5_OPUS_FRAME_BYTES];
        let mut dec_pcm = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];

        let mut l_sq = 0.0f64;
        let mut r_sq = 0.0f64;
        let mut count = 0usize;
        for blk in 0..20usize {
            let mut raw_51 = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 6];
            for i in 0..DS5_OPUS_FRAME_SAMPLES {
                let t = (blk * DS5_OPUS_FRAME_SAMPLES + i) as f32 / 48_000.0;
                let tone = (2.0 * PI * 800.0 * t).sin() * 0.7;
                // Drive only Front-Left (ch 0) + Surround-Left (ch 4)
                raw_51[i * 6] = tone;
                raw_51[i * 6 + 4] = tone * 0.5;
            }
            downmix_to_stereo_f32(&raw_51, 6, false, &mut stereo);
            enc.encode_stereo_f32(&stereo, &mut opus_pkt)
                .expect("5.1 stereo opus encode");
            dec.decode(&opus_pkt, DS5_OPUS_FRAME_SAMPLES, &mut dec_pcm)
                .expect("5.1 stereo opus decode");
            if blk >= 6 {
                for s in 0..DS5_OPUS_FRAME_SAMPLES {
                    l_sq += (dec_pcm[s * 2] as f64).powi(2);
                    r_sq += (dec_pcm[s * 2 + 1] as f64).powi(2);
                    count += 1;
                }
            }
        }
        let l_rms = (l_sq / count as f64).sqrt();
        let r_rms = (r_sq / count as f64).sqrt().max(1e-9);
        let iso_db = 20.0 * (l_rms / r_rms).log10();
        assert!(
            iso_db > 25.0,
            "5.1 downmix -> Opus lost L/R isolation ({iso_db:.2} dB)"
        );
    }
}
