# PulsePad Studio Architecture

PulsePad Studio is an offline-by-default Windows x64 multi-controller desktop hub supporting up to **8 simultaneous physical controllers (`P1–P8`)**: Sony DualSense, DualSense Edge, DualShock 4 (v1 / v2 / USB Wireless Adaptor), and physical Microsoft Xbox One / Series X|S / Wired 360 pads over Bluetooth, USB, and Xbox Wireless Adapters.

---

## 1. Layered Resource-Bus Topology

```mermaid
flowchart LR
    subgraph UI["Flutter Windows Desktop UI (Dart 3)"]
        VM["StudioViewModel (Per-Pad Isolation & Auto-Fork)"]
        TN["TelemetryNotifier (30 / 15 / 2 / 0 Hz)"]
        RPC["Dual Persistent NativeRpcWorkers"]
        VIEWS["4 Scrollable 1..N Controller-Card Views + Toggleable Diagnostics"]
    end

    subgraph WIN32["Win32 C++ Runner"]
        WND["PULSEPAD_STUDIO_MAIN_WINDOW (Dark Titlebar, DPI MinSize, Triple Hotplug)"]
        A11Y["FLUTTERVIEW WM_GETOBJECT Shield (--enable-accessibility opt-out)"]
        EXIT["WM_QUERYENDSESSION / WM_ENDSESSION / OnDestroy E-STOP"]
    end

    subgraph FFI["pulsepad-ffi (pulsepad_engine.dll — ABI v4)"]
        SNAP["Wait-Free On-Demand Snapshot (3048 B, 8 Slots)"]
        LANE0["Lane 0 Atomics: E-STOP & Device Change"]
        JSON["Length-Delimited JSON RPC + Thread-Local Retry Cache"]
    end

    subgraph ENGINE["pulsepad-win 8-Slot Resource-Bus Runtime"]
        SUP["Event-Driven Supervisor (Same-MAC USB>BT Dedup, Dynamic DSU 1-4)"]
        SLOTS["8x Isolated Slot Input & Output Workers (Uncapped BT Audio 1..8 + Congestion Telemetry)"]
        VIGEM["Clean-Room ViGEmBus Client (X1-X4 + Extended DS1-DS8)"]
        HH["Single-Handle Exclusive-Lockfile HidHide Manager"]
        PKG["Component Package Manager & Self-Updater (WinHTTP + CNG + WinVerifyTrust)"]
        WASAPI["SharedAudioCaptureHub + Global Feedback Blocker + IMMNotificationClient"]
        DSU["Cemuhook DSU (4 IMU Lanes) & CueBus Loopback UDP Servers"]
    end

    subgraph PURE["Pure Deterministic Rust Leaves (Zero Win32)"]
        CORE["pulsepad-core (Domain, Per-Device Profiles, Curves)"]
        PROTO["pulsepad-protocol (DS5/DS4 Codecs, USB 0x02 & BT 0x05 IMU Cal, CRC-32)"]
        CODECS["pulsepad-codecs (Opus CBR, SBC, Butterworth AA Resampler)"]
        DSP["pulsepad-dsp (DC-Blocked Voice-Coil Haptics, ERM Physics Engine, ASRC, FFT16)"]
    end

    VIEWS --> VM
    VIEWS --> TN
    VM --> RPC
    RPC --> JSON
    TN --> SNAP
    WND --> LANE0
    EXIT --> LANE0
    FFI --> ENGINE
    ENGINE --> PURE
```

---

## 2. Crate & Module Boundaries

