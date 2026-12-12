<h1><img src="assets/icon/pulsepad_icon.png" width="38" valign="middle" alt=""> PulsePad Studio</h1>

[![Windows CI](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/actions/workflows/windows-ci.yml/badge.svg)](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/actions/workflows/windows-ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/siddhesh-sinha-ug-official1/pulsepad-studio?label=release)](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/latest)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)

PulsePad Studio is a Windows 10/11 (x64) controller utility for Sony DualSense, DualSense Edge, DualShock 4, and Xbox controllers over USB and Bluetooth.

Like DS4Windows, it can expose PlayStation controllers to PC games as a virtual Xbox 360 or DualShock 4 gamepad through ViGEmBus (and hide the physical pad with HidHide to prevent double inputs), or run without extra drivers in native passthrough mode. It also supports DualSense adaptive triggers, lightbar and player-LED controls, per-controller profiles (up to 8 pads at once), and Bluetooth speaker/headset audio and haptics on DualSense and DualShock 4.

![PulsePad Studio Controls tab](docs/screenshots/controls-studio.png)

| Audio & haptics | Lighting & live diagnostics |
| :---: | :---: |
| ![Audio and haptics settings](docs/screenshots/audio-haptics.png) | ![Lighting and diagnostics drawer](docs/screenshots/lighting-diagnostics.png) |

## Downloads & install

Builds are published on [GitHub Releases](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/latest):

