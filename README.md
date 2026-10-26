# Voice Input for macOS

基于 [OpenLess](https://github.com/Open-Less/openless) 的个人语音输入工具，沿用其录音、热键、ASR 和安全回填能力。

- 首版 ASR：腾讯云、火山引擎、阿里云、本地 SenseVoice。
- 文字整理：兼容 LLM API；本机 Codex / Claude Code 为待实现适配器。
- 一次按键开始、再次完成；结果填入，不自动发送。
- 词典、单一 Prompt、简单历史；三类偏好云同步为待开发功能。

## 开发状态

当前处于首批改造阶段，不能视为完整应用或 Typeless 体验验收通过。任务与实际验证见 `docs/development-status.md`。

## 需求与设计

- [PRD](docs/product/PRD.md)
- [原型](docs/product/原型图/index.html)
- [默认 Prompt](docs/product/default-prompt.md)
- [本地 ASR 研究](docs/product/local-asr-research.md)

使用 AGPL-3.0 许可证，保留 OpenLess 许可证及来源。没有包含 Typeless 私有代码、个人音频、登录令牌、API Key 或模型权重。