| Crate / Layer | Responsibility | Key Invariants |
| --- | --- | --- |
| **`pulsepad-core`** | Pure domain models, 11-variant `TriggerEffectConfig`, unified `LightbarEffect` evaluator (`Solid`/`Flash`/`Breathe`/`Rainbow`/`BatteryMeter`/`AudioReactive`), `ControllerProfile`, `ProfileStore` (schema v2 with `device_profiles` hardware bindings), stick curves & hair-triggers. | Zero OS imports; `effective_virtual_mode` forces `NativeOnly` for all physical Xbox models (including Xbox Wireless Adapter PIDs `0x02E6`/`0x02FE`); `MAX_PROFILE_ID_LEN = 31` UTF-8 bytes; ephemeral `target_pid` never serialized; `0 Hz` idle animation overhead for static effects & DS4 hardware flash. |
| **`pulsepad-protocol`** | DualSense (`0x02`, `0x31`, `0x32`, `0x35`, `0x36`, Edge 64 B USB, Byte 36 `MotorPowerReduction`, Byte 38 `ENABLE_IMPROVED_RUMBLE_EMU`, Byte 39 `HapticLowPassFilter`, Byte 43 bit 5 instant LED snap, Byte 6 `MicVol`) and DualShock 4 (`0x05`, `0x11`, `0x17`, `Ds4DirtyFlags`, independent L/R headphone gains) report encoders/decoders, IEEE CRC-32, DS4 USB `0x02` interleaved & BT `0x05` grouped IMU calibration. | Dirty-bit masking (`Ds4DirtyFlags::all_no_mic()` never mutates DS4 USB `0x05` byte `[1]` bit `0x40` mic mute; `rumble_only()` emits `0x01`); HIDCLASS 547 B logical CRC framing; `0x31` audio-only prime (`0xB0`/`0x82`) excluding `ENABLE_RUMBLE_EMU`. |
| **`pulsepad-codecs`** | Pure-Rust 48 kHz Stereo Opus CBR (`rusty-opus`, exact 200 B `0xF4` TOC, `complexity = 0`), 32 kHz Stereo SBC (`bt-classic-sbc`, exact 109 B `0x9C`), 4-tap Catmull-Rom cubic resampler. | Zero allocations on RT path; private 4th-order Butterworth anti-aliasing LPF engaging strictly at `step > 1.15`; NaN/Inf sanitization & `Zeroize` on `Drop`. |
| **`pulsepad-dsp`** | DC-blocked DualSense 48 kHz voice-coil haptics (BT + USB 4-ch), physics-calibrated `ErmHapticsEngine` (DualShock 4 & Xbox asymmetrical motor profiles, stiction kick-start, peak-hold peek/clear), critically damped EWMA micro-ASRC, 16-band spectrum analyzer. | Native ViGEm game rumble passes through DC-blocked even when audio-to-haptics `mix_policy == Off`; peak-hold peeks across rate-limited ticks without losing `< 50 ms` transients; denormal flushing & `f32::MAX` pre-clamp prevent filter latching. |
| **`pulsepad-win`** | 8-slot supervisor, physical-only HID (`dwDesiredAccess=0` metadata open, `GameInputSvc`-accurate contention probe) & multi-pad Xbox PnP/XInput discovery, clean-room ViGEmBus client, single-handle HidHide manager, `ComponentManager` (`components/{mod,net_verify}.rs`), `SharedAudioCaptureHub`, `WasapiTopologyWatcher`, Bluetooth manager, DSU & CueBus UDP servers. | Resource-bus enforcement (`MAX_CONTROLLER_SLOTS = 8`, XInput `X1–X4` fail-fast, Virtual DS4 `DS1–DS8`, uncapped `MAX_CONCURRENT_BT_AUDIO_STREAMS = 8` RAII `BtAudioLease` bounded only by host radio congestion, 4 dynamic DSU lanes strictly for Sony IMU pads); isolated `SlotWakeEvents.estop_wake` eliminating BT audio pacer early-wakeup storms; same-MAC USB-over-BT dedup; single-flight verified component & self-update worker with zero background network calls. |
| **`pulsepad-ffi`** | `pulsepad_engine.dll` C ABI v4 (`8 B / 352 B / 3048 B`), `catch_unwind` boundary, wait-free snapshot builder (zero `hidhide_manager` lock), JSON RPC dispatcher with thread-local `-5` retry cache, `profile_assign_slot`, and 6 non-blocking `components_*` RPCs. | Compile-time `size_of` / `offset_of!` assertions; zero outer handle mutex; single-execution idempotency on `STATUS_BUFFER_TOO_SMALL`. |
| **`pulsepad-hil`** | Standalone hardware-in-the-loop CLI (`probe`, `components`, `driver-probe`, `input-soak`, `speaker-tone`, `loopback-test`, `haptics-sync`, `audio-verify`, `lighting-verify`). | Zeroizing RAM-only acoustic FFT loopback with RAII + `Ctrl+C` DualSense mic re-mute; offline local component & driver inventory probe; live DualSense BT `0x36` LED/trigger verification. |
| **Win32 Runner & Flutter UI** | Unique `PULSEPAD_STUDIO_MAIN_WINDOW` class with bounded `SendMessageTimeoutW` single-instance focus, triple `WM_DEVICECHANGE` registration (`HID`, `USB_DEVICE`, `BTHPORT`), `FLUTTERVIEW` `WM_GETOBJECT` shield, lazily virtualized `P1–P8` vertical-scroll controller cards across all 4 tabs, per-pad auto-fork isolation. | `0` diagnostic widgets mounted when closed; adaptive polling (`30 Hz` -> `15 Hz` -> `2 Hz` -> `0 Hz` minimized); dual persistent `NativeRpcWorker` isolates with race-free startup disposal; fail-closed per-pad profile auto-fork. |

