# Releasing the desktop app

Status: **builds are not yet signed.** A development build is ad-hoc signed, so another Mac shows a Gatekeeper warning (the person must approve it in System Settings > Privacy & Security) and Windows would show SmartScreen. Everything below needs accounts and certificates that only the project owner can obtain; nothing here has been run with real credentials.

## macOS (Developer ID, hardened runtime, notarization)
1. Join the Apple Developer Program (paid, yearly). Create a **Developer ID Application** certificate, export it as a `.p12` with a password.
2. For notarization create either an **App Store Connect API key** (recommended for CI) or an app-specific password for your Apple ID.
3. Build with these variables set (names from Tauri's documentation, checked on 2026-12-26):
   * signing: `APPLE_CERTIFICATE` (base64 of the `.p12`), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` (for example `Developer ID Application: Name (TEAMID)`)
   * notarization, API key: `APPLE_API_ISSUER`, `APPLE_API_KEY`, `APPLE_API_KEY_PATH`
   * notarization, Apple ID: `APPLE_ID`, `APPLE_PASSWORD` (app-specific), `APPLE_TEAM_ID`
   ```
   cd apps/desktop/src-tauri && cargo tauri build --features metal --bundles app,dmg
   ```
4. Verify on a clean Mac (or a fresh user account) that the downloaded `.dmg` opens without a warning: `spctl -a -vv KnowZIP.app` and `xcrun stapler validate KnowZIP.app`.
5. Test the signed build with the hardened runtime on: opening a ZIP, building with search by meaning (ONNX Runtime), answering with a downloaded model (llama.cpp with Metal), the Finder Quick Action and Open With. If the runtime blocks something, add the narrowest entitlement through `bundle.macOS.entitlements` rather than disabling the hardened runtime. None is believed necessary today, but this has not been tested.

## Windows
Sign the installer with an Authenticode certificate (an EV certificate or Azure Trusted Signing avoids most SmartScreen warnings; a new certificate still has to build reputation). The Windows build, power detection (reported as unknown), file association and the single-instance hand-over have never been run on Windows. The CI workflow compiles and tests there, which is not the same as using it.

## Linux
No signing. The AppImage/deb targets, `.desktop` MIME entries and the WebKitGTK dependency have not been built or run.

## Before every release
* `cargo test --workspace --exclude knowzip-security-tests`, `cargo test --release -p knowzip-security-tests`, the UI tests, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo deny check`.
* Generate `THIRD_PARTY_LICENSES.html` (see `docs/development.md`) and ship it with `LICENSE` and `THIRD_PARTY_NOTICES.md`.
* Bump the version in `Cargo.toml`, `tauri.conf.json` and `python/pyproject.toml`.
