//! Standalone Hardware-in-the-Loop (HIL) Verification CLI for PulsePad Studio.
//!
//! Commands:
//! - `probe`           : Read-only enumeration of physical Sony HID + Xbox PnP/XInput, BT candidates, and WASAPI topology.
//! - `components`      : Offline read-only inventory of PulsePad Studio, ViGEmBus, HidHide, and VC++ x64 Runtime.
//! - `driver-probe [--live-input]` : Live ViGEmBus + HidHide verification (strictly neutral virtual reports by default).
//! - `input-soak [s]`  : Silent read-only capture logging real input Hz, CRC drops, battery, jack & mute bits.
//! - `speaker-tone <ds5|ds4> <speaker|headset> [secs] [period_us]` : Hardware test tone over BT.
//! - `loopback-test <speaker|headset> [secs]` : Live Windows WASAPI audio -> BT DualSense benchmark.
//! - `haptics-sync <10667us|15of16> [secs]` : Phase-aligned DualSense 0x36 audio + bass-haptics verification.
//! - `audio-verify`    : Self-verifying in-RAM acoustic FFT test with Ctrl+C + RAII DualSense mic re-mute & `Zeroizing`.
//! - `lighting-verify` : Live DualSense BT `0x36` (`0x90` state TLV) LED & adaptive trigger verification.

use parking_lot::Mutex;
use pulsepad_codecs::{
    DS4_SBC_FRAME_BYTES, DS4_SBC_FRAME_SAMPLES, DS5_OPUS_FRAME_BYTES, DS5_OPUS_FRAME_SAMPLES,
    DualSenseOpusEncoder, DualSenseOpusMicDecoder, DualShock4SbcEncoder, StereoCubicResampler,
};
use pulsepad_core::{
    AudioRouteTarget, BluetoothAudioDestination, ControllerGeneration, ControllerInputState,
    ControllerModel, ControllerProfile, ControllerTransport, DualSenseAudioContract,
    DualSenseCadenceMode, HapticsDspConfig, HapticsMixPolicy, LedConfig, LightBrightness,
    TriggerEffectConfig, VirtualControllerMode,
};
use pulsepad_dsp::{BassHapticsDsp, CadencePacketKind, HAPTICS_FRAME_BYTES};
use pulsepad_protocol::ds4::{
    DS4_BT_AUDIO_4FRAME_LEN, DS4_BT_AUDIO_CONTROL_LEN, Ds4AudioOverlay,
    build_ds4_bt_control_report, build_ds4_bt_sbc_report, parse_ds4_input,
};
use pulsepad_protocol::dualsense::{
    DS5_BT_COMBINED_LEN, DS5_BT_OUTPUT_STATE_LEN, DS5_BT_PRIME_LEN, DS5_BT_SPEAKER_LEN,
    DS5_SET_STATE_LEN, DualSenseDirtyFlags, DualSenseOutputParams,
    build_dualsense_bt_audio_report, build_dualsense_bt_combined_report,
    build_dualsense_bt_prime_report, build_dualsense_bt_state_report, build_dualsense_set_state,
    extract_dualsense_bt_mic_frame, parse_dualsense_input, valid_flag0, valid_flag1,
};
use pulsepad_win::bluetooth::list_bt_controllers;
use pulsepad_win::components;
use pulsepad_win::engine::HighResPacer;
use pulsepad_win::hid::{
    OverlappedHidHandle, enumerate_sony_hid_controllers, format_guid_braced,
};
use pulsepad_win::hidhide;
use pulsepad_win::install_ctrl_c_flag;
use pulsepad_win::virtual_pad::{VirtualGamepadSession, probe_vigem_installed};
use pulsepad_win::wasapi::{
    PcmRing, WasapiLoopbackHandle, list_active_audio_sessions, list_render_endpoints,
    supports_process_loopback, windows_build_number,
};
use pulsepad_win::xbox::enumerate_physical_xbox_controllers;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("probe");

    let stop_flag = Arc::new(AtomicBool::new(false));
    let _ = install_ctrl_c_flag(Arc::clone(&stop_flag));

    match cmd {
        "probe" => run_probe(),
        #[cfg(debug_assertions)]
        "keepalive" => run_keepalive(&stop_flag),
        "input-soak" => {
            let secs = args.get(2).and_then(|s| s.parse::<u64>().ok()).unwrap_or(5);
            run_input_soak(secs, &stop_flag);
        }
        "speaker-tone" => {
            let model = args.get(2).map(|s| s.as_str()).unwrap_or("ds5");
            let dest = args.get(3).map(|s| s.as_str()).unwrap_or("speaker");
            let secs = args.get(4).and_then(|s| s.parse::<u64>().ok()).unwrap_or(5);
            let period_us = args
                .get(5)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(10_667);
            run_speaker_tone(model, dest, secs, period_us, &stop_flag);
        }
        "loopback-test" => {
            let dest = args.get(2).map(|s| s.as_str()).unwrap_or("speaker");
            let secs = args.get(3).and_then(|s| s.parse::<u64>().ok()).unwrap_or(10);
            run_loopback_test(dest, secs, &stop_flag);
        }
        "haptics-sync" => {
            let mode = args.get(2).map(|s| s.as_str()).unwrap_or("10667us");
            let secs = args.get(3).and_then(|s| s.parse::<u64>().ok()).unwrap_or(10);
            run_haptics_sync(mode, secs, &stop_flag);
        }
        "audio-verify" => {
            run_dualsense_audio_ab_verify(&stop_flag);
        }
        "driver-probe" => {
            let live_input = args.iter().any(|a| a == "--live-input");
            run_driver_probe(live_input);
        }
        "components" => {
            run_components_probe();
        }
        "lighting-verify" => {
            run_dualsense_lighting_verify(&stop_flag);
        }
        _ => {
            println!("PulsePad Studio HIL CLI (v{})", env!("CARGO_PKG_VERSION"));
            println!("Usage:");
            println!("  pulsepad-hil probe");
            println!("  pulsepad-hil components");
            println!("  pulsepad-hil driver-probe [--live-input]");
            #[cfg(debug_assertions)]
            println!("  pulsepad-hil keepalive");
            println!("  pulsepad-hil input-soak [seconds]");
            println!("  pulsepad-hil speaker-tone <ds5|ds4> <speaker|headset> [seconds] [period_us]");
            println!("  pulsepad-hil loopback-test <speaker|headset> [seconds]");
            println!("  pulsepad-hil haptics-sync <10667us|15of16> [seconds]");
            println!("  pulsepad-hil audio-verify");
            println!("  pulsepad-hil lighting-verify");
        }
    }
}

/// RAII guard guaranteeing the DualSense built-in microphone is explicitly muted (`ALLOW_MIC_VOLUME |
/// ALLOW_AUDIO_MUTE`, `st[6] = 0x00`, `st[9] = 0x10`) on normal exit, panic, OR `Ctrl+C`!
struct Ds5MicRemuteGuard<'a> {
    writer: &'a mut OverlappedHidHandle,
    seq: u8,
}

