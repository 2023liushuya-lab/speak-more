# Speak More

多说话，少打字。基于 [OpenLess](https://github.com/Open-Less/openless) 的个人语音输入工具，沿用其录音、热键、ASR 和安全回填能力。

- 首版 ASR：腾讯云、火山引擎、阿里云、本地 SenseVoice。
- 文字整理：兼容 LLM API、本机 Codex / Claude Code；版本和登录检测、无工具任务、总超时与取消。
- 一次按键开始、再次完成；结果填入，不自动发送。
- 简单历史、词典 TXT 导入/下载、单一 Prompt；GitHub 私库加密同步词典、Prompt 与输入偏好。

## 开发状态

核心功能已按 PRD 实现，正在做原生验收。Core 完整回归 1707 项通过，前端/macOS 85 个测试文件通过；真实本地 ASR 与合成数据 GitHub 往返已有证据。**五应用真人链路和 Typeless 体验尚未验收通过**；本地 Codex 的已测等待时间也未达到 PRD 目标。

最新证据和限制见 [验收记录](docs/acceptance/PRD-20261027.md)，逐项跟踪见 [交付清单](docs/PRD-DELIVERY.md)。

## 需求与设计

- [PRD](docs/product/PRD.md)
- [原型](docs/product/原型图/index.html)
- [默认 Prompt](docs/product/default-prompt.md)
- [本地 ASR 研究](docs/product/local-asr-research.md)

使用 AGPL-3.0 许可证，保留 OpenLess 许可证及来源。没有包含 Typeless 私有代码、个人音频、登录令牌、API Key 或模型权重。
