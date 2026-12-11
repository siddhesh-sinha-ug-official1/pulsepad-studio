# PulsePad Studio v2.3.2 — Hardware Validation & Test Matrix

*(Engine, protocol, audio, and UI binaries in `v2.3.2` are identical to the `v2.3.1` live-hardware baseline below, refreshed with the GNU AGPL-3.0 + Commercial Dual License, bundled `NOTICE`, and updated in-app updater/installer license notices.)*

This report separates **Automated Software & Live-Hardware Proofs** (verified locally on Windows 11 x64) from **Interactive In-Game Checks** (which require launching a game and verifying live gameplay feel).

---

## 1. Host Environment & Live Hardware Probed

- **OS:** Windows 11 Build `26300` (**Per-App WASAPI Process Loopback Supported:** `true`, threshold `>= 20348`)
- **Toolchains:** Rust `1.100.1` (`stable-x86_64-pc-windows-msvc`, Edition 2024), Flutter `3.50.1` (`Dart 3.14.0`), MSVC Build Tools (`x64`), Inno Setup `6.7.3`
- **WHQL Kernel Drivers & Components Verified Live (`pulsepad-hil.exe components` & `driver-probe` — v2.3.1):**
  - **Offline Component Inventory (`pulsepad-hil.exe components`):** Accurately detects `PulsePad Studio 2.3.1` (`Installed` vs. `Portable`), `ViGEmBus 1.22.0` (`uninstallable=true`, MSI ProductCode verified), `HidHide 1.5.230` (`uninstallable=true`, MSI ProductCode verified), and `Microsoft Visual C++ x64 Runtime 14.52.37029` (`UpToDate`, `uninstallable=false`) strictly offline from Windows Registry (64-bit & 32-bit views).
  - **ViGEmBus `1.22.0`** (WHQL signed, direct clean-room overlapped IOCTL client): Connectable (`IOCTL_VIGEM_CHECK_VERSION`) = `true`; live **Virtual Xbox 360 (`lane=X1`)** plugged & **`10/10` neutral updates OK**; live **Virtual USB DualShock 4 (`lane=DS1`, `extended_ex=true` 71 B `DS4_SUBMIT_REPORT_EX` via `IOCTL_DS4_SUBMIT_REPORT`)** plugged & **`10/10` neutral updates OK**.
  - **HidHide `1.5.230.0`** (WHQL signed, single-handle exclusive discipline): **`Installed=true | Busy=false | Active=true | InverseWL=false | CloakedCount=0`**; live crash-journal recovery (`hidhide_session.json`) and clean `WM_CLOSE` teardown verified restoring `CloakedCount=0` across 2 attached Bluetooth pads.
  - **Zero unsigned drivers, zero Test Signing Mode, zero VB-Cable, zero `usbip-win2`, zero `vigem-client`, zero `winapi`.**
- **Live Physical Controllers Verified (`pulsepad-hil.exe probe` & `input-soak 3`):**
  - `#0 DualSense Wireless Controller` — Bluetooth (`VID=0x054C PID=0x0CE6`, `In=78B Out=547B Feat=547B`, `FW hw=0x00000917 fw=0x010D000A update=0x0641`, `Contention=false []`, **`IMUCal=true`**, **`815` valid frames @ `271.4 Hz`, `0` rejected frames**, hardware MAC redacted as `02:00:00:00:00:01`).
  - `#1 DualShock 4 (v2)` — Bluetooth (`VID=0x054C PID=0x09CC`, `In=547B Out=547B Feat=64B`, `Contention=false []`, **`IMUCal=true`**, hardware MAC redacted as `02:00:00:00:00:02`).
  - USB DualSense (`In=64B Out=48B Feat=64B`) and DualShock 4 USB `0x02` interleaved / BT `0x05` grouped IMU calibration verified in hardware probe & `pulsepad-protocol` unit tests.

---

## 2. Live Acoustic Loopback Verification (DualSense Bluetooth Audio)