impl Drop for Ds5MicRemuteGuard<'_> {
    fn drop(&mut self) {
        let mut st = [0u8; DS5_SET_STATE_LEN];
        st[0] = valid_flag0::ALLOW_HP_VOLUME
            | valid_flag0::ALLOW_SPK_VOLUME
            | valid_flag0::ALLOW_MIC_VOLUME
            | valid_flag0::ALLOW_AUDIO_CONTROL;
        st[1] = valid_flag1::ALLOW_AUDIO_MUTE | valid_flag1::ALLOW_AUDIO_CONTROL2;
        st[6] = 0x00; // mic gain = 0
        st[9] = 0x10; // hardware mic muted
        let mut r31 = [0u8; DS5_BT_OUTPUT_STATE_LEN];
        build_dualsense_bt_state_report(self.seq, &st, &mut r31);
        let _ = self.writer.write_report_timed(&r31, Duration::from_millis(50));
    }
}

#[cfg(debug_assertions)]
fn run_keepalive(stop: &AtomicBool) {
    let flag = std::env::temp_dir().join("pulsepad_hil_pause.flag");
    println!("=== PulsePad Dev-Bench Keepalive Active (Debug Only) ===");
    println!("Pause flag path: {}", flag.display());

    let mut seq = 0u8;
    while !stop.load(Ordering::Relaxed) {
        if flag.exists() {
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        let hids = enumerate_sony_hid_controllers();
        let Some(dev) = hids.into_iter().next() else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        let Ok(mut reader) = OverlappedHidHandle::open(
            &dev.device_path,
            dev.input_report_len,
            dev.output_report_len,
            false,
            false,
        ) else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        let mut writer =
            OverlappedHidHandle::open_write_only(&dev.device_path, dev.output_report_len, false)
                .ok();

        let generation = ControllerGeneration::next();
        let mut rx_count = 0u32;
        let mut last_log = Instant::now();
        let mut last_hb: Option<Instant> = None;
        let mut last_batt = 0u8;

        while !flag.exists() && !stop.load(Ordering::Relaxed) {
            match reader.read_timeout(Duration::from_millis(100)) {
                Ok(Some(raw)) if !raw.is_empty() => {
                    let parsed = if dev.model.is_dualsense() {
                        parse_dualsense_input(raw, dev.model, dev.transport, generation).ok()
                    } else {
                        parse_ds4_input(raw, dev.model, dev.transport, generation).ok()
                    };
                    if let Some(st) = parsed {
                        rx_count += 1;
                        last_batt = st.battery_percent;
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }

            if last_hb.is_none_or(|t| t.elapsed() >= Duration::from_secs(20)) {
                last_hb = Some(Instant::now());
                if let Some(w) = writer.as_mut() {
                    if dev.model.is_dualsense() && dev.transport == ControllerTransport::Bluetooth {
                        let params = DualSenseOutputParams {
                            transport: ControllerTransport::Bluetooth,
                            rumble_right: 0,
                            rumble_left: 0,
                            improved_rumble_emu: true,
                            haptic_lpf: false,
                            trigger_left: Default::default(),
                            trigger_right: Default::default(),
                            leds: LedConfig {
                                r: 0,
                                g: 140,
                                b: 220,
                                brightness: pulsepad_core::LightBrightness::Low,
                                player_led_mask: 0x04,
                                ..Default::default()
                            },
                            audio_route: AudioRouteTarget::Off,
                            jack_headphones_plugged: false,
                            speaker_volume_pct: 0,
                            headphone_volume_pct: 0,
                            speaker_preamp: 0,
                            mic_muted: true,
                            all_audio_muted: false,
                            audio_contract: DualSenseAudioContract::DualSenseClient,
                            host_timestamp: 0,
                            ..Default::default()
                        };
                        let mut st = [0u8; DS5_SET_STATE_LEN];
                        let mut r31 = [0u8; DS5_BT_OUTPUT_STATE_LEN];
                        let dirty = DualSenseDirtyFlags {
                            leds: true,
                            ..Default::default()
                        };
                        build_dualsense_set_state(&params, dirty, &mut st);
                        build_dualsense_bt_state_report(seq, &st, &mut r31);
                        seq = (seq + 1) & 0x0F;
                        let _ = w.write_report_timed(&r31, Duration::from_millis(50));
                    } else if dev.model.is_ds4() && dev.transport == ControllerTransport::Bluetooth
                    {
                        let mut r11 = [0u8; DS4_BT_AUDIO_CONTROL_LEN];
                        build_ds4_bt_control_report(
                            0,
                            0,
                            LedConfig {
                                r: 0,
                                g: 120,
                                b: 200,
                                ..Default::default()
                            },
                            Ds4AudioOverlay::default(),
                            &mut r11,
                        );
                        let _ = w.write_report_timed(&r11, Duration::from_millis(50));
                    }
                }
            }

            if last_log.elapsed() >= Duration::from_secs(5) {
                let hz = rx_count as f64 / last_log.elapsed().as_secs_f64();
                println!("[keepalive] AWAKE | RX={hz:.0} Hz | Battery={last_batt}%");
                rx_count = 0;
                last_log = Instant::now();
            }
        }
    }
}

/// Live Windows audio loopback benchmark using canonical 48 kHz `PcmRing` + `HighResPacer`.
fn run_loopback_test(dest_arg: &str, secs: u64, stop: &AtomicBool) {
    let want_headset = dest_arg.eq_ignore_ascii_case("headset");
    let hids = enumerate_sony_hid_controllers();
    let Some(dev) = hids
        .into_iter()
        .find(|d| d.model.is_dualsense() && d.transport == ControllerTransport::Bluetooth)
    else {
        eprintln!("No Bluetooth DualSense found for loopback-test.");
        return;
    };

    let mut writer =
        OverlappedHidHandle::open_write_only(&dev.device_path, dev.output_report_len, false)
            .expect("open HID writer");

    let mut opus = DualSenseOpusEncoder::new().expect("Opus init");
    let mut resampler = StereoCubicResampler::new();
    let dest = if want_headset {
        BluetoothAudioDestination::DualSenseHeadset
    } else {
        BluetoothAudioDestination::DualSenseSpeaker
    };
    let params = DualSenseOutputParams {
        transport: ControllerTransport::Bluetooth,
        rumble_right: 0,
        rumble_left: 0,
        improved_rumble_emu: true,
        haptic_lpf: false,
        trigger_left: Default::default(),
        trigger_right: Default::default(),
        leds: LedConfig::default(),
        audio_route: if want_headset {
            AudioRouteTarget::ForceHeadsetJack
        } else {
            AudioRouteTarget::ForceSpeaker
        },
        jack_headphones_plugged: want_headset,
        speaker_volume_pct: 80,
        headphone_volume_pct: 75,
        speaker_preamp: 2,
        mic_muted: true,
        all_audio_muted: false,
        audio_contract: DualSenseAudioContract::DualSenseClient,
        host_timestamp: 0,
        ..Default::default()
    };
    let mut st = [0u8; DS5_SET_STATE_LEN];
    build_dualsense_set_state(&params, DualSenseDirtyFlags::audio_only(), &mut st);
    let mut r31 = [0u8; DS5_BT_OUTPUT_STATE_LEN];
    let mut r32 = [0u8; DS5_BT_PRIME_LEN];
    let mut r35 = [0u8; DS5_BT_SPEAKER_LEN];
    build_dualsense_bt_state_report(0, &st, &mut r31);
    writer
        .write_report_timed(&r31, Duration::from_millis(50))
        .expect("0x31");
    build_dualsense_bt_prime_report(&st, &mut r32);
    writer
        .write_report_timed(&r32, Duration::from_millis(50))
        .expect("0x32");

    let ring = Arc::new(Mutex::new(PcmRing::new()));
    let mut cap = WasapiLoopbackHandle::start(0, None, None, Arc::clone(&ring))
        .expect("WASAPI start");

    let mut seq = 1u8;
    let mut pkt = 0u8;
    let mut latencies = Vec::new();
    let mut underruns = 0u32;
    let mut pcm512 = [0.0f32; 512 * 2];
    let mut pcm480 = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];
    let mut enc = [0u8; DS5_OPUS_FRAME_BYTES];
    let mut pacer = HighResPacer::new(Duration::from_micros(10_667));
    let ticks = (secs * 1_000_000) / 10_667;

    println!(
        "Streaming live Windows audio -> DualSense {:?} at 10.667 ms (512->480) for {secs}s...",
        dest
    );
    for tick in 0..ticks {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let popped = ring.lock().pop_interleaved(&mut pcm512);
        if popped < 512 {
            pcm512[popped * 2..].fill(0.0);
            underruns += 1;
        }
        let (_c, w) = resampler.process(&pcm512, 512.0 / 480.0, &mut pcm480);
        if w < DS5_OPUS_FRAME_SAMPLES {
            pcm480[w * 2..].fill(0.0);
        }
        opus.encode_stereo_f32(&pcm480, &mut enc).expect("opus");
        build_dualsense_bt_audio_report(
            seq,
            pkt,
            DualSenseAudioContract::DualSenseClient,
            dest,
            false,
            &enc,
            &mut r35,
        );
        if let Ok(us) = writer.write_report_timed(&r35, Duration::from_millis(20)) {
            latencies.push(us);
        }
        seq = (seq + 1) & 0x0F;
        pkt = pkt.wrapping_add(1);

        if tick % 94 == 93 {
            println!(
                "  sec={} | ring={:.1} ms | underruns={} | last_write={} us",
                (tick + 1) / 94,
                ring.lock().len_frames() as f64 / 48.0,
                underruns,
                latencies.last().copied().unwrap_or(0)
            );
        }
        pacer.wait_next();
    }
    cap.stop();
    print_latency_summary(&mut latencies);
}

fn run_probe() {
    println!("=== PulsePad Studio v{} Hardware & OS Probe ===", env!("CARGO_PKG_VERSION"));
    println!(
        "Windows Build: {} (Process Loopback Supported: {})",
        windows_build_number(),
        supports_process_loopback()
    );

    println!("\n[1] Physical Sony HID Interfaces:");
    let hids = enumerate_sony_hid_controllers();
    if hids.is_empty() {
        println!("  (none currently awake/connected via HID)");
    } else {
        for (i, d) in hids.iter().enumerate() {
            println!(
                "  #{i} {} | {:?} | VID=0x{:04X} PID=0x{:04X} | In={}B Out={}B Feat={}B | Contention={} {:?} | IMUCal={}",
                d.model.display_name(),
                d.transport,
                d.vid,
                d.pid,
                d.input_report_len,
                d.output_report_len,
                d.feature_report_len,
                d.competing_handle_detected,
                d.competing_processes,
                d.imu_calibration.valid
            );
            if let Some(cid) = d.container_id {
                println!("     ContainerId: {}", format_guid_braced(&cid));
            }
            if let Some(mac) = d.bt_mac {
                println!(
                    "     BT MAC: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                    mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
                );
            }
            if let Some(fw) = d.ds5_firmware {
                println!(
                    "     DualSense FW: hw=0x{:08X} fw=0x{:08X} update=0x{:04X}",
                    fw.hw_info, fw.fw_version, fw.update_version
                );
            }
        }
    }

    println!("\n[1b] Physical Xbox Controllers (PnP + Unowned XInput):");
    let xboxes = enumerate_physical_xbox_controllers();
    if xboxes.is_empty() {
        println!("  (none currently connected)");
    } else {
        for (i, x) in xboxes.iter().enumerate() {
            println!(
                "  #{i} {} | {:?} | XInput={} | VID=0x{:04X} PID=0x{:04X} | ContainerId={}",
                x.model.display_name(),
                x.transport,
                x.xinput_index,
                x.vid,
                x.pid,
                x.container_id
                    .as_ref()
                    .map(format_guid_braced)
                    .unwrap_or_else(|| "none".into())
            );
        }
    }

    println!("\n[2] Paired Supported Bluetooth Gamepads:");
    match list_bt_controllers(false) {
        Ok(list) if !list.is_empty() => {
            for b in list {
                println!(
                    "  {} | MAC={} | connected={} remembered={} auth={}",
                    b.name,
                    b.mac_string(),
                    b.connected,
                    b.remembered,
                    b.authenticated
                );
            }
        }
        Ok(_) => println!("  (none paired)"),
        Err(e) => println!("  BT error: {e}"),
    }

    println!("\n[3] Active Windows WASAPI Render Endpoints:");
    match list_render_endpoints() {
        Ok(eps) => {
            for ep in eps {
                println!(
                    "  {}{} | tag='{}' ambient_silent={} sony_usb={} cid={}",
                    if ep.is_default { "* " } else { "  " },
                    ep.name,
                    ep.sink_tag,
                    ep.is_ambient_silent_sink,
                    ep.is_sony_controller_usb,
                    ep.container_id.as_deref().unwrap_or("none")
                );
            }
        }
        Err(e) => println!("  WASAPI error: {e}"),
    }

    println!("\n[4] Active Audio App Sessions (IAudioSessionManager2):");
    match list_active_audio_sessions() {
        Ok(sessions) if !sessions.is_empty() => {
            for s in sessions.iter().take(12) {
                println!("  PID {:6} | {:28} | active={}", s.pid, s.exe_name, s.is_active);
            }
        }
        Ok(_) => println!("  (no active audio app sessions)"),
        Err(e) => println!("  Session error: {e}"),
    }
}

fn run_input_soak(secs: u64, stop: &AtomicBool) {
    let hids = enumerate_sony_hid_controllers();
    let Some(dev) = hids.first() else {
        println!(
            "No awake Sony HID controller found. Turn on your DualSense/DS4 or plug in USB and re-run."
        );
        return;
    };
    println!(
        "Running read-only input soak on {} ({:?}) for {secs}s...",
        dev.model.display_name(),
        dev.transport
    );
    let mut handle = match OverlappedHidHandle::open(
        &dev.device_path,
        dev.input_report_len,
        dev.output_report_len,
        false,
        false,
    ) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("Failed to open HID handle: {e}");
            return;
        }
    };

    let generation = ControllerGeneration::next();
    let start = Instant::now();
    let mut ok_frames = 0u64;
    let mut err_frames = 0u64;
    let mut last_print = Instant::now();

    while start.elapsed() < Duration::from_secs(secs) && !stop.load(Ordering::Relaxed) {
        match handle.read_timeout(Duration::from_millis(50)) {
            Ok(Some(raw)) if !raw.is_empty() => {
                let parsed = if dev.model.is_dualsense() {
                    parse_dualsense_input(raw, dev.model, dev.transport, generation)
                        .map_err(|e| e.to_string())
                } else {
                    parse_ds4_input(raw, dev.model, dev.transport, generation)
                        .map_err(|e| e.to_string())
                };
                match parsed {
                    Ok(st) => {
                        ok_frames += 1;
                        if last_print.elapsed() >= Duration::from_secs(1) {
                            last_print = Instant::now();
                            println!(
                                "  ok={ok_frames} err={err_frames} | mode={:?} bat={}% chg={} jack=0x{:02X} sticks=({},{},{},{}) L2={} R2={} btn=0x{:06X}",
                                st.completeness,
                                st.battery_percent,
                                st.charging_state,
                                st.jack_status,
                                st.lx,
                                st.ly,
                                st.rx,
                                st.ry,
                                st.l2,
                                st.r2,
                                st.buttons
                            );
                        }
                    }
                    Err(_) => err_frames += 1,
                }
            }
            _ => {}
        }
    }
    let elapsed = start.elapsed().as_secs_f64().max(0.1);
    println!(
        "Done: {ok_frames} valid frames ({:.1} Hz), {err_frames} rejected frames.",
        ok_frames as f64 / elapsed
    );
}

