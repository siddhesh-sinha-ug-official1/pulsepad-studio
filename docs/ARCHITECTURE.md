# Architecture Notes

PulsePad Studio combines a Flutter Windows desktop frontend (`lib/` + `windows/runner/`) with a multi-crate Rust backend (`native/`) compiled into `pulsepad_engine.dll` (`ABI v4`) and a standalone diagnostic CLI (`pulsepad-hil.exe`).

```text
Flutter UI (Dart)  <-- C ABI v4 snapshot (3048 B) + JSON RPC -->  pulsepad-ffi (pulsepad_engine.dll)
                                                                       |
                                                                  pulsepad-win (HID, XInput, WASAPI, ViGEmBus, HidHide)
                                                                       |
                                                   pulsepad-core / pulsepad-protocol / pulsepad-codecs / pulsepad-dsp
```

## Workspace crates (`native/`)

| Crate | Purpose |
| :--- | :--- |
| `pulsepad-core` | Pure-Rust models (`ControllerProfile`, 11-mode `TriggerEffectConfig`, `LightbarEffect`, `ProfileStore` schema v2, stick curves, and hair triggers) with no OS dependencies. Physical Xbox pads always resolve to `NativeOnly` so duplicate virtual XInput pads are not created. |
| `pulsepad-protocol` | HID input/output report parsers and encoders for DualSense / DualSense Edge (`0x02`, `0x31`, `0x32`, `0x35`, `0x36`, 64-byte Edge USB) and DualShock 4 (`0x05`, `0x11`, `0x17`), IEEE CRC-32 framing, and USB/Bluetooth IMU calibration parsing. |
| `pulsepad-codecs` | Stereo 48 kHz Opus CBR (`rusty-opus`, 200-byte `0xF4` frames), 32 kHz SBC (`bt-classic-sbc`, 109-byte `0x9C` frames), and 4-tap cubic resampling with anti-aliasing low-pass filtering when downsampling. |
| `pulsepad-dsp` | DualSense 48 kHz voice-coil bass haptics (DC-blocked), DualShock 4 / Xbox asymmetric ERM rumble mapping, micro-ASRC drift tracking, and a 16-band level meter. |
| `pulsepad-win` | 8-slot device supervisor (`P1–P8`), physical PnP/HID filtering (ignoring `ROOT\VIGEMBUS\` virtual devices), overlapped ViGEmBus IOCTL client (`X1–X4` Xbox 360 and `DS1–DS8` 71-byte extended DS4 reports), HidHide handle & session recovery (`hidhide_session.json`), shared WASAPI loopback capture, loopback UDP servers (Cemuhook DSU `127.0.0.1:26760` and CueBus `127.0.0.1:17421`), and the WinHTTP/WinVerifyTrust component updater. |
| `pulsepad-ffi` | C ABI v4 boundary (`pulsepad_engine.dll`) exposing an atomic 3048-byte engine snapshot (`PulsePadEngineSnapshotC`: header + 8 × 352-byte slot snapshots), non-blocking E-STOP / device-change signals, and length-prefixed JSON RPCs for profile and driver operations. |
| `pulsepad-hil` | Command-line diagnostic utility (`probe`, `components`, `driver-probe`, `input-soak`, `speaker-tone`, `loopback-test`, `haptics-sync`, `audio-verify`, `lighting-verify`). |

## Flutter frontend & Win32 runner

- `windows/runner/`: registers a single-instance window class (`PULSEPAD_STUDIO_MAIN_WINDOW`), listens for `WM_DEVICECHANGE` hotplug events (`HID`, `USB`, `BTHPORT`), triggers atomic hardware E-STOP on shutdown/destroy, and guards `WM_GETOBJECT` on `FLUTTERVIEW` unless `--enable-accessibility` is passed.
- `lib/`: polls the 3048-byte C ABI v4 snapshot at `30 Hz` when focused (`15 Hz` unfocused, `0 Hz` minimized) without mounting the diagnostics drawer unless opened, and uses two background Dart isolates (`NativeRpcWorker`) for profile/driver RPCs and audio/Bluetooth device enumeration. Editing a controller that currently shares a preset automatically forks a device-specific profile so changes to `P1` do not affect `P2–P8`.
