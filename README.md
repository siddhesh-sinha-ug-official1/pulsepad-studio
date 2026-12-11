<div align="center">
  <img src="assets/icon/pulsepad_icon.png" alt="PulsePad Studio Icon" width="112" height="112" />
  <h1>PulsePad Studio</h1>
  <p>
    An offline-by-default (zero telemetry, zero background traffic), low-latency <strong>Windows x64 Multi-Controller Hub</strong> (Flutter + Rust) for
    <strong>Sony DualSense / DualSense Edge</strong>, <strong>DualShock 4</strong>, and <strong>Xbox</strong> controllers
    over Bluetooth, USB, and Xbox Wireless Adapters — supporting up to <strong>8 simultaneous controllers</strong>,
    plus a built-in <strong>Component Package Manager &amp; Verified In-Place Self-Updater</strong>.
  </p>
  <p>
    <a href="https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/actions/workflows/windows-ci.yml"><img src="https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/actions/workflows/windows-ci.yml/badge.svg" alt="Windows CI" /></a>
    <a href="https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/latest"><img src="https://img.shields.io/github/v/release/siddhesh-sinha-ug-official1/pulsepad-studio?label=Release&color=00C2FF" alt="Latest Release" /></a>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0F141C" alt="Windows 10/11 x64" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0%20%2B%20Commercial-00C2FF" alt="License: GNU AGPL-3.0 + Commercial Dual License" /></a>
  </p>
</div>

---

## Screenshots

### Multi-Controller Controls Studio (`1..N` Scrollable Cards)
![PulsePad Studio Controls View](docs/screenshots/controls-studio.png)
*Live DualSense and DualShock 4 cards with interactive controller silhouettes, per-pad profile isolation, 1:1 button remapping, stick curves, hair-triggers, and adaptive triggers.*

### Wireless Audio & Phase-Aligned Haptics | Lighting & Live Diagnostics
| Audio & Haptics Hub | Lighting + Docked Live Diagnostics |
| :---: | :---: |
| ![PulsePad Studio Audio & Haptics](docs/screenshots/audio-haptics.png) | ![PulsePad Studio Lighting & Diagnostics](docs/screenshots/lighting-diagnostics.png) |

### Built-In Component Package Manager & Verified Self-Updater
![PulsePad Studio Component Manager](docs/screenshots/components-updates.png)
*Offline-by-default inventory of PulsePad Studio (Installed/Portable), ViGEmBus, HidHide, and VC++ x64 Runtime, with explicit user-triggered update checks, Authenticode/SHA-256 verification, in-place self-updates, and fail-closed HidHide uninstall protection.*

---

## Supported Hardware & Driver Modes

### Supported Controllers (Up to 8 Simultaneous Pads)

| Controller Family | Transport | Capabilities |
| --- | --- | --- |
| **DualSense & DualSense Edge** (`PID 0x0CE6` / `0x0DF2`) | Bluetooth & USB | 1:1 controls + Edge paddles, 2-finger touchpad, calibrated 6-axis IMU, all 11 adaptive trigger modes, 48 kHz Opus BT audio (`0x36`), 48 kHz voice-coil bass haptics, unified lightbar effects, 5-dot player LEDs, silicon power/LPF/mic-gain registers |
| **DualShock 4** (v1 / v2 / USB Wireless Adaptor) | Bluetooth & USB | 1:1 controls, 2-finger touchpad, calibrated 6-axis IMU, 32 kHz SBC BT audio (`0x17`), physics-calibrated ERM bass rumble engine, hardware flash & unified lightbar effects, independent 3.5 mm L/R headphone balance |
| **Xbox One / Series X\|S / Wired 360** | Bluetooth, USB & Xbox Wireless Adapter | Native Windows XInput passthrough (`NativeOnly` — zero duplicate virtual pads), live input/battery telemetry, physics-calibrated rumble scaling |

### Optional Driver Matrix (Zero Drivers Required for Native Mode)

