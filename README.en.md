<p align="center"><img src="openless-all/app/public/brand/app-icon.png" width="128" alt="Speak More"></p>
<h1 align="center">Speak More</h1>
<p align="center">Speak more. Type less.</p>
<p align="center"><a href="https://github.com/2023liushuya-lab/speak-more/releases/tag/v0.1.0-beta.2">Download Beta</a> · <a href="README.md">中文</a></p>

A macOS voice-input app built on [OpenLess](https://github.com/Open-Less/openless). Press once to start, press again to finish. Your speech is transcribed, cleaned up according to your own prompt, and inserted into the original input field. Messages are never sent automatically.

- Local model downloads or cloud ASR with your own credentials.
- A compatible LLM API, local Codex, or Claude Code for text cleanup.
- Simple history, an importable personal dictionary, and one editable prompt.
- Target validation prevents blind insertion after you change the app, editor or original text.
- Encrypted sync through your own private GitHub repository, limited to dictionary, prompt and input preferences. History, recordings and API keys are excluded.

![Dictionary preview](docs/images/speak-more/dictionary-preview.png)

Interface preview with simulated dictionary data; not a native recording or connectivity test.

## Install

Current download: **0.1.0-beta.2** (2026-11-16), with the features and fixes in the November 8 local build. Version 0.1.0-beta.1 is retained for historical reference.

The current package targets **macOS 14+ on Apple Silicon**. Download the DMG from [Releases](https://github.com/2023liushuya-lab/speak-more/releases/tag/v0.1.0-beta.2), drag Speak More into Applications, and follow setup for microphone, Accessibility, recognition and cleanup. The default toggle shortcut is Fn.

This is an **ad-hoc-signed Beta, not Apple-notarized**. Permissions may need reconfirmation after an update. No Intel package is currently supplied.

## Privacy, costs and status

Local ASR keeps recognition on the Mac. Cloud cleanup and Codex / Claude Code may still upload the recognized text. Third-party services require your own accounts, keys and available quota; open-source software does not make those services free.

Real local long-audio inference, DeepSeek cleanup and guarded native insertion have been exercised. Systematic five-app acceptance and matched-audio Typeless benchmarking are unfinished. We do not claim Typeless performance parity.

See the [usage guide](USAGE.md), [verification evidence](docs/acceptance/TENCENT-LONG-20261027.md), [contribution guide](CONTRIBUTING.md) and [issue forms](https://github.com/2023liushuya-lab/speak-more/issues/new/choose). Other-platform sources are inherited from upstream; this project's current delivery target is macOS.

## License and provenance

AGPL-3.0. OpenLess and third-party license notices are retained. See [LICENSE](LICENSE) and [UPSTREAM.md](UPSTREAM.md). This is an independent project, not an official OpenLess or Typeless release. No proprietary Typeless code is included.
