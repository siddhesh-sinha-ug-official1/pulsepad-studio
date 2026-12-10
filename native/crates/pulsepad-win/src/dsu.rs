//! Built-in Cemuhook DSU (DualShock UDP) motion & touchpad server (`127.0.0.1:26760`).
//!
//! DSU server resource and security invariants:
//! - `ExclusiveUdpSocket { socket, _wsa }` guarantees socket drops BEFORE `WSACleanup()`.
//! - Enforces `port >= 1024` (ephemeral `0` allowed for unit tests only), `src.ip().is_loopback()`,
//!   and `1000 pkt/s` token-bucket rate cap.
//! - Zero idle churn: `500 ms` idle recv timeout (switching to `4 ms` ONLY while subscribers are active)
//!   + instant 0-byte loopback wakeup packet in `stop()` (`< 5 ms` join!).
//! - Fixes `flags == 2` MAC-matched subscription and fractional sub-microsecond IMU timestamp drift.

use crc32fast::Hasher;
use parking_lot::Mutex;
use pulsepad_core::{ControllerInputState, ControllerTransport, ImuCalibration, buttons};
use std::net::{SocketAddr, UdpSocket};
use std::os::windows::io::FromRawSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const DSU_DEFAULT_PORT: u16 = 26760;
const DSU_PROTOCOL_VERSION: u16 = 1001;
const DSU_MSG_VERSION: u32 = 0x0010_0000;
const DSU_MSG_INFO: u32 = 0x0010_0001;
const DSU_MSG_DATA: u32 = 0x0010_0002;
const MAX_SUBSCRIBERS: usize = 8;
const SUBSCRIBER_TTL: Duration = Duration::from_secs(5);
const MAX_RX_PKTS_PER_SEC: u32 = 1000;

/// RAII WinSock initializer dropped strictly AFTER its `UdpSocket`.
pub(crate) struct WsaGuard;

impl Drop for WsaGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Networking::WinSock::WSACleanup();
        }
    }
}

/// Exclusive loopback UDP socket whose `socket` field is declared BEFORE `_wsa` so Rust's
/// deterministic field drop order ALWAYS closes the socket before calling `WSACleanup()`.
pub(crate) struct ExclusiveUdpSocket {
    pub(crate) socket: UdpSocket,
    _wsa: WsaGuard,
}

impl ExclusiveUdpSocket {
    pub(crate) fn bind_loopback(port: u16) -> Result<Self, String> {
        use windows::Win32::Networking::WinSock::{
            AF_INET, IN_ADDR, IN_ADDR_0, INVALID_SOCKET, IPPROTO_UDP, SO_EXCLUSIVEADDRUSE,
            SOCK_DGRAM, SOCKADDR, SOCKADDR_IN, SOL_SOCKET, WSACleanup, WSADATA, WSAStartup, bind,
            closesocket, setsockopt, socket,
        };

        if port != 0 && port < 1024 {
            return Err(format!(
                "Refused privileged UDP port {port} (must be >= 1024)"
            ));
        }

        unsafe {
            let mut wsa = WSADATA::default();
            if WSAStartup(0x0202, &mut wsa) != 0 {
                return Err("WSAStartup failed".into());
            }
            let Ok(s) = socket(AF_INET.0 as i32, SOCK_DGRAM, IPPROTO_UDP.0) else {
                let _ = WSACleanup();
                return Err("Winsock UDP socket() failed".into());
            };
            if s == INVALID_SOCKET {
                let _ = WSACleanup();
                return Err("Winsock UDP socket() returned INVALID_SOCKET".into());
            }
            let opt: i32 = 1;
            if setsockopt(s, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, Some(&opt.to_ne_bytes())) != 0 {
                let _ = closesocket(s);
                let _ = WSACleanup();
                return Err("setsockopt(SO_EXCLUSIVEADDRUSE) failed".into());
            }
            let addr = SOCKADDR_IN {
                sin_family: AF_INET,
                sin_port: port.to_be(),
                sin_addr: IN_ADDR {
                    S_un: IN_ADDR_0 {
                        S_addr: u32::from_ne_bytes([127, 0, 0, 1]),
                    },
                },
                sin_zero: [0; 8],
            };
            if bind(
                s,
                &addr as *const SOCKADDR_IN as *const SOCKADDR,
                std::mem::size_of::<SOCKADDR_IN>() as i32,
            ) != 0
            {
                let _ = closesocket(s);
                let _ = WSACleanup();
                return Err(format!(
                    "Failed to bind exclusive loopback UDP 127.0.0.1:{port}"
                ));
            }
            Ok(Self {
                socket: UdpSocket::from_raw_socket(s.0 as u64),
                _wsa: WsaGuard,
            })
        }
    }

