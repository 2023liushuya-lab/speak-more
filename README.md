<p align="center"><img src="openless-all/app/public/brand/app-icon.png" width="128" alt="Speak More"></p>
<h1 align="center">Speak More</h1>
<p align="center">多说话，少打字。</p>
<p align="center">macOS 语音输入 · 本地或云端识别 · 自定义文字整理 · 填入当前输入框</p>
<p align="center"><a href="https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.4">下载 Beta</a> · <a href="USAGE.md">使用指南</a> · <a href="https://github.com/2023liushuya-lab/speak-more/issues/new/choose">反馈问题</a> · <a href="README.en.md">English</a></p>

Speak More 是基于 [OpenLess](https://github.com/Open-Less/openless) 改造的 macOS 语音输入工具。按一下快捷键开始说话，再按一下结束；识别并整理后，文字填到你原来的输入位置，不会自动发送消息。

## 为什么做它

希望语音输入能适应自己的表达习惯，也能自由选择识别与整理服务。界面只保留历史、个人词典、一份可编辑的整理 Prompt 和设置。

- **识别方式自己选**：本地 SenseVoice、Whisper、TextStream 下载入口，或腾讯云、火山引擎、阿里云。模型和服务的可用性、速度因设备及账户而异。
- **整理方式自己选**：填写兼容 LLM API 的地址、模型与 Key，或连接本机 Codex / Claude Code。可自行配置 DeepSeek。
- **口述之后少修改**：按 Prompt 去口癖、覆盖改口、调整标点和段落；整理仍以不改变原意为前提。
- **输入位置有保护**：识别期间切换应用、控件或修改原文时，拒绝盲目回填；结果可以从历史恢复。
- **词典可以带走**：TXT 一行一个词，支持导入、下载和模板。
- **同步范围明确**：通过自己的 GitHub 私有仓库加密同步词典、Prompt 与输入偏好；历史、录音和 API Key 不同步。

## 界面预览

![个人词典界面](docs/images/speak-more/dictionary-preview.png)

上图为浏览器中的界面预览，使用模拟词条，不代表原生录音或服务连接状态。

## 安装与第一次使用

当前下载版本为 **0.1.0-beta.4**（2026-11-22）。此版支持客户端内检查更新。旧版用户请手动安装一次，此后可在客户端点击「更新并重启」。

当前安装包：**macOS 14+、Apple Silicon（M 系列）**。Intel 版尚未提供。

1. 从 [Releases](https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.4) 下载 DMG，打开后把 **Speak More** 拖入“应用程序”。
2. 从“应用程序”打开，按引导授权麦克风与辅助功能。
3. 选择并下载本地模型，或填写自己的云服务凭据；连接文字整理服务。
4. 把光标放进输入框，按快捷键开始，再按一次结束。默认 Fn，可在设置中修改。

这是 **Beta 开发签名包，尚未 Apple 公证**。不同版本可能需要重新确认已有权限；它还不是可无提示安装的正式发行版。具体配置、macOS 首次打开与排错见 [使用指南](USAGE.md)。

## 隐私与费用

本地 ASR 在本机识别音频，但如果选择云端 LLM、Codex 或 Claude Code 整理，识别文字仍可能发送给对应服务。本地识别不等于整条链路离线。API Key 保存在本机凭据存储，不进入 GitHub 同步。

应用源码开源不代表第三方服务免费。云端识别、LLM API，以及 Codex / Claude Code 的账户额度由各服务商决定；应用不会替你购买、充值或开通后付费。腾讯云 `4004` 表示资源包耗尽，不是要求重新填写 Key。

## 当前验证到哪一步

已验证真实本地长音频识别、DeepSeek 整理、原生输入位置保护与长时回填。用户已完成个人日常试用；**尚未完成五个目标应用的系统性验收、Typeless 同音频性能对照或 Apple 公证**，不宣称体验已经完全等同 Typeless。

查看 [最近修复与验证](docs/acceptance/TENCENT-LONG-20261027.md)、[PRD](docs/product/PRD.md) 和 [技术说明](docs/architecture.md)。仓库中的其他平台源码来自上游，当前 Speak More 的交付范围是 macOS。

## 参与项目

欢迎提交可复现的问题与具体改进建议：[反馈入口](https://github.com/2023liushuya-lab/speak-more/issues/new/choose)。提 Issue 时附版本、芯片、识别/整理方式与重现步骤，不要提交 Key、登录令牌、个人录音或未脱敏历史。

开发、提交与验证方式见 [CONTRIBUTING.md](CONTRIBUTING.md)。项目不接受虚构测速、批量推广或未经验证的兼容性承诺。

## 来源与许可

Speak More 是独立项目，遵循 **AGPL-3.0**，保留 OpenLess 及其他第三方许可和来源。完整来源见 [UPSTREAM.md](UPSTREAM.md)，许可证见 [LICENSE](LICENSE)。本项目不包含 Typeless 的私有代码，也不隶属于 OpenLess 或 Typeless 官方。
