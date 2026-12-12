# Contributing

Bug reports, controller/Bluetooth compatibility notes, documentation fixes, and pull requests are welcome.

## What helps when filing issues

- For controller or driver bugs, attach the output of `pulsepad-hil.exe probe`, `components`, or `driver-probe` (and `%LOCALAPPDATA%\PulsePadStudio\last_crash.log` if the app crashed), making sure to scrub your Windows username and real Bluetooth MAC addresses first.
- Please keep feature requests and patches within 1:1 input mapping and hardware settings (no macros, rapid-fire, anti-recoil, or unsigned drivers).

## Local checks before opening a PR

All third-party Rust crates and Dart packages must use permissive licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`), checked by `native/deny.toml` and `scripts/check_repo_hygiene.py`.

Run from the repository root:

```powershell
python scripts/check_repo_hygiene.py
cd native; cargo clippy --locked --workspace --all-targets -- -D warnings; cargo test --locked --workspace; cargo build --locked --release --package pulsepad-ffi --package pulsepad-hil; cd ..
flutter pub get --enforce-lockfile
dart analyze --fatal-warnings
flutter test --reporter expanded
```

## Licensing

PulsePad Studio is available under **GNU AGPL-3.0** ([`LICENSE`](LICENSE) and [`NOTICE`](NOTICE)) as well as a separate commercial license (`siddhesh.sinha.ug.official1@gmail.com`). By submitting a pull request, you confirm that you have the right to submit the contribution and grant Siddhesh Sinha a non-exclusive, perpetual, royalty-free license to distribute it under both GNU AGPL-3.0 and PulsePad Studio commercial licenses.
