# macOS product foundation implementation plan

> For agentic workers: use subagent-driven-development for independent provider work; the controller handles repository, prompt UI and integration. Work on feat/macos-product-foundation, never directly on main.

Goal: establish a private, attributed GitHub repository and ship the first tested product-specific changes on top of a pinned OpenLess baseline.

Architecture: retain native audio, state machine and input ports; narrow product navigation and provider selection in the frontend without deleting or migrating user channels. Add one explicitly saved Prompt editor using existing style-pack IPC plus a prompt-only Core compare-and-set command, preserving raw user Prompt text. New Codex/Claude Code adapters are not fabricated by relabeling OAuth.

Tech stack: OpenLess React/TypeScript/Tauri/Rust; Node/tsx assertions; npm frontend build. Native builds require an unavailable Rust toolchain and are reported separately.

## Task 1 — Repository baseline

- [x] Create private 2023liushuya-lab/voice-input-mac; main tracks origin/main, upstream is Open-Less/openless.
- [x] Import commit 39e83af975301884c59ca435d37127f69d7daded, preserve AGPL LICENSE and add UPSTREAM.md.
- [x] Remove inherited release/mirroring workflows; import only product documents and public upstream code, no Typeless extraction, credentials, recordings or weights.
- [x] Create feature branch feat/macos-product-foundation.

## Task 2 — Product provider scope, isolated testable helper

Files: src/lib/productProfile.ts + productProfile.test.ts; pages/settings/ChannelList.tsx and affected tests.

- [x] Write assertions for cloud ASR ids volcengine/bailian/tencent-cloud, local SenseVoice, compatible LLM API only; preserve an existing known selection in edit context without offering it to new users. No unknown provider injection; input descriptors unmodified.
- [x] Run focused tsx test and observe failure before implementation.
- [x] Implement policy and wire actual provider picker. Do not call Codex OAuth a local CLI adapter. Prefer preserving unsupported saved channels visibly rather than deleting them.
- [x] Run focused test, upstream picker tests and TypeScript build; report test commands and unresolved engine capability constraints.

## Task 3 — Narrow main navigation and single Prompt

Files: src/lib/productNavigation.ts + tests; components/FloatingShell.tsx; pages/PromptEditor.tsx; src/assets/default-voice-prompt.md.

- [x] Test normalization of overview/retired tabs to history; retain history/vocab/style and map style to a single Prompt page.
- [x] Add a Prompt-only editor backed by existing get/list/save/activate style-pack IPC plus a prompt-only Core compare-and-set command. Load current active pack, never write on mount. If no active pack exists, disable save and show initialization guidance; creation is deferred. Use a native prompt-only CAS command, preserve every other field and never reactivate an external selection.
- [x] Use exact default Prompt as bundled text. Explicit Save/Restore default, dirty leave protection, real error state, async unmount safety. Core active pack remains source of truth.
- [x] Remove overview/tools/marketplace from desktop nav; initial page history. Keep source pages for migration/diagnostics, do not delete backend functionality.
- [x] Run focused tests and production frontend build.

## Task 4 — Verify, review and Git delivery

- [x] Run every discovered src/**/*.test.ts plus selected macOS contracts; keep the wider upstream publishing/mobile suite separately callable. Verify native CAS wiring; Rust compilation remains a release gate until a toolchain is available.
- [x] Read code for unintended writes, leaked credentials, unsupported aliases and misleading live behavior; run spec review then quality review.
- [x] Add development-status.md with exact completed/remaining/test status. Add a frontend-only CI workflow; no upstream signing, release or mirroring jobs.
- [x] Commit reviewed changes on feature branch, push, create draft PR and attach it to this chat. Verify private repo visibility, remote branch SHA and clean worktree.

## Subsequent milestones (outside this first implementation batch)

One-page settings; history/dictionary simplification; borderless waveform tied to live audio; local model download; restricted Codex/Claude Code process adapters; whitelist-only three-document encrypted sync; native hotkey/microphone/insertion and Typeless comparative evaluation. Existing broad settings/sync must not be described as meeting the final PRD.
