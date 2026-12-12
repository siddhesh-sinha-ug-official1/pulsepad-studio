# Changelog

## [2.3.2] - 2026-12-11

### Changed
- Switched project license to GNU AGPL-3.0 ([`LICENSE`](LICENSE)) with [`NOTICE`](NOTICE) and a separate commercial licensing option (`siddhesh.sinha.ug.official1@gmail.com`).
- Updated `README.md`, `CONTRIBUTING.md`, `THIRD_PARTY_NOTICES.md`, installer EULA (`windows_installer.iss`), `Runner.rc`, `package_windows_release.ps1` (bundling `NOTICE`), and `scripts/check_repo_hygiene.py`.

## [2.3.1] - 2026-12-11

### Fixed
- Fixed DualSense Bluetooth LED, brightness, player-dot, and adaptive trigger updates being skipped when audio streaming (`0x36`) was active with bass haptics turned off (`slot_output.rs`), and cleared latched Virtual DS4 game lightbar colors on user LED changes.
- Fixed wireless audio dropouts during OS scheduling spikes by trimming oldest ring samples instead of clearing the full buffer, raising the WASAPI wait timeout from `12 ms` to `40 ms`, running audio workers under MMCSS `"Pro Audio"`, adding short underrun crossfades, and re-priming Bluetooth streams after repeated HID write timeouts.
- Fixed a Windows `flutter_windows.dll` `AccessibilityBridge` (`WM_GETOBJECT`) crash in `windows/runner/flutter_window.cpp` (with `--enable-accessibility` preserved for screen readers), and added crash logging to `%LOCALAPPDATA%\PulsePadStudio\last_crash.log` with automatic hardware E-STOP on unhandled faults.

### Changed
- Added stereo channel separation tests (`> 25 dB` L/R isolation through 5.1 downmix, resampling, and 48 kHz Opus encode/decode), lowered adaptive jitter-buffer targets (`15 ms` peak on DualSense BT), moved controller input workers to MMCSS `"Games"`, and increased physical Xbox polling from `8 ms` to `4 ms` (`250 Hz`).
- Added `pulsepad-hil.exe lighting-verify` for testing DualSense Bluetooth `0x36` LED and trigger updates.

## [2.3.0] - 2026-12-10

### Added
- Added a **Components, Drivers & Updates** view under **Devices & System** showing locally installed versions of PulsePad Studio (`Installed` / `Portable`), ViGEmBus, HidHide, and VC++ x64 Runtime from the Windows Registry, with an on-demand *Check for Updates* button.
- Added in-app install, update, and uninstall actions for ViGEmBus and HidHide (verifying Microsoft/Nefarius Authenticode signatures before UAC elevation, temporarily unplugging virtual pads during ViGEmBus updates, and uncloaking HidHide session devices before uninstall).
- Added in-place self-updates for both Installed and Portable builds (verifying SHA-256 digests against `SHA256SUMS.txt` before applying updates and relaunching).
- Added `pulsepad-hil.exe components` and an installer warning when VC++ x64 Runtime is missing.

## [2.2.0] - 2026-12-10

### Added
- Multi-controller support for up to 8 connected gamepads (`P1–P8`: DualSense, DualSense Edge, DualShock 4, and Xbox One / Series X|S / 360) with separate per-device profiles.
- Bluetooth speaker/headset audio streaming (`48 kHz` Opus `0x36` on DualSense, `32 kHz` SBC `0x17` on DualShock 4) using WASAPI loopback capture (Windows 11 per-app capture or output device capture).
- DualSense adaptive trigger presets, lightbar modes (`Solid`, `Flash`, `Breathe`, `Rainbow`, `Battery Meter`, `Audio Reactive`), motor power/LPF controls, mic gain, and DS4 L/R headphone balance.
- ViGEmBus virtual Xbox 360 (`X1–X4`) and DualShock 4 (`DS1–DS8`) output, HidHide device hiding with crash recovery (`hidhide_session.json`), and a toggleable live diagnostics drawer.
- Inno Setup 6 per-user installer, portable zip packaging, `SHA256SUMS.txt`, app icon, and Windows GitHub Actions CI.

[2.3.2]: https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/tag/v2.3.2
[2.3.1]: https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/tag/v2.3.1
[2.3.0]: https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/tag/v2.3.0
[2.2.0]: https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/tag/v2.2.0
