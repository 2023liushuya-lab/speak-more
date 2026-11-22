<p align="center"><img src="openless-all/app/public/brand/app-icon.png" width="128" alt="Speak More"></p>
<h1 align="center">Speak More</h1>
<p align="center">Speak more. Type less.</p>
<p align="center"><a href="https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.5">Download Beta</a> · <a href="README.md">中文</a></p>

A macOS voice-input app built on [OpenLess](https://github.com/Open-Less/openless). Press Fn anywhere to start, press again to finish. You can switch apps or move the cursor while recording and processing; your cleaned-up text is bound to the active editable field right before insertion, and messages are never sent automatically.

- Local model downloads (`SenseVoice Small` and `Qwen3-ASR 0.6B`) or cloud ASR with your own credentials.
- A compatible LLM API, local Codex, or Claude Code for text cleanup.
- Simple history, an importable personal dictionary, and one editable prompt.
- Target validation blocks password/secure fields and aborts blind insertion if the target or original text changes during commit.
- Encrypted sync through your own private GitHub repository, limited to dictionary, prompt and input preferences. History, recordings and API keys are excluded.

![Dictionary preview](docs/images/speak-more/dictionary-preview.png)

Interface preview with simulated dictionary data; not a native recording or connectivity test.

## Install

The current download is **0.1.0-beta.5** (2026-11-22). Users on beta.3 or earlier should install this version manually once; users on beta.4 or later can update inside the app.

The current package targets **macOS 14+ on Apple Silicon**. Download the DMG from [Releases](https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.5), drag Speak More into Applications, and follow setup for microphone, Accessibility, recognition and cleanup. The default toggle shortcut is Fn.

This is an **ad-hoc-signed Beta, not Apple-notarized**. Permissions may need reconfirmation after an update. No Intel package is currently supplied.

## Privacy, costs and status

Local ASR keeps recognition on the Mac. Cloud cleanup and Codex / Claude Code may still upload the recognized text. Third-party services require your own accounts, keys and available quota; open-source software does not make those services free.

Real local long-audio inference, DeepSeek cleanup and guarded native insertion have been exercised. Systematic five-app acceptance and matched-audio Typeless benchmarking are unfinished. We do not claim Typeless performance parity.

See the [usage guide](USAGE.md), [historical verification evidence (2026-10-27)](docs/archive/acceptance/TENCENT-LONG-20261027.md), [contribution guide](CONTRIBUTING.md) and [issue forms](https://github.com/2023liushuya-lab/speak-more/issues/new/choose). Other-platform sources are inherited from upstream; this project's current delivery target is macOS.

## License and provenance

AGPL-3.0. OpenLess and third-party license notices are retained. See [LICENSE](LICENSE) and [UPSTREAM.md](UPSTREAM.md). This is an independent project, not an official OpenLess or Typeless release. No proprietary Typeless code is included.
