# Contributing to PulsePad Studio

Thank you for checking out **PulsePad Studio**! Bug reports, hardware compatibility findings, documentation improvements, and pull requests aligned with our 1:1 competitive-integrity policy are welcome.

---

## 1. Licensing, Attribution & Commercial Dual-Licensing

- **Open Source (`GNU AGPL-3.0`):** PulsePad Studio is dual-licensed under the **GNU Affero General Public License v3.0** ([`LICENSE`](LICENSE)) together with [`NOTICE`](NOTICE). Gamers and open-source developers are free to play, inspect, fork, and modify PulsePad Studio under AGPL-3.0 provided all redistributions, forks, and adaptations preserve [`NOTICE`](NOTICE), prominently credit **Siddhesh Sinha (`@siddhesh-sinha-ug-official1`)**, clearly mark modifications, and share full corresponding source code under AGPL-3.0.
- **Commercial Dual-Licensing & Direct Contact:** For closed-source or proprietary integration, commercial hardware/peripheral bundling, or commercial licensing without AGPL-3.0 source-sharing obligations, email [**`siddhesh.sinha.ug.official1@gmail.com`**](mailto:siddhesh.sinha.ug.official1@gmail.com) or open a [**Commercial Licensing / Collaboration Inquiry**](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues/new/choose).
- **Contributor License Grant:** By submitting a pull request, patch, or other contribution to this repository, you confirm that you have the legal right to submit it and grant **Siddhesh Sinha** a perpetual, worldwide, non-exclusive, royalty-free, irrevocable copyright and patent license to use, modify, and distribute your contribution under both **GNU AGPL-3.0** and **PulsePad Studio commercial licenses**.

---

## 2. What Is Welcomed

- Detailed [bug reports](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues/new?template=bug_report.yml) with sanitized `pulsepad-hil.exe probe` / `components` / `driver-probe` output (and `%LOCALAPPDATA%\PulsePadStudio\last_crash.log` if a fault occurred)
- Hardware compatibility reports (DualSense / DualSense Edge / DualShock 4 / Xbox models, Bluetooth adapters, Windows builds)
- [Feature requests](https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/issues/new?template=feature_request.yml) and pull requests aligned with our strictly 1:1 non-macro policy

---

## 3. Project Standards & Local Verification

- **Strict Third-Party Dependency Policy:** All external Rust and Dart/Flutter dependencies must remain strictly permissive (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`; zero GPL/LGPL/AGPL/MPL third-party crates or binaries) so dual-licensing remains clean, enforced by `native/deny.toml` and `scripts/check_repo_hygiene.py`.
- **1:1 Competitive Integrity:** Zero macros, rapid-fire, anti-recoil, automated aiming, unsigned drivers, or kernel inspection.
- **Run All Verification Gates Before Opening a PR:**
  ```powershell
  python scripts/check_repo_hygiene.py
  cd native; cargo clippy --locked --workspace --all-targets -- -D warnings; cargo test --locked --workspace; cargo build --locked --release --package pulsepad-ffi --package pulsepad-hil; cd ..
  flutter pub get --enforce-lockfile
  dart analyze --fatal-warnings
  flutter test --reporter expanded
  ```
