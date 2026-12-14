<p align="center">
  <img src="assets/readme/hero-en.png" width="100%" alt="Speak More — Voice input for macOS">
</p>

<p align="center">
  <a href="https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.8"><strong>Download Beta (v0.1.0-beta.8)</strong></a> ·
  <a href="USAGE.md">Usage Guide</a> ·
  <a href="https://github.com/2023liushuya-lab/speak-more/issues/new/choose">Issues</a> ·
  <a href="README.md">中文</a>
</p>

<p align="center"><sub>macOS 14+ · Apple Silicon · Current Release 0.1.0-beta.8</sub></p>

---

A macOS voice-input app built on [OpenLess](https://github.com/Open-Less/openless). Press `Fn` anywhere to dictate, clean up wording with your dictionary and prompt, and insert safely at the cursor.

<p align="center">
  <img src="assets/readme/capsule-recording.gif" width="140" alt="Speak More native compact floating recording capsule animation">
</p>

<p align="center">
  <img src="assets/readme/workflow-en.png" width="100%" alt="Speak More four-step workflow: Press Fn, Transcribe, Refine, Safe Insert">
</p>

<p align="center">
  <img src="assets/readme/screens-en.png" width="100%" alt="Speak More light Vocabulary and dark Settings preview">
</p>

*Interface shown with sample data (left: Light Vocabulary; right: Dark ASR Settings).*

## Install & First Run

The current release is **0.1.0-beta.8** (macOS 14+ on Apple Silicon; no Intel build is supplied).

1. Download the DMG from [Releases (v0.1.0-beta.8)](https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.8) and drag **Speak More** into Applications. (Users on `beta.4` / `beta.5` / `beta.6` / `beta.7` can update directly inside the app; `beta.3` or earlier requires one manual DMG install.)
2. Grant Microphone and Accessibility permissions during setup, then pick a local ASR model (`SenseVoice Small`, `Qwen3-ASR 0.6B`) or configure cloud ASR, plus a text-cleanup backend.
3. Put the cursor in Notes, press `Fn` to speak, and press `Fn` again to insert.

This is an **ad-hoc-signed Beta, not Apple-notarized**. macOS may ask to reconfirm permissions after updates. See [USAGE.md](USAGE.md) for setup and troubleshooting.

## Key Capabilities

- **Local or cloud ASR**: Download `SenseVoice`, `Whisper`, or `TextStream` locally, or bring your own Tencent Cloud, Volcengine, or Aliyun credentials.
- **Customizable prompt cleanup**: Connect any compatible LLM API (such as DeepSeek) or local `Codex` / `Claude Code` to remove filler words, resolve self-corrections, and format text under one editable prompt.
- **Personal dictionary**: Import, edit, and export TXT word lists (one term per line) so names and technical terms spell consistently.
- **Encrypted preference sync**: Sync dictionary, prompt, and input preferences via your own private GitHub repository. History, recordings, and API keys stay local.

## Privacy, Costs & Current Status

- Local ASR keeps audio on your Mac, though cloud LLM cleanup or Codex / Claude Code still sends recognized text to the selected provider. API keys remain in local credential storage.
- Third-party cloud ASR, LLM APIs, and CLI tools use your own accounts and quota.
- Real local long-audio inference, DeepSeek cleanup, and guarded native insertion have been exercised. Systematic five-app acceptance and matched-audio Typeless benchmarking remain unfinished. See [historical verification evidence (2026-10-27)](docs/archive/acceptance/TENCENT-LONG-20261027.md), [CONTRIBUTING.md](CONTRIBUTING.md), and [issue forms](https://github.com/2023liushuya-lab/speak-more/issues/new/choose).

## License & Provenance

AGPL-3.0. OpenLess and third-party license notices are retained in [LICENSE](LICENSE) and [UPSTREAM.md](UPSTREAM.md). This is an independent macOS project, not an official OpenLess or Typeless release, and contains no proprietary Typeless code.