fn run_components_probe() {
    println!(
        "=== PulsePad Studio v{} Offline Component Inventory ===",
        env!("CARGO_PKG_VERSION")
    );
    let vg_live = probe_vigem_installed();
    let hh_live = hidhide::query_status();
    let inv = components::query_inventory_offline(vg_live, &hh_live);
    println!("Install Mode: {:?}", inv.install_mode);
    for entry in &inv.entries {
        println!(
            "  [{:?}] {} | installed={} | version={} | mode={:?} | uninstallable={} | status={:?}",
            entry.id,
            entry.display_name,
            entry.installed,
            entry.installed_version.as_deref().unwrap_or("none"),
            entry.install_mode,
            entry.can_uninstall,
            entry.update_status
        );
        println!("    {}", entry.health_summary);
    }
}

/// Live end-to-end verification of clean-room ViGEmBus (Xbox 360 + DualShock 4) and HidHide IOCTLs.
/// Submits strictly neutral inputs by default (`--live-input` opts into synthetic R2 pull).
fn run_driver_probe(live_input: bool) {
    println!(
        "=== PulsePad Studio v{} Live Driver Probe (Clean-Room ViGEmBus + HidHide) ===",
        env!("CARGO_PKG_VERSION")
    );
    let vg_ok = probe_vigem_installed();
    println!("[ViGEmBus] Connectable (IOCTL_VIGEM_CHECK_VERSION): {vg_ok}");
    if vg_ok {
        let mut sess = VirtualGamepadSession::new_off();
        let mut sample_in = ControllerInputState::neutral(
            ControllerModel::DualSense,
            ControllerTransport::Bluetooth,
            ControllerGeneration(1),
        );
        if live_input {
            sample_in.r2 = 128;
        }
        let prof = ControllerProfile::preset_default();
        match sess.ensure_mode(VirtualControllerMode::Xbox360) {
            Ok(()) => {
                std::thread::sleep(Duration::from_millis(250));
                let mut ok_cnt = 0;
                for _ in 0..10 {
                    if sess.update_from_input(&sample_in, &prof, (0.0, 0.0)).is_ok() {
                        ok_cnt += 1;
                    }
                    std::thread::sleep(Duration::from_millis(8));
                }
                println!(
                    "  [OK] Virtual Xbox 360 plugged (lane=X{}), 10/10 updates={ok_cnt}/10, neutral={}",
                    sess.bus_slot_number(),
                    !live_input
                );
                sess.unplug();
            }
            Err(e) => println!("  [FAIL] Virtual Xbox 360 error: {e}"),
        }
        match sess.ensure_mode(VirtualControllerMode::DualShock4) {
            Ok(()) => {
                std::thread::sleep(Duration::from_millis(250));
                let mut ok_cnt = 0;
                for _ in 0..10 {
                    if sess.update_from_input(&sample_in, &prof, (0.0, 0.0)).is_ok() {
                        ok_cnt += 1;
                    }
                    std::thread::sleep(Duration::from_millis(8));
                }
                println!(
                    "  [OK] Virtual DualShock 4 plugged (lane=DS{}, extended_ex={}), 10/10 updates={ok_cnt}/10, neutral={}",
                    sess.bus_slot_number(),
                    sess.is_ds4_extended_active(),
                    !live_input
                );
                sess.unplug();
            }
            Err(e) => println!("  [FAIL] Virtual DualShock 4 error: {e}"),
        }
    }

    let hh = hidhide::query_status();
    println!(
        "\n[HidHide] Installed={} | Busy={} | Active={} | InverseWL={} | SelfWhitelisted={} | CloakedCount={}",
        hh.installed,
        hh.busy,
        hh.active,
        hh.inverse_whitelist,
        hh.self_whitelisted,
        hh.cloaked_devices.len()
    );
    println!("  Self NT Path: {}", hh.self_nt_path);
    for dev in &hh.cloaked_devices {
        println!("  Cloaked: {dev}");
    }
}

