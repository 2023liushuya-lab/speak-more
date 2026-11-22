# 中英混说优化与受控验证 · 2026-11-08

代码、完整测试、release 构建、稳定签名与安装已完成。**7 条 WAV 全套基准尚未完成：指定目录仅有 S04.wav，S08、M01–M05 缺失。** 不用合成句冒充缺失录音，也不将单条结果推广为全部口述表现。

## 改动

- 热词投影保留原有边界、精确优先、8 个近似候选与 512 次距离计算预算。支持短技术词的有锚点近似匹配，以及 GitHub/gtop、Typeless/choless、Tauri/tory、macOS/m OS、WebSocket/weve socket 等窄别名；仍然只提供词典候选，不直接改写转写。
- 默认提示词增加中英近音、拆词、驼峰词、缩写和连读纠错示例。Core、前端 asset、mock 字符串保持一致；当前默认词 1177 字符。
- 两版未改动默认词均自动升级。d1a150b 快照 blob 为 d48826bb7934d60f03721cc7c338714b97e4bc65，与原提交完全一致；自定义内容保持原样。
- SenseVoice 固定 2–4 线程（本机实际 4），Loaded 保存相同值。prepare 不探测 CPU、不降低 QoS；单次输入不超过 320000 个采样点时不探测、不降低 QoS、不节流。长输入和其他模型保留背景策略。
- 全量测试发现既有生命周期测试先等待取消、后释放原生停止闸门，导致自死锁。本次只修正测试调度，保留资源清理完成前 Busy 的断言，生产生命周期逻辑未改。

## 方法

同一台 arm64 Mac、同一份已安装 SenseVoice INT8 模型、同一 WAV。Before 为 d1a150b 独立工作树，仅加入相同的忽略式基准测试；After 为本次代码。测试直接调用生产 ExperimentalNativeRuntime 的 prepare/transcribe 与 compose_polish_prompts。

两版程序构建后单独保存，等待本次编译和测试进程结束，再依次运行。每版 4 次，排除首次，报告余下 3 次中位数。transcribe 包含原生 worker 的探测、转换、解码与节流；prepare 单独计时，不含冷模型首次加载。没有把 Python binding 的耗时当成 app worker 耗时。

S04 WAV SHA-256：`e2be0dab567c9e0d190363dc3ba995798ba252379b6817e59d25c55d3721530c`。音频 4131ms。

| 指标 | Before | After |
| --- | ---: | ---: |
| 实际线程数 | 1 | 4 |
| 热 prepare 中位数（ms） | 112.11 | 0.02 |
| transcribe 中位数（ms） | 678.92 | 133.43 |
| prepare + transcribe 中位数（ms） | 846.82 | 133.45 |

S04 transcribe 本次降低 80.35%，约 5.09 倍。仅代表这个样本和这组重复测量。

| 样本 | Before 热词召回 | After 热词召回 | Before 最终文本 | After 最终文本 |
| --- | --- | --- | --- | --- |
| S04 | worktree | worktree | 这个 React Hooks 的问题，先开一个 worktree 修复。 | 这个 React Hooks 的问题，先开一个 worktree 修复。 |
| S08 | 缺少 WAV，未运行 | 缺少 WAV，未运行 | 未运行 | 未运行 |
| M01 | 缺少 WAV，未运行 | 缺少 WAV，未运行 | 未运行 | 未运行 |
| M02 | 缺少 WAV，未运行 | 缺少 WAV，未运行 | 未运行 | 未运行 |
| M03 | 缺少 WAV，未运行 | 缺少 WAV，未运行 | 未运行 | 未运行 |
| M04 | 缺少 WAV，未运行 | 缺少 WAV，未运行 | 未运行 | 未运行 |
| M05 | 缺少 WAV，未运行 | 缺少 WAV，未运行 | 未运行 | 未运行 |

S04 Before/After ASR 原文分别为“这个react hooks的问题，先开一个work tree修复。”和“这个react hooks的问题，先开一个work tree修复。”。该样本原来已能召回 worktree，因此不据此声称热词召回率或提示词质量提高。新增近音召回由源码中的 7 组合成回归、单词负例、现有完整边界测试验证；它们不是缺失 WAV 的识别结果。

## LLM 检查边界

实际将 compose_polish_prompts 生成的 system/user 对交给 Codex CLI，模型 gpt-6.1-sol，每版一次；输入哈希与最终测量导出的提示词再次比对一致。CLI 仍有自己的 Agent 外层，因此这是提示词与模型检查，不是应用配置的 provider 传输验收。

S04 CLI 墙钟耗时 Before 29658.87ms、After 21120.61ms，包含进程启动和模型元数据获取；不据此声称应用内 LLM 延迟改善。两版成稿一致，不能证明本次提示词质量提升。缺失 6 条没有执行 ASR、热词实测或 LLM 检查。

## 验证与交付

- cargo test openless-core：1833 通过，9 按配置忽略，0 失败；完整命令退出 0。
- backend-tests 的 macos_insertion_target、failure_cases、experimental_compute_policy：40 通过，0 失败。
- voice-prompt-cas-contract 与 mock-default-prompt：2 通过；前端 TypeScript/Vite 构建成功。
- 生产基准两版均成功；release Tauri app 构建成功。测试使用 Rust 1.99.1（依赖镜像仅按命令配置），native/release 使用仓库已有的 1.99.0 工具链。
- 使用 Speak More Local Signing 2026-10-28 / 574942ADB0C86DB10B317061FAF5B56827BC6A81，主程序和胶囊均使用 runtime 与原 audio-input entitlements 签名；深度严格校验通过，DR 与替换前逐字相同，并通过双向兼容校验。
- 安装并重启 /Applications/Speak More.app。旧 app 保留于 /tmp/speak-more-controlled-benchmark/installed-previous.app。二进制 SHA-256 为 0f9d19eaa1f913e39ab4f7ee6e1533e63198f8f24d3b9f8bab90db7fef107ddb。
- 签名静态兼容不代表重新验收麦克风、辅助功能或真实回填。本次不读取 history.json、剪贴板、私密转写或指定测试目录之外的录音，也不输出凭据。

完整重复测量数组、模型检查结果与安装验证保存在同名 JSON 文件中。缺失 WAV 补齐后，可使用 experimental.rs 中的 ignored controlled_mixed_benchmark 测试再次导出全部 7 条。