---

## 3. Binary ABI v4 Contract (`native/include/pulsepad_abi.h`)

- **`PULSEPAD_ABI_VERSION = 4`**, **`PULSEPAD_MAX_SLOTS = 8`**
- **`PulsePadTouchC` (`8 B`)**, **`PulsePadSlotSnapshotC` (`352 B`)**, **`PulsePadEngineSnapshotC` (`3048 B`)** — 8-byte aligned, zero implicit padding, zero interior pointers.
- **Header Additions (v4):** `hidhide_busy` (offset `25`), `audio_topology_seq` (offset `224`), `bt_audio_active_count` (offset `228`), `xinput_bus_used_count` (offset `229`), `slots[8]` (offset `232`). Per-slot offset `111` (`virtual_output_connected`) carries the 1-based OS output bus lane (`1..=4` for `X1–X4`, `1..=8` for `DS1–DS8`, `0` when Native/Off).
- **Lane 0 (Wait-Free Atomics):** `pulsepad_emergency_stop`, `pulsepad_emergency_stop_active`, `pulsepad_notify_device_change_active`. Wakes all 8 slot E-STOP/supervisor events without blocking on audio/USB/BT I/O.
- **Lane 1 (State, Profile & Component RPCs):** Dedicated persistent `NativeRpcWorker` (`profiles_get`, `profile_upsert`, `profile_set_active`, `profile_assign_slot`, `profile_delete`, `profiles_flush`, `hidhide_*`, `query_driver_env`, `components_query`, `components_check_updates`, `components_task_status`, `components_install_or_update`, `components_uninstall`, `components_cancel_task`). All network/installer operations execute asynchronously on a single-flight Rust worker thread so Lane 1 returns in `< 5 ms`.
- **Lane 2 (Blocking OS Probes):** Dedicated coalesced `NativeRpcWorker` (`query_bt_candidates`, `query_audio_topology`), never contending with Lane 1 profile/driver operations.

---

## 4. Security, Privacy & Anti-Cheat Model