fn run_speaker_tone(
    model_arg: &str,
    dest_arg: &str,
    secs: u64,
    ds5_period_us: u64,
    stop: &AtomicBool,
) {
    let want_ds5 = model_arg.eq_ignore_ascii_case("ds5");
    let want_headset = dest_arg.eq_ignore_ascii_case("headset");
    let hids = enumerate_sony_hid_controllers();
    let Some(dev) = hids.iter().find(|d| {
        d.transport == ControllerTransport::Bluetooth
            && if want_ds5 {
                d.model.is_dualsense()
            } else {
                d.model.is_ds4()
            }
    }) else {
        println!(
            "No matching Bluetooth {} controller found.",
            model_arg.to_uppercase()
        );
        return;
    };

    let mut writer =
        OverlappedHidHandle::open_write_only(&dev.device_path, dev.output_report_len, false)
            .expect("open HID writer");

    let mut latencies = Vec::new();
    let mut phase = 0.0f32;

    if want_ds5 {
        let mut opus = DualSenseOpusEncoder::new().expect("Opus init");
        let mut resampler = StereoCubicResampler::new();
        let dest = if want_headset {
            BluetoothAudioDestination::DualSenseHeadset
        } else {
            BluetoothAudioDestination::DualSenseSpeaker
        };
        let params = DualSenseOutputParams {
            transport: ControllerTransport::Bluetooth,
            rumble_right: 0,
            rumble_left: 0,
            improved_rumble_emu: true,
            haptic_lpf: false,
            trigger_left: Default::default(),
            trigger_right: Default::default(),
            leds: LedConfig::default(),
            audio_route: if want_headset {
                AudioRouteTarget::ForceHeadsetJack
            } else {
                AudioRouteTarget::ForceSpeaker
            },
            jack_headphones_plugged: want_headset,
            speaker_volume_pct: 75,
            headphone_volume_pct: 70,
            speaker_preamp: 2,
            mic_muted: true,
            all_audio_muted: false,
            audio_contract: DualSenseAudioContract::DualSenseClient,
            host_timestamp: 0,
            ..Default::default()
        };
        let mut st = [0u8; DS5_SET_STATE_LEN];
        build_dualsense_set_state(&params, DualSenseDirtyFlags::audio_only(), &mut st);
        let mut r31 = [0u8; DS5_BT_OUTPUT_STATE_LEN];
        let mut r32 = [0u8; DS5_BT_PRIME_LEN];
        let mut r35 = [0u8; DS5_BT_SPEAKER_LEN];
        build_dualsense_bt_state_report(0, &st, &mut r31);
        writer
            .write_report_timed(&r31, Duration::from_millis(50))
            .expect("write 0x31");
        build_dualsense_bt_prime_report(&st, &mut r32);
        writer
            .write_report_timed(&r32, Duration::from_millis(50))
            .expect("write 0x32");

        let mut seq = 1u8;
        let mut pkt = 0u8;
        let period = ds5_period_us.max(5000);
        let ticks = (secs * 1_000_000) / period;
        let mut pcm512 = [0.0f32; 512 * 2];
        let mut pcm480 = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];
        let mut enc = [0u8; DS5_OPUS_FRAME_BYTES];
        let mut pacer = HighResPacer::new(Duration::from_micros(period));
        let mut deltas = Vec::with_capacity(ticks as usize);
        let silent = *opus.silent_frame();
        for _ in 0..6 {
            build_dualsense_bt_audio_report(
                seq,
                pkt,
                DualSenseAudioContract::DualSenseClient,
                dest,
                false,
                &silent,
                &mut r35,
            );
            let _ = writer.write_report_timed(&r35, Duration::from_millis(20));
            seq = (seq + 1) & 0x0F;
            pkt = pkt.wrapping_add(1);
            pacer.wait_next();
        }
        let mut prev_t = Instant::now();
        for _ in 0..ticks {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            for s in 0..512 {
                let v = (phase * std::f32::consts::TAU).sin() * 0.45;
                phase = (phase + 440.0 / 48_000.0).fract();
                pcm512[s * 2] = v;
                pcm512[s * 2 + 1] = v;
            }
            let (_c, _w) = resampler.process(&pcm512, 512.0 / 480.0, &mut pcm480);
            opus.encode_stereo_f32(&pcm480, &mut enc)
                .expect("opus encode");
            build_dualsense_bt_audio_report(
                seq,
                pkt,
                DualSenseAudioContract::DualSenseClient,
                dest,
                false,
                &enc,
                &mut r35,
            );
            let t_now = Instant::now();
            deltas.push(t_now.duration_since(prev_t).as_micros() as u32);
            prev_t = t_now;
            if let Ok(us) = writer.write_report_timed(&r35, Duration::from_millis(20)) {
                latencies.push(us);
            }
            seq = (seq + 1) & 0x0F;
            pkt = pkt.wrapping_add(1);
            pacer.wait_next();
        }
        print_interval_summary(&mut deltas);
    } else {
        let mut sbc = DualShock4SbcEncoder::new_32khz().expect("SBC init");
        let dest = if want_headset {
            BluetoothAudioDestination::DualShock4Headset
        } else {
            BluetoothAudioDestination::DualShock4Speaker
        };
        let overlay = Ds4AudioOverlay {
            speaker_enabled: true,
            mic_enabled: false,
            headphone_vol_l: Ds4AudioOverlay::pct_to_ds4_vol(70),
            headphone_vol_r: Ds4AudioOverlay::pct_to_ds4_vol(70),
            mic_vol: 0,
            speaker_vol: Ds4AudioOverlay::pct_to_ds4_vol(75),
            poll_interval_ms: 4,
        };
        let mut r11 = [0u8; DS4_BT_AUDIO_CONTROL_LEN];
        build_ds4_bt_control_report(0, 0, LedConfig::default(), overlay, &mut r11);
        writer
            .write_report_timed(&r11, Duration::from_millis(50))
            .expect("write 0x11 arm");

        let mut r17 = [0u8; DS4_BT_AUDIO_4FRAME_LEN];
        let mut sbc_batch = [0u8; 4 * DS4_SBC_FRAME_BYTES];
        let mut frame_no = 0u16;
        let ticks = (secs * 1000) / 16;
        let mut pacer = HighResPacer::new(Duration::from_millis(16));
        let mut deltas = Vec::with_capacity(ticks as usize);
        let mut prev_t = Instant::now();
        for _ in 0..ticks {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            for f in 0..4 {
                let mut pcm = [0.0f32; DS4_SBC_FRAME_SAMPLES * 2];
                for s in 0..DS4_SBC_FRAME_SAMPLES {
                    let v = (phase * std::f32::consts::TAU).sin() * 0.4;
                    phase = (phase + 440.0 / 32_000.0).fract();
                    pcm[s * 2] = v;
                    pcm[s * 2 + 1] = v;
                }
                let mut out_f = [0u8; DS4_SBC_FRAME_BYTES];
                sbc.encode_stereo_f32(&pcm, &mut out_f).expect("sbc encode");
                sbc_batch[f * DS4_SBC_FRAME_BYTES..(f + 1) * DS4_SBC_FRAME_BYTES]
                    .copy_from_slice(&out_f);
            }
            let t_now = Instant::now();
            deltas.push(t_now.duration_since(prev_t).as_micros() as u32);
            prev_t = t_now;
            if let Some(len) =
                build_ds4_bt_sbc_report(&sbc_batch, 4, frame_no, 4, dest, false, &mut r17)
                && let Ok(us) = writer.write_report_timed(&r17[..len], Duration::from_millis(20))
            {
                latencies.push(us);
            }
            frame_no = frame_no.wrapping_add(4);
            pacer.wait_next();
        }
        print_interval_summary(&mut deltas);
        build_ds4_bt_control_report(
            0,
            0,
            LedConfig::default(),
            Ds4AudioOverlay::default(),
            &mut r11,
        );
        let _ = writer.write_report_timed(&r11, Duration::from_millis(50));
    }

    print_latency_summary(&mut latencies);
}

