# Changelog

All notable changes to **PulsePad Studio** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [2.2.0] - 2026-12-10

### Added
- **8-Slot Resource-Bus Multi-Controller Hub (`P1–P8`):** Full support for up to 8 simultaneous DualSense / DualSense Edge, DualShock 4 (v1 / v2 / USB Wireless Adaptor), and Xbox One / Series X|S / Wired 360 controllers with scrollable `1..N` controller cards and automatic per-pad profile isolation.
- **Uncapped Multi-Pad Bluetooth Audio & Shared WASAPI Hub:** Pure-Rust 48 kHz Opus CBR DualSense BT audio (`0x36` with closed-loop EWMA micro-ASRC) and 32 kHz SBC DualShock 4 BT audio (`0x17` with 4th-order Butterworth anti-aliasing), backed by a shared COM MTA WASAPI capture hub (Windows 11 Per-App Process Loopback or output device capture) and live per-pad wireless congestion telemetry.
- **Full Silicon Hardware Registers & Unified Lightbar Engine:** Unified `Solid`, `Flash`, `Breathe`, `Rainbow`, `Battery Meter`, and `Audio Reactive` lightbar effects across both DualSense and DualShock 4, live game lightbar passthrough, DualSense motor power reduction, voice-coil LPF, HD vs. Classic rumble toggle, hardware mic preamp gain, instant vs. smooth 5-dot player LEDs, and independent DS4 3.5 mm L/R headphone balance.
- **Clean-Room ViGEmBus & Crash-Safe HidHide Integration:** Overlapped IOCTL client supporting Windows XInput (`X1–X4`) and 71-byte Extended Virtual DualShock 4 (`DS1–DS8`), single-handle HidHide cloaking with write-ahead crash recovery (`hidhide_session.json`), and wait-free preemptive **E-STOP**.
- **Toggleable Live Diagnostics Drawer:** Zero-overhead when closed; mounts an all-pads health matrix, stick circularity visualizer, 2-finger touchpad canvas, 6-axis IMU horizon, motor bench, and test tone tools on demand.
- **Windows x64 Release Packaging & Custom App Icon:** Custom multi-resolution Obsidian Studio app icon (`16..256 px` `.ico` + `WNDCLASSEXW` multi-DPI icon loading), per-user Inno Setup 6 installer (`PulsePad-Studio-Windows-x64-Setup.exe`), self-contained Portable Zip (`PulsePad-Studio-Windows-x64.zip`), `SHA256SUMS.txt`, deterministic repository hygiene/SPDX gate, and automated Windows CI & Release workflows.

[2.2.0]: https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases/tag/v2.2.0
