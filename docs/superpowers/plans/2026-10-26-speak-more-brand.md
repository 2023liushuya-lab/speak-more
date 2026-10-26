# Speak More brand correction

Goal: apply the user's new English name and a licensed animated/cartoon mouth icon, without resetting live configuration or claiming prototype completion.

- Native visible product/window/menu/permission/capsule names become Speak More; keep bundle ID, data/Keychain/SIWC/model paths and updater/sync guard identity unchanged for compatibility.
- Use Microsoft's pinned Fluent Mouth PNG and 72-frame animated APNG, include MIT notices/source hashes; no paid generation or account signup.
- Generate macOS .icns/desktop PNG sizes with the installed Tauri icon CLI; static Dock icon, reduced-motion-safe animated mark on hover/startup only.
- Update frontend brand/loading/onboarding/about/i18n user-facing labels, retain OpenLess attribution and all underlying Rust crate/protocol names.
- Add failing brand contracts and real asset/APNG tests before code changes, run all frontend tests and native build; spec/quality review before packaging.
- Build a new fixed-commit Speak More.app, sign with the existing fork bundle ID and strict resource validation. Do not close, relaunch, install or overwrite the currently used test app/configuration. Deliver separate ZIP and brand preview.
- Record current prototype gaps (five-section settings, simple history, dictionary import/export, local-model dropdown and no-frame recording) explicitly; branding does not resolve them.