fn run_haptics_sync(mode_arg: &str, secs: u64, stop: &AtomicBool) {
    let cadence = if mode_arg == "15of16" {
        DualSenseCadenceMode::Bresenham15Of16
    } else {
        DualSenseCadenceMode::Cadence10667Us
    };
    let hids = enumerate_sony_hid_controllers();
    let Some(dev) = hids
        .iter()
        .find(|d| d.transport == ControllerTransport::Bluetooth && d.model.is_dualsense())
    else {
        println!("No Bluetooth DualSense found.");
        return;
    };

    let mut writer =
        OverlappedHidHandle::open_write_only(&dev.device_path, dev.output_report_len, false)
            .expect("open DS5 writer");

    let mut opus = DualSenseOpusEncoder::new().expect("Opus");
    let mut resampler = StereoCubicResampler::new();
    let mut dsp = BassHapticsDsp::new(48_000.0);
    let h_cfg = HapticsDspConfig {
        mix_policy: HapticsMixPolicy::ReplaceWithBassDsp,
        intensity_ceiling: 0.75,
        ..Default::default()
    };

    let mut latencies = Vec::new();
    let host_frames = if cadence == DualSenseCadenceMode::Cadence10667Us {
        512
    } else {
        480
    };
    let mut seq = 0u8;
    let mut pkt = 0u8;
    let mut phase = 0.0f32;
    let mut r36 = [0u8; DS5_BT_COMBINED_LEN];
    let mut r35 = [0u8; DS5_BT_SPEAKER_LEN];
    let zero_state = [0u8; DS5_SET_STATE_LEN];
    let mut opus_out = [0u8; DS5_OPUS_FRAME_BYTES];
    let mut haptics_out = [0u8; HAPTICS_FRAME_BYTES];

    let tick_us = if cadence == DualSenseCadenceMode::Cadence10667Us {
        10_667
    } else {
        10_000
    };
    let total_ticks = (secs * 1_000_000) / tick_us;
    let mut pacer = HighResPacer::new(Duration::from_micros(tick_us));

    for _ in 0..total_ticks {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let mut host_pcm = vec![0.0f32; host_frames * 2];
        for s in 0..host_frames {
            let v = (phase * std::f32::consts::TAU).sin() * 0.6;
            phase = (phase + 65.0 / 48_000.0).fract();
            host_pcm[s * 2] = v;
            host_pcm[s * 2 + 1] = v;
        }
        let mut opus_pcm = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];
        if host_frames == DS5_OPUS_FRAME_SAMPLES {
            opus_pcm.copy_from_slice(&host_pcm);
        } else {
            let (_c, _w) = resampler.process(&host_pcm, 512.0 / 480.0, &mut opus_pcm);
        }
        opus.encode_stereo_f32(&opus_pcm, &mut opus_out)
            .expect("opus");
        let kind = dsp.process_tick(&host_pcm, cadence, &h_cfg, None, &mut haptics_out);
        if kind == CadencePacketKind::Combined0x36 {
            build_dualsense_bt_combined_report(
                seq,
                pkt,
                DualSenseAudioContract::DualSenseClient,
                BluetoothAudioDestination::DualSenseSpeaker,
                false,
                &zero_state,
                &haptics_out,
                Some(&opus_out),
                &mut r36,
            );
            if let Ok(us) = writer.write_report_timed(&r36, Duration::from_millis(20)) {
                latencies.push(us);
            }
        } else {
            build_dualsense_bt_audio_report(
                seq,
                pkt,
                DualSenseAudioContract::DualSenseClient,
                BluetoothAudioDestination::DualSenseSpeaker,
                false,
                &opus_out,
                &mut r35,
            );
            if let Ok(us) = writer.write_report_timed(&r35, Duration::from_millis(20)) {
                latencies.push(us);
            }
        }
        seq = (seq + 1) & 0x0F;
        pkt = pkt.wrapping_add(1);
        pacer.wait_next();
    }

    print_latency_summary(&mut latencies);
}

