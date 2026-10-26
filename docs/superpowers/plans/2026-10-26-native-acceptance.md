# Native acceptance bootstrap implementation plan

> Use subagent-driven-development for the independent identity/isolation change; controller owns toolchain, compiling and package validation.

Goal: create an isolated macOS test build and establish an evidence-based acceptance path, without touching installed OpenLess, opening the microphone or migrating credentials.

Architecture: retain the pinned Tauri/Core native stack. Give this fork a unique bundle identifier, own app data and credential namespace. Disable upstream update and cloud-sync activation in the acceptance build. Install the minimum Rust toolchain in the parent workspace work/native-toolchain with --no-modify-path.

## Task 1 — Product native isolation

- [x] Add failing product-native-isolation source/behavior tests covering bundle identity, data path, keychain namespace, no upstream updates, no upstream TCC reset, and safe initial launch.
- [x] Use com.liushuya.voiceinput.dev / Voice Input Dev in Tauri/macOS build identity. Preserve upstream license and library/module names when not identity boundaries.
- [x] Audit persistence/paths, credentials, macOS vault accounts, single-instance and TCC reset against own identity. Do not import/migrate the installed app directory or credentials.
- [x] Disable updater integration and cloud sync setup/activation until the fork has its own update feed and the three-document sync schema. UI states must clearly indicate unavailable, not pretend success.
- [x] Include the new contract in product test scope; verify focused tests and npm test. No installed-app modifications or service requests.

## Task 2 — Toolchain and native checks

- [x] Install exact toolchain meeting upstream MSRV (Cargo manifests currently require Rust 1.99) via official rustup into workspace-only directories; don't edit shell initialization.
- [x] Set no incremental/debug symbols and limited jobs for the 16GB free-disk budget. Inspect space before long builds; no user file/cache deletion.
- [ ] Run new Core CAS tests; report compile/runtime errors and fix only demonstrated blockers.
- [ ] Build isolated macOS .app without installing or launching it. Inspect bundle identity, usage strings, code-signature status and own storage contracts.
- [ ] If a gate is unavailable, preserve exact logs and truthful status; do not claim native validation passed. Development bundles must be sealed with scripts/sign-macos-dev.mjs and verified before delivery.

## Task 3 — Review and acceptance handoff

- [ ] Spec and quality review the isolation/build changes.
- [ ] Prepare acceptance checklist: first launch with no recording, own data path; explicit subsequent permissions/microphone; toggle/cancel; known public audio to ASR; cleanup model; target insertion and Typeless comparison.
- [ ] Update development-status, push feature branch and PR. Clearly separate installable test artifact, native tests, real microphone and target-app tests.