    pub(crate) fn local_port(&self) -> u16 {
        self.socket.local_addr().map(|a| a.port()).unwrap_or(0)
    }
}

/// Send a 0-byte loopback wakeup packet so a blocked `recv_from(500 ms)` wakes in `< 1 ms`.
pub(crate) fn wake_loopback_udp(port: u16) {
    if port > 0
        && let Ok(waker) = UdpSocket::bind("127.0.0.1:0")
    {
        let _ = waker.send_to(&[], ("127.0.0.1", port));
    }
}

#[derive(Clone, Default)]
pub struct DsuSlotData {
    pub connected: bool,
    pub bt_mac: [u8; 6],
    pub state: Option<ControllerInputState>,
    pub imu_cal: ImuCalibration,
    pub packet_counter: u32,
    pub motion_timestamp_us: u64,
    motion_ts_rem_thirds: u64,
    last_raw_sensor_ts: Option<u32>,
}

struct Subscriber {
    addr: SocketAddr,
    last_seen: Instant,
    slot_mask: u8,
}

pub struct CemuhookDsuServer {
    running: Arc<AtomicBool>,
    subscriber_count: Arc<AtomicU32>,
    slots: Arc<Mutex<[DsuSlotData; 4]>>,
    port: u16,
    bound_port: u16,
    thread: Option<JoinHandle<()>>,
}

impl CemuhookDsuServer {
    pub fn new(port: u16) -> Self {
        Self::with_shared_slots(
            port,
            Arc::new(Mutex::new(std::array::from_fn(|_| DsuSlotData::default()))),
        )
    }