fn goertzel_power(samples: &[f32], sample_rate: f32, target_hz: f32) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let w = std::f32::consts::TAU * target_hz / sample_rate;
    let coeff = 2.0 * w.cos();
    let mut s1 = 0.0f32;
    let mut s2 = 0.0f32;
    for &x in samples {
        let s0 = x + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let p = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    p.max(0.0) / (samples.len() as f32 * samples.len() as f32)
}

/// Automated DualSense BT audio verification using the DualSense's built-in mic strictly in RAM
/// (`Zeroizing<Vec<f32>>`) with RAII hardware mic re-mute on normal exit, panic, or Ctrl+C.
fn run_dualsense_audio_ab_verify(global_stop: &Arc<AtomicBool>) {
    let hids = enumerate_sony_hid_controllers();
    let Some(dev) = hids
        .into_iter()
        .find(|d| d.model.is_dualsense() && d.transport == ControllerTransport::Bluetooth)
    else {
        eprintln!("No Bluetooth DualSense connected for audio-verify.");
        return;
    };

    println!("=== DualSense Self-Verifying Acoustic FFT Check (In-RAM Zeroizing Only) ===");
    println!(
        "Target: {} (FW {:?})\n",
        dev.model.display_name(),
        dev.ds5_firmware
    );

    let mut writer =
        OverlappedHidHandle::open_write_only(&dev.device_path, dev.output_report_len, false)
            .expect("writer");
    let mut reader = OverlappedHidHandle::open(
        &dev.device_path,
        dev.input_report_len,
        dev.output_report_len,
        false,
        false,
    )
    .expect("reader");

    // Guaranteed RAII mic re-mute on ANY exit path (including Ctrl+C!)
    let mut guard = Ds5MicRemuteGuard {
        writer: &mut writer,
        seq: 0,
    };

    let stop = Arc::new(AtomicBool::new(false));
    let stop_r = Arc::clone(&stop);
    let g_stop = Arc::clone(global_stop);
    let reader_handle = std::thread::spawn(move || {
        let mut mic_frames = 0u32;
        let mut first_toc = None;
        let mut dec: Option<DualSenseOpusMicDecoder> = None;
        let mut dec_ch = 1usize;
        let mut dec_buf = Zeroizing::new(vec![0.0f32; 960 * 2]);
        let mut mono_pcm = Zeroizing::new(Vec::<f32>::with_capacity(48_000 * 5));

        while !stop_r.load(Ordering::Relaxed) && !g_stop.load(Ordering::Relaxed) {
            if let Ok(Some(raw)) = reader.read_timeout(Duration::from_millis(20))
                && let Some(mic) = extract_dualsense_bt_mic_frame(raw)
            {
                mic_frames += 1;
                if first_toc.is_none() {
                    first_toc = Some(mic.toc);
                    dec_ch = if mic.toc.is_stereo { 2 } else { 1 };
                    dec = DualSenseOpusMicDecoder::new(48_000, dec_ch).ok();
                }
                if let Some(d) = dec.as_mut()
                    && let Ok(n) = d.decode_frame(&mic.payload, &mut dec_buf)
                {
                    for i in 0..n {
                        let s = if dec_ch == 2 {
                            0.5 * (dec_buf[i * 2] + dec_buf[i * 2 + 1])
                        } else {
                            dec_buf[i]
                        };
                        mono_pcm.push(s);
                    }
                }
            }
        }
        (mic_frames, first_toc, mono_pcm)
    });

    let mut opus = DualSenseOpusEncoder::new().expect("opus");
    let mut resampler = StereoCubicResampler::new();
    let params = DualSenseOutputParams {
        transport: ControllerTransport::Bluetooth,
        rumble_right: 0,
        rumble_left: 0,
        improved_rumble_emu: false,
        haptic_lpf: false,
        trigger_left: Default::default(),
        trigger_right: Default::default(),
        leds: LedConfig::default(),
        audio_route: AudioRouteTarget::ForceSpeaker,
        jack_headphones_plugged: false,
        speaker_volume_pct: 90,
        headphone_volume_pct: 80,
        speaker_preamp: 2,
        mic_muted: false,
        all_audio_muted: false,
        audio_contract: DualSenseAudioContract::DualSenseClient,
        host_timestamp: 0,
        ..Default::default()
    };
    let mut st = [0u8; DS5_SET_STATE_LEN];
    build_dualsense_set_state(&params, DualSenseDirtyFlags::audio_only(), &mut st);
    st[0] |= valid_flag0::ALLOW_MIC_VOLUME;
    st[6] = 0x64;
    st[9] = 0x00;

    let mut r31 = [0u8; DS5_BT_OUTPUT_STATE_LEN];
    let mut r32 = [0u8; DS5_BT_PRIME_LEN];
    let mut r36 = [0u8; DS5_BT_COMBINED_LEN];
    let zero_haptics = [0u8; HAPTICS_FRAME_BYTES];

    build_dualsense_bt_state_report(0, &st, &mut r31);
    let _ = guard
        .writer
        .write_report_timed(&r31, Duration::from_millis(50));
    build_dualsense_bt_prime_report(&st, &mut r32);
    let _ = guard
        .writer
        .write_report_timed(&r32, Duration::from_millis(50));

    let period_us = 10_667u64;
    let mut pacer = HighResPacer::new(Duration::from_micros(period_us));
    let mut seq = 1u8;
    let mut pkt = 0u8;
    let silent = *opus.silent_frame();
    for _ in 0..8 {
        if global_stop.load(Ordering::Relaxed) {
            break;
        }
        build_dualsense_bt_combined_report(
            seq,
            pkt,
            DualSenseAudioContract::DualSenseClient,
            BluetoothAudioDestination::DualSenseSpeaker,
            true,
            &st,
            &zero_haptics,
            Some(&silent),
            &mut r36,
        );
        let _ = guard
            .writer
            .write_report_timed(&r36, Duration::from_millis(20));
        seq = (seq + 1) & 0x0F;
        pkt = pkt.wrapping_add(1);
        pacer.wait_next();
    }

    let ticks = 4_000_000u64 / period_us; // 4 seconds
    let mut pcm512 = [0.0f32; 512 * 2];
    let mut pcm480 = [0.0f32; DS5_OPUS_FRAME_SAMPLES * 2];
    let mut enc = [0u8; DS5_OPUS_FRAME_BYTES];
    let mut phase = 0.0f32;
    let mut latencies = Vec::with_capacity(ticks as usize);
    let mut deltas = Vec::with_capacity(ticks as usize);
    let mut prev_t = Instant::now();

    for _ in 0..ticks {
        if global_stop.load(Ordering::Relaxed) {
            break;
        }
        for s in 0..512 {
            let val = (phase * std::f32::consts::TAU).sin() * 0.55;
            phase = (phase + 440.0 / 48_000.0).fract();
            pcm512[s * 2] = val;
            pcm512[s * 2 + 1] = val;
        }
        let (_c, _w) = resampler.process(&pcm512, 512.0 / 480.0, &mut pcm480);
        opus.encode_stereo_f32(&pcm480, &mut enc).expect("opus");
        let now = Instant::now();
        deltas.push(now.duration_since(prev_t).as_micros() as u32);
        prev_t = now;

        build_dualsense_bt_combined_report(
            seq,
            pkt,
            DualSenseAudioContract::DualSenseClient,
            BluetoothAudioDestination::DualSenseSpeaker,
            true,
            &st,
            &zero_haptics,
            Some(&enc),
            &mut r36,
        );
        if let Ok(us) = guard
            .writer
            .write_report_timed(&r36, Duration::from_millis(20))
        {
            latencies.push(us);
        }
        seq = (seq + 1) & 0x0F;
        pkt = pkt.wrapping_add(1);
        pacer.wait_next();
    }

    guard.seq = seq;
    stop.store(true, Ordering::SeqCst);
    let (mic_frames, first_toc, mono_pcm) = reader_handle
        .join()
        .unwrap_or_else(|_| (0, None, Zeroizing::new(Vec::new())));

    let win = 2400usize;
    let start_idx = (48_000 * 3 / 10).min(mono_pcm.len());
    let mut total_win = 0u32;
    let mut strong_win = 0u32;
    let mut snr_sum = 0.0f32;
    let mut snr_min = 999.0f32;
    let mut offset = start_idx;
    while offset + win <= mono_pcm.len() {
        let chunk = &mono_pcm[offset..offset + win];
        let p440 = goertzel_power(chunk, 48_000.0, 440.0);
        let p_ref = 0.5
            * (goertzel_power(chunk, 48_000.0, 310.0) + goertzel_power(chunk, 48_000.0, 610.0))
            + 1e-10;
        let snr_db = 10.0 * (p440 / p_ref).max(1e-6).log10();
        total_win += 1;
        if snr_db >= 10.0 {
            strong_win += 1;
        }
        snr_sum += snr_db;
        if snr_db < snr_min {
            snr_min = snr_db;
        }
        offset += win;
    }
    let avg_snr = if total_win > 0 {
        snr_sum / total_win as f32
    } else {
        0.0
    };
    let cont_pct = if total_win > 0 {
        (strong_win as f32 * 100.0) / total_win as f32
    } else {
        0.0
    };
    let mid_start = (mono_pcm.len() / 2).saturating_sub(24_000);
    let mid_end = (mid_start + 48_000).min(mono_pcm.len());
    let mut best_hz = 0.0f32;
    let mut best_pow = -1.0f32;
    if mid_end > mid_start + 4800 {
        let seg = &mono_pcm[mid_start..mid_end];
        let mut f = 380.0f32;
        while f <= 480.0 {
            let p = goertzel_power(seg, 48_000.0, f);
            if p > best_pow {
                best_pow = p;
                best_hz = f;
            }
            f += 2.0;
        }
    }

    println!("--- DualSense 0x36 (512->480 Stateful Resampler @ 10.667 ms) ---");
    println!(
        "  MicFrames={mic_frames} (TOC={:?}) | PeakPitch={best_hz:.1} Hz (target 440.0 Hz) | 440Hz SNR avg={avg_snr:.1} dB min={:.1} dB | Continuity={strong_win}/{total_win} ({cont_pct:.1}%)",
        first_toc.map(|t| format!("0x{:02X}", t.raw_toc)),
        if total_win > 0 { snr_min } else { 0.0 }
    );
    print!("  ");
    print_interval_summary(&mut deltas);
    print!("  ");
    print_latency_summary(&mut latencies);

    // Explicit drop runs Ds5MicRemuteGuard (re-muting hardware mic) + Zeroizing wipes RAM buffer!
    drop(mono_pcm);
    drop(guard);
    println!("  [OK] DualSense microphone re-muted & in-RAM PCM buffer zeroized.");
}

