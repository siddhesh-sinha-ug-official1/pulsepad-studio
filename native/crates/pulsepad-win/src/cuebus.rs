//! Optional CueBus v1.0 loopback receiver (`127.0.0.1:17421` UDP JSON cue frames).
//!
//! Security & reliability hardened:
//! - OFF by default; strictly loopback `127.0.0.1` (`port >= 1024`) with `SO_EXCLUSIVEADDRUSE`
//!   and RAII `ExclusiveUdpSocket` (`socket` dropped before `WSACleanup()`).
//! - Hard 4 KB payload cap, `1000 pkt/s` rate cap, finite/NaN/Inf rejection, and intensity clamps.
//! - Independent per-field expiry timestamps (`energy_ts` [1500 ms], `blackout_ts` [1500 ms, cleared
//!   immediately on `drop_impact`], `flash_ts` [300 ms]), never hijacking DualSense adaptive triggers.
//! - `500 ms` idle recv timeout + instant 0-byte loopback wakeup in `stop()`.

use crate::dsu::{ExclusiveUdpSocket, wake_loopback_udp};
use parking_lot::Mutex;
use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const CUEBUS_UDP_PORT: u16 = 17421;
const MAX_CUE_FRAME_BYTES: usize = 4096;
const MAX_RX_PKTS_PER_SEC: u32 = 1000;

#[derive(Clone, Copy, Debug, Default)]
pub struct CueBusModulation {
    pub active: bool,
    /// Boost multiplier for voice-coil haptics (`0.0..=1.0`).
    pub drop_boost: f32,
    /// Pre-drop blackout flag (mutes haptics briefly for dramatic drop contrast).
    pub pre_drop_blackout: bool,
    /// Optional lightbar flash RGB override.
    pub flash_rgb: Option<[u8; 3]>,
}

#[derive(Default)]
struct CueStateInner {
    drop_boost: f32,
    energy_ts: Option<Instant>,
    pre_drop_blackout: bool,
    blackout_ts: Option<Instant>,
    flash_rgb: Option<[u8; 3]>,
    flash_ts: Option<Instant>,
}