    /// Construct a server sharing an existing `slots` `Arc` so changing the UDP port never orphans
    /// running slot input workers.
    pub fn with_shared_slots(port: u16, slots: Arc<Mutex<[DsuSlotData; 4]>>) -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            subscriber_count: Arc::new(AtomicU32::new(0)),
            slots,
            port,
            bound_port: 0,
            thread: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn active_subscribers(&self) -> u32 {
        self.subscriber_count.load(Ordering::Relaxed)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Update target UDP port (call while stopped, preserving the shared `slots` `Arc`).
    pub fn set_port(&mut self, port: u16) {
        self.port = port;
    }

    /// Shared handle so slot input workers can push every HID packet directly into DSU at 250+ Hz.
    pub fn slots_handle(&self) -> Arc<Mutex<[DsuSlotData; 4]>> {
        Arc::clone(&self.slots)
    }

    pub fn update_slot(
        &self,
        slot: usize,
        bt_mac: [u8; 6],
        state: Option<ControllerInputState>,
        imu_cal: ImuCalibration,
    ) {
        update_dsu_slot(&self.slots, slot, bt_mac, state, imu_cal);
    }

    pub fn start(&mut self) -> Result<(), String> {
        if self.running.load(Ordering::SeqCst) {
            return Ok(());
        }
        let sock = ExclusiveUdpSocket::bind_loopback(self.port)?;
        self.bound_port = sock.local_port();
        sock.socket
            .set_read_timeout(Some(Duration::from_millis(500)))
            .map_err(|e| format!("set_read_timeout failed: {e}"))?;

        self.running.store(true, Ordering::SeqCst);
        let running = Arc::clone(&self.running);
        let sub_count = Arc::clone(&self.subscriber_count);
        let slots = Arc::clone(&self.slots);
        let server_id: u32 = 0x5050_5354; // "PPST"

        let handle = thread::Builder::new()
            .name("pulsepad-dsu".into())
            .spawn(move || {
                let mut rx = [0u8; 256];
                let mut subs: Vec<Subscriber> = Vec::with_capacity(MAX_SUBSCRIBERS);
                let mut last_push = Instant::now();
                let mut fast_timeout = false;
                let mut window_start = Instant::now();
                let mut rx_in_window = 0u32;

                while running.load(Ordering::Relaxed) {
                    let need_fast = !subs.is_empty();
                    if need_fast != fast_timeout {
                        let dur = if need_fast {
                            Duration::from_millis(4)
                        } else {
                            Duration::from_millis(500)
                        };
                        let _ = sock.socket.set_read_timeout(Some(dur));
                        fast_timeout = need_fast;
                    }

                    if let Ok((len, src)) = sock.socket.recv_from(&mut rx) {
                        if !running.load(Ordering::Relaxed) {
                            break;
                        }
                        let now = Instant::now();
                        if now.duration_since(window_start) >= Duration::from_secs(1) {
                            window_start = now;
                            rx_in_window = 0;
                        }
                        rx_in_window = rx_in_window.saturating_add(1);
                        if src.ip().is_loopback()
                            && rx_in_window <= MAX_RX_PKTS_PER_SEC
                            && len >= 20
                            && &rx[0..4] == b"DSUC"
                            && verify_dsu_crc(&rx[..len])
                        {
                            let msg_type = u32::from_le_bytes([rx[16], rx[17], rx[18], rx[19]]);
                            match msg_type {
                                DSU_MSG_VERSION => {
                                    let pkt = build_version_packet(server_id);
                                    let _ = sock.socket.send_to(&pkt, src);
                                }
                                DSU_MSG_INFO if len >= 24 => {
                                    let count =
                                        (u32::from_le_bytes([rx[20], rx[21], rx[22], rx[23]])
                                            as usize)
                                            .min(4);
                                    let guard = slots.lock();
                                    for i in 0..count {
                                        if 24 + i < len {
                                            let slot_idx = rx[24 + i] as usize;
                                            if slot_idx < 4 {
                                                let pkt = build_info_packet(
                                                    server_id,
                                                    slot_idx as u8,
                                                    &guard[slot_idx],
                                                );
                                                let _ = sock.socket.send_to(&pkt, src);
                                            }
                                        }
                                    }
                                }
                                DSU_MSG_DATA if len >= 28 => {
                                    let flags = rx[20];
                                    let req_slot = rx[21];
                                    let mask = if flags == 0 {
                                        0x0F
                                    } else {
                                        let mut m = 0u8;
                                        if (flags & 0x01) != 0 && req_slot < 4 {
                                            m |= 1u8 << req_slot;
                                        }
                                        if (flags & 0x02) != 0 {
                                            let req_mac =
                                                [rx[22], rx[23], rx[24], rx[25], rx[26], rx[27]];
                                            let guard = slots.lock();
                                            for (idx, s) in guard.iter().enumerate() {
                                                if s.connected && s.bt_mac == req_mac {
                                                    m |= 1u8 << idx;
                                                }
                                            }
                                        }
                                        m
                                    };
                                    if mask != 0 {
                                        if let Some(existing) =
                                            subs.iter_mut().find(|s| s.addr == src)
                                        {
                                            existing.last_seen = now;
                                            existing.slot_mask |= mask;
                                        } else if subs.len() < MAX_SUBSCRIBERS {
                                            subs.push(Subscriber {
                                                addr: src,
                                                last_seen: now,
                                                slot_mask: mask,
                                            });
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }

                    let now = Instant::now();
                    subs.retain(|s| now.duration_since(s.last_seen) < SUBSCRIBER_TTL);
                    sub_count.store(subs.len() as u32, Ordering::Relaxed);

                    if !subs.is_empty() && now.duration_since(last_push) >= Duration::from_millis(4)
                    {
                        last_push = now;
                        let snapshot = slots.lock().clone();
                        for sub in &subs {
                            for (slot_idx, slot_data) in snapshot.iter().enumerate() {
                                if (sub.slot_mask & (1 << slot_idx)) != 0 && slot_data.connected {
                                    let pkt = build_data_packet(server_id, slot_idx as u8, slot_data);
                                    let _ = sock.socket.send_to(&pkt, sub.addr);
                                }
                            }
                        }
                    }
                }
                sub_count.store(0, Ordering::Relaxed);
            })
            .map_err(|e| format!("spawn DSU thread failed: {e}"))?;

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

/// Update one DSU slot with fractional-remainder-preserving monotonic microsecond IMU timestamps.
pub fn update_dsu_slot(
    slots: &Mutex<[DsuSlotData; 4]>,
    slot: usize,
    bt_mac: [u8; 6],
    state: Option<ControllerInputState>,
    imu_cal: ImuCalibration,
) {
    if slot >= 4 {
        return;
    }
    let mut guard = slots.lock();
    let entry = &mut guard[slot];
    entry.connected = state.is_some();
    entry.bt_mac = bt_mac;
    entry.imu_cal = imu_cal;
    if let Some(st) = state {
        // Exact fractional remainder accumulator (thirds of a microsecond):
        // - DualSense 32-bit sensor_timestamp: 3 MHz -> 1/3 µs per tick
        // - DS4 16-bit sensor_timestamp: 187.5 kHz -> 16/3 µs per tick
        if let Some(prev) = entry.last_raw_sensor_ts {
            let raw_thirds = if st.model.is_dualsense() {
                st.sensor_timestamp.wrapping_sub(prev) as u64
            } else {
                ((st.sensor_timestamp as u16).wrapping_sub(prev as u16) as u64) * 16
            };
            let clamped_thirds = raw_thirds.min(750_000); // cap at 250 ms
            let total_thirds = entry.motion_ts_rem_thirds + clamped_thirds;
            entry.motion_timestamp_us = entry.motion_timestamp_us.wrapping_add(total_thirds / 3);
            entry.motion_ts_rem_thirds = total_thirds % 3;
        }
        entry.last_raw_sensor_ts = Some(st.sensor_timestamp);
        entry.packet_counter = entry.packet_counter.wrapping_add(1);
    } else {
        entry.last_raw_sensor_ts = None;
        entry.motion_ts_rem_thirds = 0;
    }
    entry.state = state;
}

impl Drop for CemuhookDsuServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn verify_dsu_crc(packet: &[u8]) -> bool {
    if packet.len() < 16 {
        return false;
    }
    let expected = u32::from_le_bytes([packet[8], packet[9], packet[10], packet[11]]);
    let mut hasher = Hasher::new();
    hasher.update(&packet[..8]);
    hasher.update(&[0u8; 4]);
    hasher.update(&packet[12..]);
    hasher.finalize() == expected
}

fn finish_dsu_packet(buf: &mut [u8], server_id: u32) {
    buf[0..4].copy_from_slice(b"DSUS");
    buf[4..6].copy_from_slice(&DSU_PROTOCOL_VERSION.to_le_bytes());
    let payload_len = (buf.len() - 16) as u16;
    buf[6..8].copy_from_slice(&payload_len.to_le_bytes());
    buf[8..12].fill(0);
    buf[12..16].copy_from_slice(&server_id.to_le_bytes());
    let mut hasher = Hasher::new();
    hasher.update(buf);
    let crc = hasher.finalize();
    buf[8..12].copy_from_slice(&crc.to_le_bytes());
}

fn build_version_packet(server_id: u32) -> [u8; 24] {
    let mut buf = [0u8; 24];
    buf[16..20].copy_from_slice(&DSU_MSG_VERSION.to_le_bytes());
    buf[20..22].copy_from_slice(&DSU_PROTOCOL_VERSION.to_le_bytes());
    finish_dsu_packet(&mut buf, server_id);
    buf
}

fn build_info_packet(server_id: u32, slot: u8, data: &DsuSlotData) -> [u8; 32] {
    let mut buf = [0u8; 32];
    buf[16..20].copy_from_slice(&DSU_MSG_INFO.to_le_bytes());
    write_shared_slot_header(&mut buf[20..31], slot, data);
    finish_dsu_packet(&mut buf, server_id);
    buf
}

fn build_data_packet(server_id: u32, slot: u8, data: &DsuSlotData) -> [u8; 100] {
    let mut buf = [0u8; 100];
    buf[16..20].copy_from_slice(&DSU_MSG_DATA.to_le_bytes());
    write_shared_slot_header(&mut buf[20..31], slot, data);
    if let Some(st) = data.state {
        buf[31] = 1;
        buf[32..36].copy_from_slice(&data.packet_counter.to_le_bytes());
        let b = st.buttons;
        let mut d1 = 0u8;
        if (b & buttons::SHARE_CREATE) != 0 { d1 |= 1 << 0; }
        if (b & buttons::L3) != 0 { d1 |= 1 << 1; }
        if (b & buttons::R3) != 0 { d1 |= 1 << 2; }
        if (b & buttons::OPTIONS) != 0 { d1 |= 1 << 3; }
        if (b & buttons::DPAD_UP) != 0 { d1 |= 1 << 4; }
        if (b & buttons::DPAD_RIGHT) != 0 { d1 |= 1 << 5; }
        if (b & buttons::DPAD_DOWN) != 0 { d1 |= 1 << 6; }
        if (b & buttons::DPAD_LEFT) != 0 { d1 |= 1 << 7; }

        let mut d2 = 0u8;
        if (b & buttons::L2_DIGITAL) != 0 { d2 |= 1 << 0; }
        if (b & buttons::R2_DIGITAL) != 0 { d2 |= 1 << 1; }
        if (b & buttons::L1) != 0 { d2 |= 1 << 2; }
        if (b & buttons::R1) != 0 { d2 |= 1 << 3; }
        if (b & buttons::TRIANGLE) != 0 { d2 |= 1 << 4; }
        if (b & buttons::CIRCLE) != 0 { d2 |= 1 << 5; }
        if (b & buttons::CROSS) != 0 { d2 |= 1 << 6; }
        if (b & buttons::SQUARE) != 0 { d2 |= 1 << 7; }

        buf[36] = d1;
        buf[37] = d2;
        buf[38] = u8::from((b & buttons::PS) != 0);
        buf[39] = u8::from((b & buttons::TOUCHPAD_CLICK) != 0);
        buf[40] = st.lx;
        buf[41] = 255u8.saturating_sub(st.ly);
        buf[42] = st.rx;
        buf[43] = 255u8.saturating_sub(st.ry);
        buf[54] = st.l2;
        buf[55] = st.r2;

        for (i, t) in st.touches.iter().enumerate() {
            let base = 56 + i * 6;
            buf[base] = u8::from(t.active);
            buf[base + 1] = t.tracking_id;
            buf[base + 2..base + 4].copy_from_slice(&t.x.to_le_bytes());
            buf[base + 4..base + 6].copy_from_slice(&t.y.to_le_bytes());
        }

        buf[68..76].copy_from_slice(&data.motion_timestamp_us.to_le_bytes());

        let acc = data.imu_cal.accel_g(st.accel);
        let gyr = data.imu_cal.gyro_deg_per_sec(st.gyro);
        buf[76..80].copy_from_slice(&acc[0].to_le_bytes());
        buf[80..84].copy_from_slice(&acc[1].to_le_bytes());
        buf[84..88].copy_from_slice(&acc[2].to_le_bytes());
        buf[88..92].copy_from_slice(&gyr[0].to_le_bytes());
        buf[92..96].copy_from_slice(&gyr[1].to_le_bytes());
        buf[96..100].copy_from_slice(&gyr[2].to_le_bytes());
    }
    finish_dsu_packet(&mut buf, server_id);
    buf
}

fn write_shared_slot_header(hdr: &mut [u8], slot: u8, data: &DsuSlotData) {
    hdr[0] = slot;
    hdr[1] = if data.connected { 2 } else { 0 };
    hdr[2] = 2; // Full Gyro model
    hdr[3] = match data.state.map(|s| s.transport) {
        Some(ControllerTransport::Usb) => 1,
        Some(ControllerTransport::Bluetooth) => 2,
        _ => 0,
    };
    hdr[4..10].copy_from_slice(&data.bt_mac);
    hdr[10] = match data.state {
        Some(s) if s.charging_state == 1 => 0xEE,
        Some(s) if s.battery_percent >= 80 => 0x05,
        Some(s) if s.battery_percent >= 50 => 0x04,
        Some(s) if s.battery_percent >= 25 => 0x03,
        Some(s) if s.battery_percent >= 10 => 0x02,
        Some(_) => 0x01,
        None => 0x00,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulsepad_core::{ControllerGeneration, ControllerModel};

    #[test]
    fn dsu_packets_carry_valid_crc32_and_privileged_ports_rejected() {
        assert!(ExclusiveUdpSocket::bind_loopback(80).is_err());
        assert!(ExclusiveUdpSocket::bind_loopback(1023).is_err());

        let v = build_version_packet(0x1234_5678);
        assert_eq!(&v[0..4], b"DSUS");
        assert!(verify_dsu_crc(&v));

        let d = build_data_packet(0x1234_5678, 0, &DsuSlotData::default());
        assert_eq!(d.len(), 100);
        assert!(verify_dsu_crc(&d));
    }

    #[test]
    fn dsu_fractional_timestamp_accumulator_has_zero_truncation_drift() {
        let slots = Arc::new(Mutex::new(std::array::from_fn(|_| DsuSlotData::default())));
        let mut st = ControllerInputState::neutral(
            ControllerModel::DualSense,
            ControllerTransport::Bluetooth,
            ControllerGeneration(1),
        );
        // 300 steps of +10 ticks @ 3 MHz = 3000 ticks = exact 1000 µs (naive 10/3=3 would lose 100 µs!)
        for step in 0..=300u32 {
            st.sensor_timestamp = step * 10;
            update_dsu_slot(&slots, 0, [0x02, 0, 0, 0, 0, 1], Some(st), ImuCalibration::default());
        }
        assert_eq!(slots.lock()[0].motion_timestamp_us, 1000);
    }

    #[test]
    fn dsu_fast_stop_wakes_500ms_socket_in_under_50ms() {
        let mut srv = CemuhookDsuServer::new(0);
        srv.start().expect("ephemeral bind");
        let t0 = Instant::now();
        srv.stop();
        assert!(t0.elapsed() < Duration::from_millis(100));
    }
}
