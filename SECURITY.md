# Security Policy

## Supported Versions

| Version | Security Updates |
| --- | --- |
| `2.3.x` | Supported |
| `< 2.3.0` | Unsupported |

## Reporting a Vulnerability

Please **do not** report security vulnerabilities in public GitHub issues.

Submit vulnerabilities privately through [**GitHub Private Vulnerability Reporting**](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/security/advisories/new). Include:
- Affected PulsePad Studio version and Windows build (`winver`)
- Component involved (Rust native engine, FFI ABI v4 boundary, Win32 runner, Component Package Manager / self-updater, HidHide/ViGEmBus IOCTL client, or local UDP loopback server)
- Minimal reproduction steps or proof-of-concept payload (redacted of personal paths/MACs)

We aim to acknowledge private reports within 72 hours and coordinate a fix before public disclosure.

## Security & Privacy Architecture Boundaries

- **Offline by Default (Zero Telemetry, Zero Background Traffic):** PulsePad Studio makes zero automatic or background outbound network requests, collects zero telemetry, and embeds zero crash-reporting uploaders.
- **Explicit User-Triggered Update & Driver Network Policy:** Outbound HTTPS requests occur **only** when the user explicitly clicks **Check for Updates**, **Install**, or **Update** inside **Devices & System -> Components, Drivers & Updates**. All requests are strictly constrained to:
  - **Protocol & Transport:** Native Windows `WinHTTP` requiring HTTPS (`TLS 1.2+`), cookies disabled (`WINHTTP_DISABLE_COOKIES`), explicit timeouts, and manual redirect validation (`<= 5` hops, rejecting non-HTTPS downgrades, `@` userinfo, IP literals, and non-443 ports).
  - **Closed Host Allowlist (6 Hosts Only):** `api.github.com`, `github.com`, `release-assets.githubusercontent.com`, `objects.githubusercontent.com`, `aka.ms`, and `download.visualstudio.microsoft.com`.
  - **Cryptographic Verification Before Execution:**
    - **PulsePad Studio self-updates** are verified via streaming Windows CNG `BCrypt` SHA-256 against `SHA256SUMS.txt` from the same non-draft, non-prerelease GitHub Release (with ZIP Central-Directory traversal/symlink/bomb validation for Portable archives and post-exit SHA-256 re-verification for `Setup.exe`). Note: community PulsePad Studio binaries are unsigned; integrity relies on HTTPS + GitHub Release `SHA256SUMS.txt` verification.
    - **Optional drivers & runtimes (ViGEmBus, HidHide, VC++ x64)** are locked with `FILE_SHARE_READ`-only handles and verified via `WinVerifyTrust` (`WINTRUST_ACTION_GENERIC_VERIFY_V2`, which may contact Windows CA CRL/OCSP endpoints to check certificate revocation) plus exact leaf signer Subject CN matching (`Nefarius Software Solutions e.U.` or `Microsoft Corporation`) held continuously across UAC handoff.
- **Loopback-Only Local UDP Servers:**
  - **Cemuhook DSU Motion Server (`127.0.0.1:26760`):** Optional local motion server (enabled only for local emulators/clients on the same PC) bound strictly to `127.0.0.1` with `SO_EXCLUSIVEADDRUSE`, rejecting any non-loopback datagrams, enforcing `port >= 1024`, and rate-limiting incoming packets.
  - **CueBus Local Feedback Receiver (`127.0.0.1:17421`):** Strictly loopback-only (`127.0.0.1`, `SO_EXCLUSIVEADDRUSE`, rate-limited) for local haptic cue integration. Neither server binds to LAN or external network interfaces.
- **Driver & Memory Safety:**
  - Zero bundled kernel drivers, zero unsigned drivers, and zero Test-Signing Mode.
  - Optional ViGEmBus (`v1.22.0`) and HidHide (`v1.5.230.0`) interaction uses documented public Win32 `DeviceIoControl` interfaces only, with write-ahead crash journaling (`%LOCALAPPDATA%\PulsePadStudio\hidhide_session.json`) and process-scoped exclusive lockfiles so physical pads are never stranded cloaked.
  - Acoustic verification (`pulsepad-hil.exe audio-verify`) keeps microphone PCM strictly in `Zeroizing` RAM buffers and re-mutes the DualSense microphone via RAII + `Ctrl+C` drop guards (zero audio written to disk).