Verified via `pulsepad-hil.exe audio-verify` on the `0x36` Opus/ASRC pipeline, driving the DualSense built-in speaker over Bluetooth while analyzing the DualSense's own built-in microphone (`0x31` mSBC input stream) **100% in RAM** with a zeroizing FFT tone-continuity detector (zero disk recording; RAII + `Ctrl+C` guard re-mutes the mic on every exit path):

| Protocol & Pipeline | Measured Peak Pitch | 440 Hz SNR (Avg / Min) | Frame Continuity | Packet Pacing (`dt p50` / `p95`) | HID Write Latency (`p50` / `p95`) | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| **`0x36` (`0x40`/`0x30`/`0x02`) @ `10.667 ms`** (`0x31` audio-only prime -> `0x32` prime -> 8 paced preroll -> closed-loop stateful cubic `512->480` + Opus CBR `complexity=0`) | **`440.0 Hz`** (target `440.0 Hz`) | **`+17.7 dB` avg / `+11.7 dB` min** *(room noise floor; prior quiet-room baseline `+26.3 / +20.6 dB`)* | **`75 / 75 (100.0%)`** | **`10.68 ms` / `11.07 ms`** | **`0.84 ms` / `1.16 ms`** (`374` writes) | **PASS** |

### Live Bluetooth `0x36` State & Lighting Hardware Proof (`pulsepad-hil.exe lighting-verify` — v2.3.1)

Verified live against connected DualSense BT (`FW update=0x0641`) that `0x36` combined frames carrying the `0x90` hardware state TLV actuate LEDs and adaptive triggers while audio streaming is active (even when bass haptics are disabled):
- Baseline hardware readback: `trigger_status (L, R) = (9, 9)`.
- After `0x36` (`0x90` TLV Cyan RGB + L2 Continuous + silent `0x96` Opus audio): **`write = Ok(689 us)`** -> hardware readback flipped to **`trigger_status (L, R) = (0, 9)`**.
- After `0x36` (`0x90` TLV Arctic White + L2 Off): **`write = Ok(722 us)`** -> hardware readback returned to **`trigger_status (L, R) = (9, 9)`** (**PASS**).

---

## 3. Release Runtime, Packaging & Torture Verification (`pulsepad_studio.exe` v2.3.1 — Extracted Portable Zip & Installer)

Executed directly against the packaged **`PulsePad-Studio-Windows-x64.zip`** extracted outside the repo with stripped `PATH` (`%SYSTEMROOT%\System32;%SYSTEMROOT%`), isolated temporary `LOCALAPPDATA`, and a live wireless Bluetooth DualSense (`FW 0x0641`), plus silent per-user install/uninstall verification of **`PulsePad-Studio-Windows-x64-Setup.exe`**:

| Gate | Measured Result | Verdict |
| --- | --- | --- |
| **Hermetic Portable Zip Manifest & `SHA256SUMS.txt`** | All required runtime + legal entries present, `0` `.pdb`/`.lib` leaks, stripped-`PATH` `pulsepad-hil.exe --help`, `probe`, `components`, `lighting-verify`, and `audio-verify` exit `0` | **PASS** |
| **Silent Per-User Installer & Uninstaller (`Setup.exe`)** | Install exit `0` (no Admin UAC), `/VERYSILENT` verified NOT launching GUI (`0` `pulsepad_studio` processes), installed `pulsepad-hil.exe components` detects `Install Mode: Installed` (`v2.3.1`), uninstall exit `0` (`INSTALL_DIR_REMAINS=False`), existing `%LOCALAPPDATA%\PulsePadStudio\profiles.json` preserved byte-for-byte | **PASS** |
| **Hermetic Cold Boot (stripped `PATH`)** | **`2307 ms`** default / **`2038 ms`** `--open-components` / **`1142 ms`** `--enable-accessibility` to `PULSEPAD_STUDIO_MAIN_WINDOW` + `FLUTTERVIEW` HWNDs | **PASS** |
| **Multi-DPI Window Icons (`WNDCLASSEXW`)** | `GCLP_HICON != 0` and `GCLP_HICONSM != 0` verified (9-res `16..256 px` `.ico`) | **PASS** |
| **Win32 Accessibility / UIA Event Storm (`1120×` `WM_GETOBJECT`)** | Hammered BOTH `FLUTTERVIEW` and top-level HWND across `OBJID_CLIENT`, `UiaRootObjectId`, positive child node IDs (`1`, `42`, `999`), `OBJID_WINDOW`, and `OBJID_TITLEBAR`: survived `100%`; `FLUTTERVIEW` `nonZero = 0`; **`0` new CrashDumps**, `last_crash.log = NONE` | **PASS** |
| **Opt-in `--enable-accessibility` Launch & Clean Close** | Clean boot (`1142 ms`) + `WM_CLOSE` `ExitCode = 0`; **`0` new CrashDumps** | **PASS** |
| **Single-Instance Focus Guard (unique class + `SendMessageTimeoutW`)** | 2nd launch exited cleanly (`ExitCode = 0`) | **PASS** |
| **Foreground Idle Soak** | **`0.234%` system CPU** (`140.6 ms / 5 s` across 12 logical CPUs), RAM `213.2 MB -> 214.0 MB` | **PASS** |
| **Minimized Idle Soak** | **`0.052%` system CPU** (`31.2 ms / 5 s`), **`0.0 MB` RAM drift** (`214.0 MB -> 214.0 MB`) | **PASS** |
| **Graceful `WM_CLOSE` Teardown, Persistence & HidHide Recovery** | `ExitCode = 0`, valid `profiles.json` (`schema_version = 2`, `4` profiles), stale crash journal recovered & `CloakedCount = 0`, `0` CrashDumps | **PASS** |