- **Offline by Default (Zero Telemetry, Zero Background Traffic):** Zero automatic outbound HTTP/HTTPS/DNS sockets, zero telemetry, zero Steam network calls or launches. Optional on-demand update checks and component downloads occur strictly upon explicit user action inside **Devices & System -> Components, Drivers & Updates** via native WinHTTP (`TLS 1.2+`, 6-host closed allowlist, `<= 5` validated redirect hops, CNG `BCrypt` SHA-256, `WinVerifyTrust` + exact leaf signer CN lock). UDP servers (`Cemuhook DSU` on `127.0.0.1:26760` and `CueBus` on `127.0.0.1:17421`) bind strictly to `127.0.0.1` with `SO_EXCLUSIVEADDRUSE`, reject non-loopback datagrams, enforce `port >= 1024`, and apply token-bucket rate limiting.
- **Secure Boot Compatible & Strictly 1:1 (No Anti-Cheat Endorsement):** Uses only WHQL-signed user-installed ViGEmBus and HidHide drivers; zero unsigned drivers, zero Test Signing Mode, zero kernel-memory inspection, and strictly 1:1 controls. PulsePad Studio is not officially whitelisted or endorsed by any anti-cheat vendor — strict kernel anti-cheats (e.g., Riot Vanguard, EA Javelin/EAAC, RICOCHET, or specific EAC configurations) may still restrict or block optional virtual input/cloaking drivers; use zero-driver `NativeOnly` mode for such titles. Process-loopback liveness treats `ERROR_ACCESS_DENIED` on anti-cheat-protected processes as alive rather than failing closed.
- **Physical-Only Device Isolation:** 16-level `CM_Get_Parent` PnP ancestor verification accepts physical hardware roots while rejecting virtual enumerators (`ROOT\VIGEMBUS\`, `ROOT\SYSTEM\`, `SWD\`). Physical Xbox enumeration holds `XINPUT_ENUM_GATE` across PnP + XInput index queries and deduplicates against `VIGEM_OWNED_XINPUT_MASK`.
- **Single-Handle Crash-Safe HidHide Cloaking:** Opens `\\.\HidHide` at most once per operation with bounded busy backoff (`[0, 25, 60, 120] ms`), classifies `ERROR_ACCESS_DENIED`/`ERROR_SHARING_VIOLATION` as `Busy` rather than `NotInstalled`, preserves existing `WL_INVERSE` mode, acquires a process-scoped exclusive kernel lockfile (`dwShareMode = 0`, immune to Win32 mutex thread affinity), pre-recovers pending stale crash journals before writing new cloaks, and atomically flushes `%LOCALAPPDATA%\PulsePadStudio\hidhide_session.json` before mutating HidHide.
- **Audio Privacy & Global Feedback-Loop Protection:** Live acoustic tests keep PCM strictly in `Zeroizing` RAM buffers and re-mute hardware microphones via RAII drop guards. `SharedAudioCaptureHub` maintains a ref-counted global map of all active USB mirror endpoints so neither the owning slot nor any sibling slot can form an acoustic feedback loop.

---

## 5. Key Architecture Decisions (ADRs)

1. **Decoupled 8-Slot Resource-Bus Model (`P1–P8` -> `X1–X4` / `DS1–DS8` / Uncapped `BT Audio 1..8`):** Separates physical connection capacity (8 pads) from OS hardware limits (4 XInput slots on Windows, 4 Cemuhook DSU motion lanes), failing fast on XInput saturation while allowing uncapped multi-pad Bluetooth audio streaming up to physical host radio limits with live per-pad write-latency/drop congestion telemetry.
2. **Clean-Room ViGEmBus Overlapped IOCTL Client (`IOCTL_DS4_SUBMIT_REPORT` 71 B Extended + `CancelIoEx` Safe Drain):** Submits 71-byte packed `DS4_SUBMIT_REPORT_EX` via `IOCTL_DS4_SUBMIT_REPORT` (scaling DualSense touchpad Y `0..=1079` -> DS4 `0..=942`), drains canceled overlapped IRPs synchronously via `GetOverlappedResult(..., true)` before stack frame exit, and suppresses report-cache updates on Win32 `259` (`ERROR_NO_MORE_ITEMS`).
3. **Shared WASAPI Capture Hub (`SharedAudioCaptureHub`) + Closed-Loop Cursor ASRC:** Deduplicates identical `(target_pid, endpoint_id)` captures into one COM MTA thread feeding independent per-slot rings, emits exact elapsed-time silence frames across pauses while freezing ASRC integration, and applies closed-loop cursor ASRC on both BT (`512->480` / `768->512`) and USB mirror render paths.
4. **Hardware-Calibrated ERM Physics Engine (`ErmHapticsEngine`):** Distinguishes DualSense voice-coil actuators from DualShock 4 and Xbox eccentric rotating mass motors via asymmetrical sub-bass/kick envelopes, motor stiction floors, transient peak-hold latching across transport-aware cadences (`12 ms` USB / `28–30 ms` BT), and zero-chatter peeking across empty ring polls.
5. **Fail-Closed Per-Pad Profile Isolation:** Binding profiles by hardware `device_key` with race-free, fail-closed automatic profile forking when editing a pad that shares a preset ensures `P1` edits never bleed into `P2–P8`.
6. **Zero-New-Crate Component Package Manager & Transactional Self-Updater:** Uses built-in Windows `WinHTTP`, CNG `BCrypt`, `WinVerifyTrust`, `ShellExecuteExW`, Registry dual-view (`64KEY` + `WOW6432Node`), and a pure-Rust ZIP Central-Directory validator (adding `0` external Rust crates or Dart packages), backed by a unified PID + `AppMutex` handoff waiter (`apply_handoff.ps1`) and Inno Setup `InitializeSetup`/`InitializeUninstall` mutex wait for race-free Installed/Portable in-place updates and safe driver removal.
