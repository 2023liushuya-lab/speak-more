<p align="center"><img src="openless-all/app/public/brand/app-icon.png" width="88" alt="Speak More 应用图标"></p>
<h1 align="center">Speak More</h1>
<p align="center"><strong>在 Mac 上，把想打的字说出来。</strong></p>
<p align="center">在输入框里按一下 Fn 开始说话，再按一下结束。整理好的文字会填回光标处，由你检查后发送。</p>
<p align="center"><a href="https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.5"><strong>下载 Mac 版 Beta</strong></a> · <a href="USAGE.md">使用指南</a> · <a href="README.en.md">English</a></p>
<p align="center">macOS 14 及以上 · Apple Silicon（M 系列）· 0.1.0-beta.5</p>

## 从口述到输入框

写消息时临时改口，也可以接着说。下面是一个整理示例，实际措辞取决于你选的模型和整理规则。

> **你说**　“嗯，我们周四下午三点碰一下，哦不对，周五下午三点。”
>
> **填入输入框**　“我们周五下午三点碰一下。”

等待识别时，如果你切换了应用、换了输入框或改动了原文，Speak More 会暂停回填。你可以从历史记录里取回这段文字。

## 第一次使用

1. **安装应用。** 从页首下载入口获取 DMG，把 Speak More 拖入「应用程序」。当前 Beta 使用开发签名，尚未通过 Apple 公证。首次打开遇到系统提示时，可查看[安装说明](USAGE.md)。
2. **授权并配置。** 按引导开启麦克风和辅助功能权限。下载本地语音模型或填写云识别凭据，再连接文字整理服务。
3. **试说一句。** 打开备忘录，把光标放进空白行，按一次 Fn，说完再按一次。等文字出现后就可以继续编辑。快捷键可在设置中修改。

## 让它听懂你的说法

把常说的人名、产品名加入个人词典。已有词表可以用 TXT 导入，每行一个词，也可以下载词表或模板。

![Speak More 个人词典的浏览器预览，使用模拟词条](docs/images/speak-more/dictionary-preview.png)

*图中使用模拟词条，展示词典界面。*

| 想调整什么 | 在 Speak More 里怎么做 |
| --- | --- |
| 语音在哪里识别 | 在本机下载 SenseVoice、Whisper 或 TextStream 模型，或配置腾讯云、火山引擎、阿里云。可用性与速度取决于设备和账户。 |
| 文字怎么整理 | 编辑整理指令（Prompt），指定如何处理口癖、改口、标点和分段。可配置兼容的 LLM API（如 DeepSeek），或连接本机 Codex、Claude Code。 |
| 换 Mac 后沿用设置 | 通过自己的 GitHub 私有仓库加密同步词典、整理指令和输入偏好。历史记录、录音和 API Key 均留在同步范围之外。 |

## 数据会发到哪里？费用怎么算？

选择本地语音识别时，音频在 Mac 上处理。文字整理是单独的一步，选择云端模型、Codex 或 Claude Code 时，识别出的文字仍可能发给对应服务。API Key 保存在本机凭据存储中。

云识别、模型 API 和命令行工具使用你自己的账户额度，费用以服务商为准。Speak More 不会代购或充值。

## 验证与反馈

本地长音频识别、DeepSeek 整理、原生输入位置保护和长文本回填已有验证记录。五个目标应用的系统性验收、与 Typeless 的同音频性能对照仍待完成。[查看验证记录](docs/archive/acceptance/TENCENT-LONG-20261027.md)

遇到问题时，请附上应用版本、Mac 芯片、识别与整理方式，以及复现步骤。提交前请移除凭据、个人录音和未脱敏的历史记录。[反馈问题](https://github.com/2023liushuya-lab/speak-more/issues/new/choose) · [参与开发](CONTRIBUTING.md)

## 项目来源

Speak More 基于 OpenLess 独立开发，当前提供 macOS 版本，采用 AGPL-3.0 许可。项目保留上游及第三方许可，与 OpenLess、Typeless 官方均无隶属关系。[上游与第三方来源](UPSTREAM.md) · [许可证](LICENSE) · [产品文档](docs/product/PRD.md) · [技术说明](docs/architecture.md)