- **Installer (`PulsePad-Studio-Windows-x64-Setup.exe`):** installs under `%LOCALAPPDATA%\Programs\PulsePad Studio` (no Administrator prompt needed) and adds a Start Menu shortcut. Running a newer installer updates in place and keeps your saved profiles.
- **Portable (`PulsePad-Studio-Windows-x64.zip`):** extract to a normal user folder such as `C:\Users\<You>\Apps\PulsePadStudio` and run `pulsepad_studio.exe` (do not run it directly from inside Windows Explorer's zip preview or place it inside `C:\Program Files`). Both builds store profiles in `%LOCALAPPDATA%\PulsePadStudio\profiles.json`.

To check a download against `SHA256SUMS.txt` in PowerShell:

```powershell
Get-FileHash .\PulsePad-Studio-Windows-x64-Setup.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

Note on Windows SmartScreen: release binaries are built by GitHub Actions without a paid code-signing certificate, so Edge/Chrome or SmartScreen may show an "unrecognized app" prompt (`More info -> Run anyway`). On Windows 11 systems with *Smart App Control* locked to enforcement mode, unsigned `.exe` files are blocked by Windows unless built locally from source.

## Requirements

- Windows 10 or Windows 11 (x64)
- [Microsoft Visual C++ 2015–2022 Redistributable (x64)](https://aka.ms/vs/17/release/vc_redist.x64.exe) (usually already installed on gaming PCs)
- A supported controller connected over USB, Bluetooth (Microsoft Bluetooth stack), Sony USB Wireless Adaptor, or Xbox Wireless Adapter
- Optional drivers (only needed for virtual controller emulation; not required for native mode):
  - [ViGEmBus v1.22.0](https://github.com/nefarius/ViGEmBus/releases/tag/v1.22.0) — emulates an Xbox 360 (`X1–X4`) or DualShock 4 (`DS1–DS8`) controller for games without native PlayStation support.
  - [HidHide v1.5.230.0](https://github.com/nefarius/HidHide/releases/tag/v1.5.230.0) — hides the raw PlayStation HID device from games so you don't get double inputs. Requires Administrator rights to install and a Windows reboot before hiding works.
- If you use virtual Xbox 360 or PS4 output, disable **PlayStation Controller Support** in Steam (*Steam -> Settings -> Controller*) so Steam Input doesn't remap the controller a second time, and close DS4Windows, DualSenseX, or the HidHide Configuration Client while PulsePad Studio is running.

You can install ViGEmBus and HidHide manually from the links above, or manage them from **Devices & System -> Components, Drivers & Updates** inside the app (which only connects to GitHub/Microsoft when you click *Check for Updates* or *Install*).

![Drivers and updates tab](docs/screenshots/components-updates.png)

## Supported controllers & features

| Controller | Connection | Supported features |
| :--- | :--- | :--- |
| DualSense & DualSense Edge | USB & Bluetooth | Button remapping (including Edge paddles), stick curves & deadzones, hair triggers, adaptive trigger modes, touchpad, 6-axis gyro (Cemuhook DSU on `127.0.0.1:26760`), lightbar & 5-dot player LEDs, 48 kHz Bluetooth audio (`0x36`) and bass haptics |
| DualShock 4 (v1 / v2 / Sony Wireless Adaptor) | USB & Bluetooth | Button remapping, stick curves & deadzones, hair triggers, touchpad, 6-axis gyro, lightbar effects, 32 kHz Bluetooth audio (`0x17`), L/R headset balance, and rumble scaling |
| Xbox One / Series X\|S / 360 | USB, Bluetooth & Xbox Wireless Adapter | Native XInput passthrough (no duplicate virtual pad created), live battery/input readout, and rumble scaling |

### Notes on anti-cheat & macros

PulsePad Studio only does 1:1 input mapping and hardware settings — there are no macros, rapid-fire scripts, or anti-recoil features. Even so, some kernel anti-cheats (such as Riot Vanguard, EA Javelin, or RICOCHET) may block PCs running virtual gamepad drivers like ViGEmBus or HidHide. For games with native DualSense/Xbox support and strict anti-cheat, stick to `Native Only` output mode with no virtual drivers installed.

## Troubleshooting

- **Controller stopped showing up in games after a crash (HidHide):** PulsePad Studio tracks hidden pads in `%LOCALAPPDATA%\PulsePadStudio\hidhide_session.json` and unhides them on exit or next startup. If a controller ever stays hidden (for example after moving a portable folder), open **HidHide Configuration Client** from the Start Menu, uncheck your controller under **Devices** (or uncheck *Enable device hiding*), and reconnect the pad. Remember to close HidHide Configuration Client afterwards, since HidHide only allows one program to hold its control handle at a time.
- **Missing `VCRUNTIME140.dll` / `MSVCP140.dll`:** install the [VC++ x64 Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe).
- **Screen readers:** launch with `pulsepad_studio.exe --enable-accessibility` to enable Flutter's Windows UI Automation tree.
- **Diagnostics & crash logs:** releases include `pulsepad-hil.exe` (`.\pulsepad-hil.exe probe`, `components`, `driver-probe`) for checking detected controllers and drivers from PowerShell. Unexpected crashes write a local log to `%LOCALAPPDATA%\PulsePadStudio\last_crash.log` — please scrub any Windows username paths or Bluetooth MAC addresses before pasting logs into a GitHub issue.

## Building from source

Requires Flutter `3.50.1` (Windows desktop enabled), Rust stable (`x86_64-pc-windows-msvc`), Visual Studio 2022+ C++ Build Tools, Python `3.11+`, and optionally Inno Setup 6 for building `Setup.exe`:

```powershell
python scripts/check_repo_hygiene.py

cd native
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked --release --package pulsepad-ffi --package pulsepad-hil
cd ..

flutter pub get --enforce-lockfile
dart analyze --fatal-warnings
flutter test --reporter expanded
flutter build windows --release

powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package_windows_release.ps1
```

Internal crate layout and FFI notes are in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), and hardware test notes are in [`docs/HARDWARE_VALIDATION_MATRIX.md`](docs/HARDWARE_VALIDATION_MATRIX.md).

## License & contact

PulsePad Studio is licensed under the **GNU Affero General Public License v3.0** ([`LICENSE`](LICENSE) and [`NOTICE`](NOTICE)) — free to use, modify, and redistribute under AGPL-3.0 while preserving [`NOTICE`](NOTICE) and attribution to Siddhesh Sinha (`@siddhesh-sinha-ug-official1`). Third-party crate and package notices are listed in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

For bug reports or hardware compatibility notes, open an issue on [GitHub Issues](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues). For commercial licensing inquiries (closed-source bundling without AGPL-3.0 obligations), email `siddhesh.sinha.ug.official1@gmail.com`. Security issues can be reported privately via [`SECURITY.md`](SECURITY.md).