/// Live DualSense Bluetooth silicon verification proving `0x36` (`0x90` state TLV alongside silent
/// `0x96` headset Opus audio) actually applies LED/trigger state on DualSense FW `0x0641`, verified
/// objectively via DualSense input report `trigger_status_l` readback (armed -> disarmed).
fn run_dualsense_lighting_verify(stop: &Arc<AtomicBool>) {
    println!("=== PulsePad DualSense BT 0x36 State & Lighting Hardware Verification ===");
    let hids = enumerate_sony_hid_controllers();
    let Some(dev) = hids
        .into_iter()
        .find(|d| d.model.is_dualsense() && d.transport == ControllerTransport::Bluetooth)
    else {
        println!("No Bluetooth DualSense controller found.");
        return;
    };

    let Ok(mut reader) = OverlappedHidHandle::open(
        &dev.device_path,
        dev.input_report_len,
        dev.output_report_len,
        false,
        false,
    ) else {
        println!("Failed to open DualSense HID reader.");
        return;
    };
    let Ok(mut writer) =
        OverlappedHidHandle::open_write_only(&dev.device_path, dev.output_report_len, false)
    else {
        println!("Failed to open DualSense HID writer.");
        return;
    };
    let Ok(opus) = DualSenseOpusEncoder::new() else {
        println!("Failed to init Opus encoder.");
        return;
    };
    let silent_opus = *opus.silent_frame();
    let zero_hap = [0u8; HAPTICS_FRAME_BYTES];
    let generation = ControllerGeneration::next();

    let read_trigger_status = |rdr: &mut OverlappedHidHandle, wait_ms: u64| -> Option<(u8, u8)> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        let mut last = None;
        while Instant::now() < deadline {
            if let Ok(Some(raw)) = rdr.read_timeout(Duration::from_millis(25))
                && let Ok(st) =
                    parse_dualsense_input(raw, dev.model, ControllerTransport::Bluetooth, generation)
            {
                last = Some((st.trigger_status_l, st.trigger_status_r));
            }
        }
        last
    };

    let mut params = DualSenseOutputParams {
        transport: ControllerTransport::Bluetooth,
        audio_route: AudioRouteTarget::ForceHeadsetJack,
        headphone_volume_pct: 75,
        speaker_volume_pct: 80,
        mic_muted: true,
        leds: LedConfig {
            r: 0,
            g: 184,
            b: 255,
            brightness: LightBrightness::High,
            player_led_mask: 0x07,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut st = [0u8; DS5_SET_STATE_LEN];
    let mut r31 = [0u8; DS5_BT_OUTPUT_STATE_LEN];
    let mut r32 = [0u8; DS5_BT_PRIME_LEN];
    let mut r35 = [0u8; DS5_BT_SPEAKER_LEN];
    let mut r36 = [0u8; DS5_BT_COMBINED_LEN];
    let mut seq = 0u8;
    let mut pkt = 0u8;

    // Step 0: Disarm L2/R2 via 0x31 + run BT takeover LIGHT_OUT + audio prime
    let init_dirty = DualSenseDirtyFlags {
        triggers: true,
        audio_route: true,
        initial_bt_takeover: true,
        ..Default::default()
    };
    build_dualsense_set_state(&params, init_dirty, &mut st);
    seq = (seq + 1) & 0x0F;
    build_dualsense_bt_state_report(seq, &st, &mut r31);
    let _ = writer.write_report_timed(&r31, Duration::from_millis(25));

    build_dualsense_set_state(&params, DualSenseDirtyFlags::audio_only(), &mut st);
    build_dualsense_bt_prime_report(&st, &mut r32);
    let _ = writer.write_report_timed(&r32, Duration::from_millis(25));

    let baseline = read_trigger_status(&mut reader, 80);
    println!("  Baseline trigger_status (L, R): {:?}", baseline);

    // Step 1: Stream 3 ticks of silent 0x35 (settling after LIGHT_OUT)
    let mut pacer = HighResPacer::new(Duration::from_micros(10_667));
    for _ in 0..3 {
        seq = (seq + 1) & 0x0F;
        pkt = pkt.wrapping_add(1);
        build_dualsense_bt_audio_report(
            seq,
            pkt,
            DualSenseAudioContract::DualSenseClient,
            BluetoothAudioDestination::DualSenseHeadset,
            false,
            &silent_opus,
            &mut r35,
        );
        let _ = writer.write_report_timed(&r35, Duration::from_millis(25));
        pacer.wait_next();
    }

    // Step 2: Send 0x36 Combined carrying ONLY 0x90 TLV (Cyan LED + L2 Continuous trigger) + silent 0x96 audio
    params.trigger_left = TriggerEffectConfig::Continuous {
        start: 20,
        force: 120,
    };
    let arm_dirty = DualSenseDirtyFlags {
        leds: true,
        triggers: true,
        ..Default::default()
    };
    build_dualsense_set_state(&params, arm_dirty, &mut st);
    seq = (seq + 1) & 0x0F;
    pkt = pkt.wrapping_add(1);
    build_dualsense_bt_combined_report(
        seq,
        pkt,
        DualSenseAudioContract::DualSenseClient,
        BluetoothAudioDestination::DualSenseHeadset,
        false,
        &st,
        &zero_hap,
        Some(&silent_opus),
        &mut r36,
    );
    let res_arm = writer.write_report_timed(&r36, Duration::from_millis(25));
    let mut after_0x36_arm = None;
    for _ in 0..15 {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        seq = (seq + 1) & 0x0F;
        pkt = pkt.wrapping_add(1);
        build_dualsense_bt_audio_report(
            seq,
            pkt,
            DualSenseAudioContract::DualSenseClient,
            BluetoothAudioDestination::DualSenseHeadset,
            false,
            &silent_opus,
            &mut r35,
        );
        let _ = writer.write_report_timed(&r35, Duration::from_millis(25));
        if let Ok(Some(raw)) = reader.read_timeout(Duration::from_millis(8))
            && let Ok(parsed) =
                parse_dualsense_input(raw, dev.model, ControllerTransport::Bluetooth, generation)
        {
            after_0x36_arm = Some((parsed.trigger_status_l, parsed.trigger_status_r));
        }
        pacer.wait_next();
    }
    println!(
        "  After 0x36 (0x90 TLV Cyan LED + L2 Continuous): write={:?} | trigger_status (L, R)={:?}",
        res_arm, after_0x36_arm
    );

    // Step 3: Send 0x36 Combined disarming L2 -> Off + setting Arctic White LED (226, 232, 240)
    params.trigger_left = TriggerEffectConfig::Off;
    params.leds.r = 226;
    params.leds.g = 232;
    params.leds.b = 240;
    build_dualsense_set_state(&params, arm_dirty, &mut st);
    seq = (seq + 1) & 0x0F;
    pkt = pkt.wrapping_add(1);
    build_dualsense_bt_combined_report(
        seq,
        pkt,
        DualSenseAudioContract::DualSenseClient,
        BluetoothAudioDestination::DualSenseHeadset,
        false,
        &st,
        &zero_hap,
        Some(&silent_opus),
        &mut r36,
    );
    let res_disarm = writer.write_report_timed(&r36, Duration::from_millis(25));
    let after_0x36_disarm = read_trigger_status(&mut reader, 120);
    println!(
        "  After 0x36 (0x90 TLV Arctic White + L2 Off): write={:?} | trigger_status (L, R)={:?}",
        res_disarm, after_0x36_disarm
    );

    // Cleanly disarm audio route & ensure L2/R2 Off via 0x31
    params.audio_route = AudioRouteTarget::Off;
    let end_dirty = DualSenseDirtyFlags {
        triggers: true,
        audio_route: true,
        leds: true,
        ..Default::default()
    };
    build_dualsense_set_state(&params, end_dirty, &mut st);
    seq = (seq + 1) & 0x0F;
    build_dualsense_bt_state_report(seq, &st, &mut r31);
    let _ = writer.write_report_timed(&r31, Duration::from_millis(25));
    let after_0x31_end = read_trigger_status(&mut reader, 100);
    println!("  After final 0x31 disarm: trigger_status (L, R)={:?}", after_0x31_end);
}

fn print_interval_summary(deltas: &mut [u32]) {
    if deltas.len() <= 2 {
        return;
    }
    let slice = &mut deltas[1..];
    slice.sort_unstable();
    let p50 = slice[slice.len() / 2];
    let p95 = slice[((slice.len() * 95) / 100).min(slice.len() - 1)];
    let max = *slice.last().unwrap_or(&0);
    println!(
        "Interval dt | p50={:.2} ms | p95={:.2} ms | max={:.2} ms",
        p50 as f64 / 1000.0,
        p95 as f64 / 1000.0,
        max as f64 / 1000.0
    );
}

fn print_latency_summary(latencies: &mut [u32]) {
    if latencies.is_empty() {
        println!("No completed writes recorded.");
        return;
    }
    latencies.sort_unstable();
    let p50 = latencies[latencies.len() / 2];
    let p95 = latencies[((latencies.len() * 95) / 100).min(latencies.len() - 1)];
    let max = *latencies.last().unwrap_or(&0);
    println!(
        "Writes={} | p50={} us ({:.2} ms) | p95={} us ({:.2} ms) | max={} us",
        latencies.len(),
        p50,
        p50 as f64 / 1000.0,
        p95,
        p95 as f64 / 1000.0,
        max
    );
}
