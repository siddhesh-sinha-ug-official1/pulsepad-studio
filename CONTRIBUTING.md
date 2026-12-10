# Contributing to PulsePad Studio

## Current Licensing Status

PulsePad Studio is currently under a strict **All Rights Reserved — No License Granted** copyright hold (see [`LICENSE`](LICENSE)) while final licensing is being decided. No rights to use, copy, modify, fork, compile, or redistribute are granted without prior written permission from the copyright holder.

- **What is welcomed right now:**
  - Detailed [bug reports](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues/new?template=bug_report.yml) with sanitized `pulsepad-hil.exe probe` / `components` / `driver-probe` output
  - Hardware compatibility reports (DualSense / DualSense Edge / DualShock 4 / Xbox models, Bluetooth adapters, Windows builds)
  - [Feature requests](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues/new?template=feature_request.yml) aligned with our strictly 1:1 non-macro policy
- **Code pull requests & forks:** Unsolicited code pull requests, forks, or derivative works are not accepted without prior written permission from the copyright holder while this copyright hold is active.

## Project Standards (Maintainer & Authorized Build Reference)

- **Strict Third-Party License Policy:** All external Rust and Dart/Flutter dependencies must remain strictly permissive (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`; zero GPL/LGPL/AGPL/MPL crates or binaries), enforced by `native/deny.toml` and `scripts/check_repo_hygiene.py`.
- **1:1 Competitive Integrity:** Zero macros, rapid-fire, anti-recoil, automated aiming, unsigned drivers, or kernel inspection.
- **Local Verification Commands:**
  ```powershell
  python scripts/check_repo_hygiene.py
  cd native; cargo clippy --locked --workspace --all-targets -- -D warnings; cargo test --locked --workspace; cargo build --locked --release --package pulsepad-ffi --package pulsepad-hil; cd ..
  flutter pub get --enforce-lockfile
  dart analyze --fatal-warnings
  flutter test --reporter expanded
  ```