---

## 4. Automated Verification Matrix (v2.3.1)

| Layer | Suite / Gate | Result | Coverage Summary |
| --- | --- | --- | --- |
| **Hygiene & SPDX Policy** | `python scripts/check_repo_hygiene.py` | **PASS (0 leaks)** | Secret/PII/MAC/path scan, workspace crate manifest checks (`7`), permissive SPDX boolean evaluator (`48/48` external Rust crates + `28/28` Dart packages + Material Icons font noticed in `THIRD_PARTY_NOTICES.md`). |
| **Rust Static Analysis** | `cargo clippy --locked --workspace --all-targets -- -D warnings` | **PASS (0 warnings)** | Strict lint gate across all 7 workspace crates. |
| **Core & Profiles** | `pulsepad-core` (`14 tests`) | **PASS (14/14)** | VID/PID classification (Sony + Xbox + Wireless Adapters), monotonic generations, all 11 trigger variants JSON roundtrip, unified DS5/DS4 `LightbarEffect`, per-device profile bindings, NaN/Inf stick & hair-trigger bounds. |
| **Wire Protocols** | `pulsepad-protocol` (`21 tests`) | **PASS (21/21)** | IEEE CRC-32 (`0xA1`/`0xA2`/`0xA3`), `547 B` HIDCLASS padding, all 11 trigger opcodes, DS4 USB `0x02` / BT `0x05` IMU calibration, DS4 `Ds4DirtyFlags`, DualSense `0x31`/`0x36`/`48 B` & `64 B` Edge USB reports, Byte 36 & Byte 6 silicon registers. |
| **Pure-Rust Codecs** | `pulsepad-codecs` (`6 tests`) | **PASS (6/6)** | `rusty-opus 1.2.1` 200 B CBR + NaN survival; `bt-classic-sbc 0.0.5` 109 B `0x9C`; 5.1 LFE NaN isolation; 4th-order Butterworth AA LPF (`48 -> 32 kHz`); **end-to-end stereo L/R isolation (`> 25 dB` separation through 5.1 downmix -> cubic resampler -> DualSense 48 kHz Opus CBR -> decode)**. |
| **Haptics & ERM DSP** | `pulsepad-dsp` (`9 tests`) | **PASS (9/9)** | `10.667 ms` & Bresenham 15:16 cadence, 15 Hz DC-blocker (BT + USB 4-ch), `ErmHapticsEngine` stiction floor / peak-hold, `Spectrum16` 440 Hz alignment, critically damped EWMA micro-ASRC with dynamic `set_target_fill`. |
| **Windows Native & Components** | `pulsepad-win` (`43 tests`) | **PASS (43/43)** | 16-level `CM_Get_Parent` physical filter, Xbox PnP/XInput dedup, clean-room ViGEmBus X360/DS4 mapping, HidHide exclusive lockfile + journal + `REG_MULTI_SZ`, `PcmRing` self-PID feedback block & non-destructive `trim_oldest_to`, BT CoD filter, DSU fractional timestamp, atomic profile persistence, stall-safe `HighResPacer`, DualSense `0x36` dirty-state delivery with haptics off, pause-safe adaptive jitter target, click-free underrun fade, crash-log path/NT/MAC & panic-location sanitizers, plus **9 Component Manager & Self-Updater security tests** (`SemVer4`, HTTPS + redirect allowlist fail-closed, MSI GUID validator, CNG `BCrypt` SHA-256 + `SHA256SUMS.txt` parser, pure-Rust ZIP Central-Directory zip-slip rejection, Portable path guard, offline live `WinVerifyTrust` + exact leaf CN verification, offline 4-component Registry inventory). |
| **Native FFI ABI v4** | `pulsepad-ffi` (`5 tests`) | **PASS (5/5)** | Exact ABI v4 layout (`8 B / 352 B / 3048 B`, 8 slots), two-call exact sizing, thread-local retry cache preventing double execution on `-5`, 256 KiB request cap. |
| **Dart Static Analysis** | `dart analyze --fatal-warnings` | **PASS (0 errors, 0 warnings)** | Static analysis across all Dart models, ABI v4 bindings, persistent worker isolates, ViewModels, and all-pads views. |
| **Flutter & Live DLL Suite** | `flutter test --reporter expanded` (`29 tests`) | **PASS (29/29)** | Domain & 11-variant sealed trigger roundtrip (`8`), live Release `pulsepad_engine.dll` ABI v4 (`3048 B`, 8 slots), non-blocking E-STOP, offline `components_query` & VC++ uninstall fail-closed (`2`), ViewModel lifecycle/auto-fork/fail-closed rollback/component task polling & exit handoff (`10`), scrollable `1..N` 8-pad UI across 4 viewports + `HidHide Busy` + Xbox gating + 12-game Profile Rules Dialog + Component Manager & confirmation dialogs + NaN-safe `StudioSlider` + crash-log PII/MAC sanitizer (`8`), custom app icon PNG integrity & top-bar `ResizeImage` rendering (`1`). |