| Setup Tier | Required Drivers | What Works |
| --- | --- | --- |
| **Native Passthrough (`NativeOnly`)** | **None (0 drivers)** | Direct controller input, Bluetooth audio & voice-coil/ERM haptics, DualSense adaptive triggers, lighting, touchpad-as-mouse, gyro aiming, native USB DualSense games (*Black Ops Cold War*, etc.), and physical Xbox controllers. |
| **Virtual Gamepad Output** | Optional WHQL **ViGEmBus** | Exposes PlayStation controllers to any Windows game as wired **Xbox 360 (`X1–X4`, 4-lane Windows XInput limit)** or **Virtual USB DualShock 4 (`DS1–DS8`, up to 8 lanes with touchpad, gyro, and game rumble/lightbar feedback)**. |
| **Double-Input Cloaking** | Optional WHQL **ViGEmBus + HidHide** | Hides the raw physical PlayStation pad from games while keeping it visible to PulsePad Studio, preventing double-input conflicts in games that read both DirectInput/HID and XInput. |

---

## Installation Guide (Windows 10 / 11 x64)

> **System Requirements:** Native **Windows 10 or Windows 11 (x64)** (Windows on ARM64 is unsupported for optional virtual kernel drivers). Requires the [Microsoft Visual C++ Redistributable (x64)](https://aka.ms/vs/17/release/vc_redist.x64.exe) (already present on most Windows gaming PCs; requires Admin UAC if you need to install it).

### Option A: Windows Installer (Recommended)

1. Go to [**GitHub Releases**](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/latest) and download **`PulsePad-Studio-Windows-x64-Setup.exe`** and **`SHA256SUMS.txt`**.
2. Verify the SHA-256 checksum (see [Verify Checksums](#verify-sha-256-checksums)).
3. Run `PulsePad-Studio-Windows-x64-Setup.exe` — installs per-user into `%LOCALAPPDATA%\Programs\PulsePad Studio` with **no Administrator UAC prompt**, creates a Start Menu shortcut (plus optional Desktop shortcut and optional first-launch **Open Component & Driver Manager** checkbox), warns if Microsoft Visual C++ x64 Runtime is missing, and preserves your saved profiles on upgrades.

### Option B: Portable Zip Archive

1. Download **`PulsePad-Studio-Windows-x64.zip`** and **`SHA256SUMS.txt`** from [**GitHub Releases**](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/latest).
2. Verify the SHA-256 checksum. *(Optional: right-click the `.zip` -> **Properties** -> check **Unblock** -> **OK** to clear Mark-of-the-Web warnings on extracted files.)*
3. Right-click the `.zip` -> **Extract All...** into a normal user folder (for example, `C:\Users\<You>\Apps\PulsePadStudio`).
   - Do **not** launch `pulsepad_studio.exe` directly from inside File Explorer's `.zip` preview (adjacent DLLs and `data\` will fail to load).
   - Do **not** extract into protected system folders like `C:\Program Files`.
4. Launch `pulsepad_studio.exe` from the extracted folder.
   - *"Portable"* means no installer or Start Menu entries; user profiles are still stored in `%LOCALAPPDATA%\PulsePadStudio\profiles.json` so switching between Portable and Installer keeps your configuration intact.

### Verify SHA-256 Checksums

Open PowerShell in your `Downloads` folder (Windows 11: Right-Click -> *Open in Terminal*; Windows 10: Shift + Right-Click -> *Open PowerShell window here*) and run:

```powershell
$file = "PulsePad-Studio-Windows-x64-Setup.exe" # or PulsePad-Studio-Windows-x64.zip
$actual = (Get-FileHash ".\$file" -Algorithm SHA256).Hash.ToLowerInvariant()
$expected = ((Get-Content .\SHA256SUMS.txt | Select-String -SimpleMatch $file).Line -split '\s+')[0].ToLowerInvariant()
Write-Output "Actual:   $actual"
Write-Output "Expected: $expected"
if ($actual -eq $expected) { Write-Output "MATCH (Verified)" } else { Write-Error "MISMATCH — delete the file immediately!" }
```

### Windows SmartScreen & Smart App Control Note

PulsePad Studio releases are compiled transparently by GitHub Actions CI without a paid commercial code-signing certificate:
- **Browser download warning:** Edge/Chrome may flag unsigned `.exe` files (*"isn't commonly downloaded"*). Choose **Keep -> Keep anyway** only after confirming you are on `github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases`.
- **Windows SmartScreen:** Verify `SHA256SUMS.txt` first, then select **More info -> Run anyway**.
- **Windows 11 Smart App Control (Enforcement Mode):** Fresh Windows 11 installations with Smart App Control locked to *On* block all unsigned desktop executables without a bypass button. If affected, build locally from source or check Windows Security -> *App & browser control* -> *Smart App Control* settings.

---

## First-Launch Quick Start

1. **Connect your controller(s)** via Bluetooth or USB.
2. **Launch PulsePad Studio** (to enable the Windows UI Automation accessibility tree for screen readers, launch `pulsepad_studio.exe --enable-accessibility`).
3. Confirm your controller card appears under **Controls** (`P1`, `P2`, ... up to `P8`).
4. Pick a **Game Output Mode** per pad (`Xbox 360`, `PlayStation 4`, or `Native Only`) and tune sticks, hair-triggers, adaptive triggers, audio routing, or lightbar effects. Editing any pad sharing a preset automatically forks an isolated per-device profile so `P1` edits never alter `P2–P8`.
5. Launch your game. Use the top-bar **Diagnostics** drawer anytime to inspect live stick circularity, touchpad coordinates, IMU tilt, and write latency (0% UI overhead when closed).

---

## Optional WHQL Driver Setup & Built-In Component Manager

PulsePad Studio itself runs without Administrator rights and makes **zero background network requests**. Open **Devices & System -> Components, Drivers & Updates** inside PulsePad Studio (or check **Open Component & Driver Manager on first launch** during Setup) to:

- Inspect exact locally installed versions and live health for **PulsePad Studio** (`Installed` vs. `Portable`), **ViGEmBus**, **HidHide**, and **Microsoft Visual C++ x64 Runtime** offline from the Windows Registry.
- Click **Check for Updates** on demand to check official GitHub Releases over HTTPS (`TLS 1.2+`, closed 6-host allowlist; zero telemetry).
- **Install, Update, or Uninstall** optional WHQL drivers directly with mandatory confirmation dialogs, `FILE_SHARE_READ`-locked Authenticode verification (`Nefarius Software Solutions e.U.` / `Microsoft Corporation`), automatic temporary unplugging of active virtual gamepads during ViGEmBus maintenance, and a fail-closed HidHide pre-uninstall safety gate that uncloaks PulsePad's session devices first and refuses removal if HidHide is `Busy` or any third-party cloaked devices remain.

> Installing or removing optional third-party kernel drivers (**ViGEmBus** / **HidHide**) **requires Administrator privileges (UAC)**, and **HidHide requires a Windows reboot** before cloaking takes effect.

If you prefer installing drivers manually instead of using the in-app Component Manager:

1. **ViGEmBus (Virtual Xbox 360 & USB DualShock 4 Output):**
   - Download the official WHQL-signed installer from [**nefarius/ViGEmBus `v1.22.0`**](https://github.com/nefarius/ViGEmBus/releases/tag/v1.22.0).
   - *Note:* Nefarius archived upstream ViGEmBus development at `v1.22.0`, but `v1.22.0` remains WHQL-signed and functional on Windows 10/11 x64.
2. **HidHide (Optional Double-Input Cloaking):**
   - Download the official WHQL-signed installer from [**nefarius/HidHide `v1.5.230.0`**](https://github.com/nefarius/HidHide/releases/tag/v1.5.230.0) and **reboot Windows** after installation.
   - Open **HidHide Configuration Client** -> **Applications** tab and add PulsePad Studio so it can always see your physical pads:
     - **Installer path:** `%LOCALAPPDATA%\Programs\PulsePad Studio\pulsepad_studio.exe`
     - **Portable path:** `<YourExtractedFolder>\pulsepad_studio.exe` *(do not move the folder after allow-listing, or re-add the new path)*
   - *(Optional: if you also want to run `pulsepad-hil.exe probe` while pads are cloaked, add `pulsepad-hil.exe` to the Applications tab too.)*
   - **Important:** Close **HidHide Configuration Client** afterwards (HidHide allows only one exclusive control handle at a time; leaving the client open puts PulsePad Studio into `Busy (In Use)` state). On a fresh HidHide install, activate shielding once via PulsePad Studio -> **Devices & System -> Enable Shield** (or a pad card's **Hide** toggle).
   - **How PulsePad Studio manages cloaking:** When HidHide is installed and active, PulsePad Studio ensures its own visibility on startup, automatically cloaks connected PlayStation controllers when a profile uses Virtual Xbox 360 / Virtual PS4 mode (leaving `NativeOnly` pads uncloaked), records active cloaks in `%LOCALAPPDATA%\PulsePadStudio\hidhide_session.json`, and automatically uncloaks them on exit (or recovers and uncloaks them on the next launch if power loss/crash occurs).

### Controller Invisible to Windows or Games? (HidHide Emergency Recovery)

If a hard crash, Task Manager kill, or moved Portable folder ever leaves a controller hidden from games:
1. Open **HidHide Configuration Client** from the Windows Start Menu.
2. Go to the **Devices** tab and uncheck all controllers (or uncheck **Enable device hiding**).
3. Disconnect and reconnect the controller (unplug USB or turn Bluetooth pad off/on).

### Avoiding Conflicts (Steam Input, DS4Windows, DualSenseX)

- **Steam Input:** When using Virtual Xbox 360 or Virtual PS4 output, disable Steam Input for PlayStation controllers (*Steam -> Settings -> Controller -> PlayStation Controller Support -> Not Enabled*, or per-game *Properties -> Controller -> Disable Steam Input*) to prevent double-remapping.
- **Other Remappers & HidHide Client:** Do not run **DS4Windows**, **DualSenseX**, **PlayStation Accessories**, or leave **HidHide Configuration Client** open at the same time as PulsePad Studio — competing exclusive HID/HidHide handles cause dropped inputs or `Busy (In Use)` HidHide states.

### Upgrading & Clean Uninstall

- **In-Place Self-Updates (Installed & Portable):** Open **Devices & System -> Components, Drivers & Updates** and click **Check for Updates**. When a newer official release is found, click **Update to vX.Y.Z** to download over HTTPS, verify its SHA-256 digest against `SHA256SUMS.txt`, flush profiles and uncloak HidHide cleanly, apply the update in place (silent per-user installer for Installed mode; ZIP-validated transactional backup/swap/rollback for Portable mode), and relaunch automatically. Your profiles in `%LOCALAPPDATA%\PulsePadStudio\profiles.json` are preserved.
- **Uninstall PulsePad Studio:** Click **Uninstall App** inside **Devices & System -> Components, Drivers & Updates** (Installed mode), use **Windows Settings -> Apps -> Installed apps -> PulsePad Studio**, or delete the Portable folder. Saved profiles (`%LOCALAPPDATA%\PulsePadStudio`) and system drivers are preserved unless removed separately.
- **Uninstall HidHide / ViGEmBus:** Use the **Uninstall** button inside **Devices & System -> Components, Drivers & Updates** (which runs automatic pre-uninstall HidHide uncloaking and blocks removal if any hidden devices remain) or uninstall from **Windows Settings -> Apps** after unchecking all devices in **HidHide Configuration Client**, then reboot Windows.

---

## Anti-Cheat & 1:1 Competitive Integrity Policy

PulsePad Studio implements strictly **1:1 controller input translation and hardware configuration** — zero macros, zero rapid-fire, zero anti-recoil, zero scripting, zero kernel-memory inspection, zero unsigned drivers, and zero Test-Signing Mode.

> **Important Disclaimer:** PulsePad Studio is an independent tool and is **not** officially whitelisted or endorsed by any anti-cheat vendor. Some strict kernel anti-cheats (e.g., Riot Vanguard, EA Javelin/EAAC, RICOCHET, or specific EAC configurations) may restrict or block systems running virtual input/hiding drivers (**ViGEmBus** / **HidHide**) regardless of 1:1 behavior. Installing and using optional virtual drivers is at your own risk under each game's Terms of Service. For titles with strict kernel anti-cheats, use zero-driver **`NativeOnly`** mode.

---

## Key Capabilities

- **8-Slot Resource-Bus Hub (`P1–P8`):** Scrollable `1..N` side-by-side cards across Controls, Audio & Haptics, Lighting, and Devices & System, with explicit OS bus tracking (`XInput X1–X4`, `Virtual DS4 DS1–DS8`, `NativeOnly`, uncapped `BT Audio 1..8` with per-pad link congestion detection, and 4 dynamic loopback Cemuhook DSU motion lanes).
- **Wireless Audio & Tactile DSP:** Pure-Rust true-stereo (`> 25 dB` L/R isolation) DualSense 48 kHz Opus CBR (`0x36`, verified `440.0 Hz`, `100.0%` continuity, `0.84 ms` p50 write) and DualShock 4 32 kHz SBC (`0x17`) over Bluetooth with MMCSS `"Pro Audio"` threads and adaptive low-latency jitter buffering, shared COM MTA WASAPI capture hub (Windows 11 Per-App Process Loopback or explicit device capture — zero VB-Cable), DC-blocked 48 kHz voice-coil bass haptics, and physics-calibrated ERM rumble for DS4/Xbox.
- **Full Silicon Hardware Registers & Lightbar Engine:** All 11 DualSense adaptive trigger modes (including 10-zone resistance/vibration editors), unified lightbar effects (`Solid`, `Flash`, `Breathe`, `Rainbow`, `Battery Meter`, `Audio Reactive`) across DualSense & DS4, live game lightbar passthrough, silicon motor power reduction, voice-coil LPF, HD vs. Classic rumble, hardware mic preamp gain, and independent DS4 3.5 mm L/R headphone balance.
- **Low-Overhead Desktop Engineering:** Wait-free ABI v4 snapshot (`3048 B`), toggleable Diagnostics drawer (`0%` UI cost when closed; measured `0.234%` foreground / `0.052%` minimized CPU with live Bluetooth DualSense and `0.0 MB` minimized RAM drift), MMCSS `"Games"` low-latency input workers, preemptive wait-free **E-STOP**, built-in Component Package Manager & verified in-place self-updater, and offline-by-default execution with zero telemetry.

---

## Build from Source (Developers)

### Prerequisites (Windows 10 / 11 x64)

- **Flutter SDK `3.50.1`** (`Dart 3.14.0`, `>= 3.14.0 < 4.0.0`) with Windows desktop enabled
- **Rust Toolchain** (`stable-x86_64-pc-windows-msvc`, Edition 2024, verified on `1.100.1`)
- **Visual Studio 2022 / 2026 Build Tools** (*Desktop development with C++*)
- **Python `>= 3.11`** (stdlib only, for the hygiene & SPDX license gate)
- *Optional for compiling the `.exe` installer locally:* **Inno Setup 6** (`>= 6.3.0`)

### Build, Verify & Package

```powershell
# 1. Deterministic repository hygiene, PII & Rust/Dart SPDX license gate
python scripts/check_repo_hygiene.py

# 2. Rust static analysis, workspace unit tests (98 tests across 7 crates) & native Release binaries
cd native
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked --release --package pulsepad-ffi --package pulsepad-hil

# 3. Flutter locked dependencies, static analysis, full test suite (29 tests) & Windows Release build
cd ..
flutter pub get --enforce-lockfile
dart analyze --fatal-warnings
flutter test --reporter expanded
flutter build windows --release

# 4. Package Portable Zip (+ Setup.exe if Inno Setup 6 is installed) & verify SHA256SUMS.txt
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package_windows_release.ps1
```

---

## Troubleshooting & Reporting Bugs

- **Missing `VCRUNTIME140.dll` or `MSVCP140.dll`:** Install the official [Microsoft Visual C++ Redistributable (x64)](https://aka.ms/vs/17/release/vc_redist.x64.exe) (requires Admin UAC).
- **Local Crash Log:** If PulsePad Studio ever encounters an unexpected Win32, Rust, or Flutter fault, it disarms hardware via atomic `E-STOP` and appends a local fault record (capped at 32 KiB) to `%LOCALAPPDATA%\PulsePadStudio\last_crash.log`. Review it for privacy before attaching it to a public bug report.
- **Diagnostic CLI (`pulsepad-hil.exe`):** Every release bundles `pulsepad-hil.exe`, a standalone hardware and driver diagnostic CLI (`probe` is strictly read-only; `driver-probe` briefly verifies neutral virtual ViGEmBus devices and inspects HidHide read-only; `lighting-verify` verifies live DualSense BT `0x36` LED/trigger register actuation). Run the commands matching your install method:

```powershell
# If installed via Windows Installer:
& "$env:LOCALAPPDATA\Programs\PulsePad Studio\pulsepad-hil.exe" probe
& "$env:LOCALAPPDATA\Programs\PulsePad Studio\pulsepad-hil.exe" components
& "$env:LOCALAPPDATA\Programs\PulsePad Studio\pulsepad-hil.exe" driver-probe

# If using the Portable Zip (run from inside your extracted folder):
.\pulsepad-hil.exe probe
.\pulsepad-hil.exe components
.\pulsepad-hil.exe driver-probe
```

> **Privacy Reminder Before Pasting Logs:** Before attaching CLI output or `%LOCALAPPDATA%\PulsePadStudio\last_crash.log` to a public GitHub issue, review and redact any Windows username in file paths (e.g., `C:\Users\Alex\...` -> `C:\Users\<USER>\...`) and replace real Bluetooth MAC addresses (e.g., `AA:BB:CC:DD:EE:FF` -> `XX:XX:XX:XX:XX:XX`).

---

## Reach Out & Maintainer Contact

- **Bug Reports, Feature Requests & Hardware Compatibility:** Open a structured issue via [**GitHub Issues**](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues/new/choose).
- **Commercial Dual-Licensing & Collaboration Inquiries:** For proprietary/closed-source integration, commercial gaming hardware bundling, or collaboration inquiries, email [**`siddhesh.sinha.ug.official1@gmail.com`**](mailto:siddhesh.sinha.ug.official1@gmail.com) or open a [**Commercial Licensing / Collaboration Inquiry**](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues/new/choose).
- **Security Vulnerabilities:** Report privately via [**GitHub Private Vulnerability Reporting**](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/security/advisories/new) — see [`SECURITY.md`](SECURITY.md).
- **Maintainer:** Siddhesh Sinha ([@siddhesh-sinha-ug-official1](https://github.com/siddhesh-sinha-ug-official1))

---

## Documentation, License & Third-Party Notices

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — 8-slot resource-bus topology, ABI v4 contract (`3048 B`), security model, and ADRs
- [`docs/HARDWARE_VALIDATION_MATRIX.md`](docs/HARDWARE_VALIDATION_MATRIX.md) — Automated test suite, live Release soak metrics, and hardware validation results
- [`CHANGELOG.md`](CHANGELOG.md) — Release history
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — Bug reporting, pull requests, contributor licensing, and local verification
- [`LICENSE`](LICENSE) & [`NOTICE`](NOTICE) — Dual-licensed under **GNU AGPL-3.0** (free for gamers, personal use, and open-source forks/adaptations that preserve [`NOTICE`](NOTICE), prominently credit **Siddhesh Sinha (`@siddhesh-sinha-ug-official1`)**, and share full source under AGPL-3.0) **OR** a separate **Commercial License** (email [`siddhesh.sinha.ug.official1@gmail.com`](mailto:siddhesh.sinha.ug.official1@gmail.com) for closed-source/commercial products or hardware bundling)
- [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) — Full SPDX audit and license texts for all **48 external Rust crates**, **28 Dart/Flutter packages**, and Google Material Design Icons (`0` copyleft dependencies)
