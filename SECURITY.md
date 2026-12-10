# Security Policy

## Supported Versions

| Version | Security Updates |
| --- | --- |
| `2.2.x` | Supported |
| `< 2.2.0` | Unsupported |

## Reporting a Vulnerability

Please **do not** report security vulnerabilities in public GitHub issues.

Submit vulnerabilities privately through [**GitHub Private Vulnerability Reporting**](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/security/advisories/new). Include:
- Affected PulsePad Studio version and Windows build (`winver`)
- Component involved (Rust native engine, FFI ABI v4 boundary, Win32 runner, HidHide/ViGEmBus IOCTL client, or local UDP loopback server)
- Minimal reproduction steps or proof-of-concept payload (redacted of personal paths/MACs)

We aim to acknowledge private reports within 72 hours and coordinate a fix before public disclosure.

## Security & Privacy Architecture Boundaries

- **100% Offline Execution:** PulsePad Studio makes zero outbound HTTP/HTTPS/DNS requests, collects zero telemetry, and embeds zero crash-reporting uploaders.
- **Loopback-Only Local UDP Servers:**
  - **Cemuhook DSU Motion Server (`127.0.0.1:26760`):** Optional local motion server (enabled only for local emulators/clients on the same PC) bound strictly to `127.0.0.1` with `SO_EXCLUSIVEADDRUSE`, rejecting any non-loopback datagrams, enforcing `port >= 1024`, and rate-limiting incoming packets.
  - **CueBus Local Feedback Receiver (`127.0.0.1:17421`):** Strictly loopback-only (`127.0.0.1`, `SO_EXCLUSIVEADDRUSE`, rate-limited) for local haptic cue integration. Neither server binds to LAN or external network interfaces.
- **Driver & Memory Safety:**
  - Zero bundled kernel drivers, zero unsigned drivers, and zero Test-Signing Mode.
  - Optional ViGEmBus (`v1.22.0`) and HidHide (`v1.5.230.0`) interaction uses documented public Win32 `DeviceIoControl` interfaces only, with write-ahead crash journaling (`%LOCALAPPDATA%\PulsePadStudio\hidhide_session.json`) and process-scoped exclusive lockfiles so physical pads are never stranded cloaked.
  - Acoustic verification (`pulsepad-hil.exe audio-verify`) keeps microphone PCM strictly in `Zeroizing` RAM buffers and re-mutes the DualSense microphone via RAII + `Ctrl+C` drop guards (zero audio written to disk).
