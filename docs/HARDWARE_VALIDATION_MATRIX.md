# Hardware & Test Notes (v2.3.2)

*(Runtime binaries in `v2.3.2` match `v2.3.1`, updated with GNU AGPL-3.0 licensing and bundled `NOTICE` files.)*

## Local test environment

Tested on Windows 11 x64 (Build `26300`, per-app WASAPI loopback supported) with Rust `1.100.1`, Flutter `3.50.1` (`Dart 3.14.0`), MSVC x64 Build Tools, and Inno Setup `6.7.3`:

- Drivers tested via `pulsepad-hil.exe components` and `driver-probe`:
  - `ViGEmBus 1.22.0`: virtual Xbox 360 (`X1`) and extended 71-byte virtual DualShock 4 (`DS1`) connect and update checks passed.
  - `HidHide 1.5.230.0`: device hiding, `hidhide_session.json` crash-recovery unhide, and clean exit unhide verified across 2 Bluetooth controllers.
- Physical controllers tested via `pulsepad-hil.exe probe`, `input-soak`, `audio-verify`, and `lighting-verify`:
  - Sony DualSense (`VID=0x054C PID=0x0CE6`, Bluetooth & USB, FW `0x0641`): ~271 Hz Bluetooth input polling, IMU calibration readback, `0x36` 48 kHz Opus Bluetooth speaker tone continuity (`440.0 Hz`, `75/75` frames, `0.84 ms` median HID write), and `0x36` (`0x90` TLV) simultaneous LED + adaptive trigger updates while audio is active.
  - Sony DualShock 4 v2 (`VID=0x054C PID=0x09CC`, Bluetooth & USB): `547 B` Bluetooth reports and IMU calibration readback.

## Automated test suites

| Check | Command | Summary |
| :--- | :--- | :--- |
| Repo hygiene & SPDX audit | `python scripts/check_repo_hygiene.py` | Scans for stray paths/MACs/secrets and checks `THIRD_PARTY_NOTICES.md` against all 48 external Rust crates and 28 Dart packages. |
| Rust lints | `cargo clippy --locked --workspace --all-targets -- -D warnings` | Zero warnings across all 7 workspace crates. |
| Rust unit tests | `cargo test --locked --workspace` | 98 unit tests across `pulsepad-core` (14), `pulsepad-protocol` (21), `pulsepad-codecs` (6), `pulsepad-dsp` (9), `pulsepad-win` (43), and `pulsepad-ffi` (5). |
| Dart analyzer & Flutter tests | `dart analyze --fatal-warnings` & `flutter test` | 29 widget, ViewModel, and live `pulsepad_engine.dll` ABI v4 (`3048 B`) tests. |
| Release packaging smoke | `scripts/package_windows_release.ps1` | Builds portable `.zip`, per-user `Setup.exe`, and `SHA256SUMS.txt`; verified ~0.23% foreground / ~0.05% minimized CPU idle usage with a connected Bluetooth DualSense. |

## Manual in-game checks

1. Connect 2+ controllers and edit `P1` settings -> `P1` forks its own device profile without changing `P2`.
2. Connect 5+ controllers -> up to 4 use Xbox 360 (`X1–X4`) while extra PlayStation pads can use Virtual PS4 (`DS1–DS8`) or `Native Only`.
3. Enable Virtual Xbox 360 with HidHide active -> game sees a single Xbox 360 controller with no double input.
4. Switch a USB DualSense to `Native Only` -> native DualSense PC titles control USB haptics and adaptive triggers directly.
5. Close PulsePad Studio while HidHide hiding is active -> `profiles.json` saves, rumble/triggers stop, and hidden pads are unhidden before exit.
