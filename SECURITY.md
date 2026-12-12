# Security Policy

## Supported versions

Security fixes are applied to the current `2.3.x` release series.

## Reporting a vulnerability

Please do not open a public GitHub issue for security bugs. Report them privately via [GitHub Security Advisories](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/security/advisories/new) with:

- The PulsePad Studio version and Windows build (`winver`)
- Which part is affected (Rust engine, `pulsepad_engine.dll` FFI, Win32 runner, updater/driver installer, ViGEmBus/HidHide client, or local UDP server)
- Steps to reproduce (with personal paths and Bluetooth MAC addresses redacted)

## Network, driver & local port boundaries

- PulsePad Studio makes no background network connections and sends no telemetry.
- Outbound HTTPS requests happen only when you click *Check for Updates*, *Install*, or *Update* under **Devices & System -> Components, Drivers & Updates**, using Windows `WinHTTP` (`TLS 1.2+`, cookies disabled, capped redirects) restricted to `api.github.com`, `github.com`, `release-assets.githubusercontent.com`, `objects.githubusercontent.com`, `aka.ms`, and `download.visualstudio.microsoft.com`.
- Self-update archives are checked against `SHA256SUMS.txt` from the matching GitHub Release before extraction/execution (note that community builds of PulsePad Studio itself are not Authenticode-signed). Third-party installers (ViGEmBus, HidHide, VC++ x64) are verified with `WinVerifyTrust` against expected signer CNs (`Nefarius Software Solutions e.U.` or `Microsoft Corporation`) before UAC elevation.
- The local Cemuhook DSU motion server (`127.0.0.1:26760`) and local haptic cue receiver (`127.0.0.1:17421`) bind only to `127.0.0.1` (`SO_EXCLUSIVEADDRUSE`) and drop non-loopback packets.
- ViGEmBus (`v1.22.0`) and HidHide (`v1.5.230.0`) are optional user-installed WHQL drivers accessed over standard `DeviceIoControl` handles, with hidden device state recorded in `%LOCALAPPDATA%\PulsePadStudio\hidhide_session.json` so pads can be unhidden after an unexpected exit.