---

## 5. Recommended In-Game Verification Checklist

| # | Scenario | Action in `pulsepad_studio.exe` | Expected In-Game Outcome |
| --- | --- | --- | --- |
| 1 | **Multi-Pad Independent Routing (2–8 Pads)** | Connect DualSense + DualShock 4 (and optional Xbox pads) -> open **Audio & Haptics** -> tune P1 audio/haptics independently from P2 | Each pad shows its own live card and automatically isolates its profile on first edit; P1 edits never affect P2–P8. |
| 2 | **Resource-Bus Assignment (`X1–X4` + `DS1–DS8`)** | Connect 5+ controllers -> assign 4 to Xbox 360 (`X1–X4`) and remaining Sony pads to Virtual PlayStation 4 (`DS1–DS8`) or Native | Top bar accurately reflects `XInput 4/4`; additional Sony pads operate cleanly on Virtual PS4 with full touchpad and 6-axis gyro. |
| 3 | **Competitive FPS (Wireless BT + HidHide)** | Select **Call of Duty Competitive** (`Virtual Xbox 360`, Hair-Triggers, 3% R-Stick deadzone) -> confirm **Hidden from Games** badge -> launch game | Game sees a single low-latency wired Xbox 360 controller with zero double-input. |
| 4 | **Native USB DualSense Passthrough** | Connect DualSense via USB -> select **Native Only** (default USB audio mirror **Off**) -> launch native DualSense title | Game receives direct USB DualSense adaptive trigger resistance and native 4-channel USB haptics untouched. |
| 5 | **Clean Exit Safety** | Close `pulsepad_studio.exe` while HidHide cloaks are active | PulsePad flushes `profiles.json`, disarms active audio/triggers/rumble, and uncloaks every session-cloaked HidHide device before exiting. |