impl CueStateInner {
    fn snapshot(&self, now: Instant) -> CueBusModulation {
        let energy_alive = self
            .energy_ts
            .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(1500));
        let blackout_alive = self.pre_drop_blackout
            && self
                .blackout_ts
                .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(1500));
        let flash_alive = self
            .flash_ts
            .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(300));

        let active = energy_alive || blackout_alive || flash_alive;
        CueBusModulation {
            active,
            drop_boost: if energy_alive { self.drop_boost } else { 0.0 },
            pre_drop_blackout: blackout_alive,
            flash_rgb: if flash_alive { self.flash_rgb } else { None },
        }
    }

    fn apply_cue(&mut self, msg: &RawCueMessage, now: Instant) {
        match msg.r#type.as_str() {
            "stem_energy" => {
                self.drop_boost =
                    (sanitize_f32(msg.sub_20_80) * 0.65 + sanitize_f32(msg.kick_80_200) * 0.35)
                        .clamp(0.0, 1.0);
                self.energy_ts = Some(now);
            }
            "trigger_event" => match msg.event.as_str() {
                "pre_drop_blackout" => {
                    self.pre_drop_blackout = true;
                    self.blackout_ts = Some(now);
                }
                "drop_impact" => {
                    self.pre_drop_blackout = false;
                    self.blackout_ts = None;
                    self.drop_boost = 1.0;
                    self.energy_ts = Some(now);
                    self.flash_rgb = Some([255, 45, 110]);
                    self.flash_ts = Some(now);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[derive(Deserialize)]
struct RawCueMessage {
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    sub_20_80: f32,
    #[serde(default)]
    kick_80_200: f32,
    #[serde(default)]
    event: String,
}

/// Cheap cloneable handle for slot output workers to read live CueBus modulation
/// with zero lock overhead when CueBus is stopped.
#[derive(Clone)]
pub struct CueBusReader {
    running: Arc<AtomicBool>,
    latest: Arc<Mutex<CueStateInner>>,
}

impl CueBusReader {
    pub fn current_modulation(&self) -> CueBusModulation {
        if !self.running.load(Ordering::Relaxed) {
            return CueBusModulation::default();
        }
        self.latest.lock().snapshot(Instant::now())
    }
}

pub struct CueBusReceiver {
    running: Arc<AtomicBool>,
    latest: Arc<Mutex<CueStateInner>>,
    bound_port: u16,
    thread: Option<JoinHandle<()>>,
}

impl CueBusReceiver {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            latest: Arc::new(Mutex::new(CueStateInner::default())),
            bound_port: 0,
            thread: None,
        }
    }

    pub fn reader(&self) -> CueBusReader {
        CueBusReader {
            running: Arc::clone(&self.running),
            latest: Arc::clone(&self.latest),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// Returns current sanitized modulation with independent per-field expiry.
    pub fn current_modulation(&self) -> CueBusModulation {
        if !self.running.load(Ordering::Relaxed) {
            return CueBusModulation::default();
        }
        self.latest.lock().snapshot(Instant::now())
    }

    pub fn start(&mut self, port: u16) -> Result<(), String> {
        if self.running.load(Ordering::SeqCst) {
            return Ok(());
        }
        let sock = ExclusiveUdpSocket::bind_loopback(port)?;
        self.bound_port = sock.local_port();
        sock.socket
            .set_read_timeout(Some(Duration::from_millis(500)))
            .map_err(|e| format!("CueBus timeout error: {e}"))?;

        self.running.store(true, Ordering::SeqCst);
        let running = Arc::clone(&self.running);
        let latest = Arc::clone(&self.latest);

        let handle = thread::Builder::new()
            .name("pulsepad-cuebus".into())
            .spawn(move || {
                let mut buf = [0u8; MAX_CUE_FRAME_BYTES];
                let mut window_start = Instant::now();
                let mut rx_in_window = 0u32;

                while running.load(Ordering::Relaxed) {
                    if let Ok((len, src)) = sock.socket.recv_from(&mut buf) {
                        if !running.load(Ordering::Relaxed) {
                            break;
                        }
                        let now = Instant::now();
                        if now.duration_since(window_start) >= Duration::from_secs(1) {
                            window_start = now;
                            rx_in_window = 0;
                        }
                        rx_in_window = rx_in_window.saturating_add(1);
                        if !src.ip().is_loopback()
                            || rx_in_window > MAX_RX_PKTS_PER_SEC
                            || len == 0
                            || len > MAX_CUE_FRAME_BYTES
                        {
                            continue;
                        }
                        if let Ok(msg) = serde_json::from_slice::<RawCueMessage>(&buf[..len]) {
                            latest.lock().apply_cue(&msg, now);
                        }
                    }
                }
            })
            .map_err(|e| format!("CueBus thread spawn failed: {e}"))?;

        self.thread = Some(handle);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if self.bound_port > 0 {
            wake_loopback_udp(self.bound_port);
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        self.bound_port = 0;
    }
}

impl Default for CueBusReceiver {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CueBusReceiver {
    fn drop(&mut self) {
        self.stop();
    }
}

fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuebus_sanitizes_nan_and_expires_fields_independently() {
        let mut st = CueStateInner::default();
        let t0 = Instant::now();

        st.apply_cue(
            &RawCueMessage {
                r#type: "stem_energy".into(),
                sub_20_80: f32::NAN,
                kick_80_200: f32::INFINITY,
                event: String::new(),
            },
            t0,
        );
        let m0 = st.snapshot(t0);
        assert!(m0.drop_boost.is_finite() && m0.drop_boost == 0.0);

        // Pre-drop blackout cleared immediately by drop_impact; flash expires after 300 ms while boost remains!
        st.apply_cue(
            &RawCueMessage {
                r#type: "trigger_event".into(),
                sub_20_80: 0.0,
                kick_80_200: 0.0,
                event: "pre_drop_blackout".into(),
            },
            t0,
        );
        assert!(st.snapshot(t0).pre_drop_blackout);

        st.apply_cue(
            &RawCueMessage {
                r#type: "trigger_event".into(),
                sub_20_80: 0.0,
                kick_80_200: 0.0,
                event: "drop_impact".into(),
            },
            t0,
        );
        let m1 = st.snapshot(t0);
        assert!(!m1.pre_drop_blackout);
        assert_eq!(m1.drop_boost, 1.0);
        assert!(m1.flash_rgb.is_some());

        let m_after_400ms = st.snapshot(t0 + Duration::from_millis(400));
        assert!(m_after_400ms.flash_rgb.is_none());
        assert_eq!(m_after_400ms.drop_boost, 1.0);

        let m_after_2s = st.snapshot(t0 + Duration::from_secs(2));
        assert!(!m_after_2s.active);
    }
}
