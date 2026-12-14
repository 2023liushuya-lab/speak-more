<p align="center">
  <img src="assets/readme/hero.png" width="100%" alt="Speak More — 在 Mac 上，把想打的字说出来">
</p>

<p align="center">
  <a href="https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.8"><strong>下载 Mac 版 Beta（v0.1.0-beta.8）</strong></a> ·
  <a href="USAGE.md">使用指南</a> ·
  <a href="https://github.com/2023liushuya-lab/speak-more/issues/new/choose">反馈问题</a> ·
  <a href="README.en.md">English</a>
</p>

<p align="center"><sub>macOS 14 及以上 · Apple Silicon（M 系列）· 当前版本 0.1.0-beta.8</sub></p>

---

## 按一下 Fn，开口即写

<p align="center">
  <img src="assets/readme/capsule-recording.gif" width="140" alt="Speak More 原生紧凑悬浮录音胶囊动画">
</p>

写消息时临时改口，也可以接着说（实际措辞取决于你选择的模型与整理规则）：

> **你说**　“嗯，我们周四下午三点碰一下，哦不对，周五下午三点。”
>
> **填入输入框**　“我们周五下午三点碰一下。”

<p align="center">
  <img src="assets/readme/workflow.png" width="100%" alt="Speak More 四步流程：按 Fn 说话、识别语音、整理文字、回到光标">
</p>

<p align="center">
  <img src="assets/readme/screens.png" width="100%" alt="Speak More 浅色词典与深色设置界面预览">
</p>

*界面展示使用示例数据（左：浅色词典；右：深色语音识别设置）。*

## 第一次使用

1. **安装应用。** 从[发布页（v0.1.0-beta.8）](https://github.com/2023liushuya-lab/speak-more-downloads/releases/tag/v0.1.0-beta.8)下载 DMG，拖入「应用程序」。当前 Beta 使用开发签名，尚未通过 Apple 公证；首次打开遇到提示见[使用指南](USAGE.md)。已安装 `beta.4` / `beta.5` / `beta.6` / `beta.7` 的用户可在客户端内直接点击「更新并重启」。
2. **授权并配置。** 按引导开启麦克风与辅助功能权限；下载本地语音模型或填写云识别凭据，再连接文字整理服务。
3. **试说一句。** 打开备忘录把光标放进空白行，按一次 `Fn` 说话，说完再按一次。快捷键可在设置中修改。

## 自由组合识别、整理与同步

| 想调整什么 | 在 Speak More 里怎么做 |
| --- | --- |
| **语音在哪里识别** | 在本机下载 `SenseVoice`、`Whisper` 或 `TextStream` 模型，或配置腾讯云、火山引擎、阿里云。可用性与速度取决于设备与账户。 |
| **文字怎么整理** | 编辑整理指令（Prompt），指定如何去口癖、覆盖改口、加标点与分段；可配置兼容 LLM API（如 DeepSeek），或连接本机 Codex / Claude Code。 |
| **常用词总写错** | 将人名、项目名、术语加入个人词典；支持 TXT 一行一词导入、导出与模板下载。 |
| **换 Mac 沿用设置** | 通过自己的 GitHub 私有仓库加密同步词典、整理指令与输入偏好；历史记录、录音和 API Key 均留在同步范围之外。 |

## 数据与费用

- **本地识别不等于全链路离线**：选择本地 ASR 时音频在本机处理；若选择云端 LLM、Codex 或 Claude Code 整理文字，识别出的文本仍会发往对应服务。API Key 保存在本机凭据存储中。
- **账户与额度**：云识别、LLM API 和命令行工具均使用你自己的账户额度，费用以服务商为准，Speak More 不会代购或充值。腾讯云 `4004` 表示资源包耗尽，并非 Key 填写错误。

## 验证与反馈

- 本地长音频识别、DeepSeek 整理、原生输入位置保护和长文本回填已有验证记录；五个目标应用的系统性验收、与 Typeless 的同音频性能对照仍待完成。[查看历史验证记录](docs/archive/acceptance/TENCENT-LONG-20261027.md)
- 遇到问题请附上应用版本、Mac 芯片、识别与整理方式及复现步骤（提交前请移除凭据、个人录音和未脱敏历史）：[反馈问题](https://github.com/2023liushuya-lab/speak-more/issues/new/choose) · [参与开发](CONTRIBUTING.md)

## 来源与许可

Speak More 基于 [OpenLess](https://github.com/Open-Less/openless) 独立开发，当前交付范围为 macOS 14+（Apple Silicon），采用 **AGPL-3.0** 许可。项目保留上游及第三方许可，与 OpenLess、Typeless 官方均无隶属关系。[上游与第三方来源](UPSTREAM.md) · [许可证](LICENSE) · [产品文档](docs/product/PRD.md) · [技术说明](docs/architecture.md)
