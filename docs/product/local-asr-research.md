# 本地 ASR 选型研究：Mac 上的中文、英文与混合技术口述

核验日期：2026-10-26。对象：OpenLess 改造版 macOS 个人语音输入工具。本文是独立研究，未修改 PRD、应用、模型配置或已运行的服务。

## 结论与建议

**首版仍建议 SenseVoiceSmall INT8 作为默认本地 ASR；把 Qwen3-ASR-0.6B 的 MLX 实现列为第一升级候选，Whisper large-v3-turbo 列为可复用的对照/备选。** 原因是现有 SenseVoice 已能在本机工作，本轮公开样例验证了中文、英文的基本闭环，短音频等待很低。没有足够证据宣称它的中英混合准确率最好，也不能据此排除 Qwen3-ASR。

如果只愿意交付一个本地模型：先交付 SenseVoice 并补真实混合语料验收，避免为了“最先进”立即新增安装依赖。若允许再验证一个：优先测 **Qwen3-ASR-0.6B / MLX / 8-bit**；1.7B 留作准确率对照，不先作为 16GB Mac 的默认。Whisper full large-v3 不优先承担即时输入，适合作为离线质量参考。以上是选型判断，不是全部候选经过本机准确率竞赛后的排名。

## 本机现状：本轮已核实

- 硬件：Apple M4、16 GiB 统一内存、arm64；macOS 15.8.1。
- `http://127.0.0.1:8178/health` 返回正常，模型为 `sensevoice-int8`。现有服务采用 sherpa-onnx，CPU 4 线程，模型文件约 228 MiB。
- 服务源码当前固定 `language="zh"`。本次另起临时测试进程比较 `zh` 和 `auto`，没有改服务；两者在此次英文样例得到相同主体文字，**不能断言固定 zh 已造成英文失败**。面向双语建议把 auto 纳入下一轮验收，再决定默认配置。
- MLX Whisper large-v3 和 large-v3-turbo 权重均已缓存；turbo 文件约 1.5 GiB。本轮只加载 turbo，未下载其他权重。现成环境有 mlx-whisper 0.4.3 / MLX 0.32.3；SenseVoice 测试环境为 sherpa-onnx 1.13.8。
- Qwen3-ASR 未在本机加载测试。本轮不安装软件、不新增常驻服务、不使用私人录音、不调用付费接口。

## 可复现的本机小样本测试

测试输入为 Qwen 官方仓库引用的两个公开演示 WAV：[中文样例](https://qianwen-res.oss-cn-beijing.aliyuncs.com/Qwen3-ASR-Repo/asr_zh.wav)、[英文样例](https://qianwen-res.oss-cn-beijing.aliyuncs.com/Qwen3-ASR-Repo/asr_en.wav)。中文 4.204 秒，英文 15.051 秒。英文先离线转换为 16 kHz/mono/PCM16，之后两个引擎使用同一转换结果。

**正式对照边界：模型已加载后，从读取同一 WAV、转换为 PCM 数组，到返回完整文字。** 两个引擎顺序运行，各样例连续 5 次。Whisper 先预热，再测量；SenseVoice 使用单独的 auto 模式识别器，现有常驻 zh 服务没有参与这组计时。没有使用 Whisper 的外部 ffmpeg 文件解码路径，以免把额外进程时间误算成模型差距。

- 中文 4.204 秒：SenseVoice 热调用中位数 **0.076 秒**，范围 0.063–0.109；MLX Whisper turbo 中位数 **2.111 秒**，范围 2.053–2.172。
- 英文 15.051 秒：SenseVoice 中位数 **0.264 秒**，范围 0.209–0.878；MLX Whisper turbo 中位数 **2.359 秒**，范围 2.310–2.444。
- 中文两者均输出“甚至出现交易几乎停滞的情况”（标点有差异）；英文主体内容相近，Whisper 额外保留开头的“Mm-hmm”。未制作独立人工逐字参考，**不据此计算或宣称 WER/CER 优胜**。
- 初步加载观察：SenseVoice 单独构造识别器约 0.42–0.53 秒；Whisper 的首个文件调用约 4.81 秒，包含模型加载、首次计算及完整转写。两者计时边界不同，不能当作公平冷启动排名；Python 启动、磁盘冷缓存、系统调度也未被固定。
- 内存观察：独立 SenseVoice 测试进程峰值 RSS 约 586 MiB；Whisper 的 MLX allocator 峰值约 2.14 GB。**RSS 与 Metal allocator 不是同一口径，不能直接相减或相加**，这只是容量线索，不是统一内存峰值排行榜。Qwen 内存未在本机测量。

原始结果：[SenseVoice 同边界测试](../../work/asr-research/matched_sensevoice.json)、[Whisper 同边界测试](../../work/asr-research/matched_whisper.json)；[可复现脚本](../../work/asr-research/benchmark_matched.py)。初步不同边界探测另有文件，不能拿其数值替换以上结果。

这组实验只说明**当前两个运行时在这两段公开音频上的响应表现**：不是 5–30 秒业务录音的 P95，不包含开麦、音频缓冲、LLM 整理和回填，也没有覆盖中英夹杂、噪声、口音、专有词、长录音和运行时调参。桌面后台工作负载未隔离，英文 SenseVoice 有明显调度离群；只报告中位数和范围，不对 5 次重复计算稳定 P95。不能把这里的倍数推广到所有语音或所有 Whisper 实现。

## 各方案适配判断

### SenseVoiceSmall INT8：优先交付现有闭环

官方模型覆盖中文、英文等语言，非自回归结构适合快速整段推理；这与本机小样本速度一致。现有 sherpa-onnx 路径是 **OfflineRecognizer**，不是原生连续流式。可以以后用 VAD 分段提前计算，但分段边界、改口与最后一句必须重新验收；不能把快速离线推理改名为“真流式”。[官方仓库](https://github.com/QwenAudio/SenseVoice)、[模型卡](https://huggingface.co/FunAudioLLM/SenseVoiceSmall)

弱点在于本机尚无真实技术混合口述成绩；用户需要的 GitHub、Codex、Claude、worktree 等词不能只靠 LLM 猜回来。代码仓库许可证与模型许可证需分别核对，不能看到仓库 MIT 就断言所有模型包都按 MIT 分发。

### Qwen3-ASR-0.6B / 1.7B：值得优先验证的升级候选

Qwen 官方提供 0.6B 与 1.7B，支持中英、多语言及离线/流式推理；官方流式示例使用 vLLM，不能直接视为 macOS 原生流式已验证。1.7B 质量优先，0.6B 更适合先做响应与资源平衡试验。官方高并发吞吐不能换算成 M4 单次等待。[官方仓库](https://github.com/QwenLM/Qwen3-ASR)、[技术报告](https://arxiv.org/abs/2601.21337)

Mac 可考察社区 `mlx-qwen3-asr`。其维护者公布 M4 Pro 48GB 的 0.6B 8-bit、10秒片段中位延迟约0.23秒；并提供常驻 Session 与流式窗口重解码。但这是**该运行时作者在另一台机器上的结果**，不能与本机 0.264 秒直接排大小。仓库还披露部分 MLX/参考后端输出不完全一致；移植实现需要核对质量，而不只检查能加载权重。[运行时与原始基准入口](https://github.com/moona3k/mlx-qwen3-asr)

建议优先 0.6B 8-bit 而非盲目 4-bit：维护者的英语评测显示 4-bit 有更明显的质量损失；这不证明中文也同幅度。该库所称 1.2GB/3.4GB 内存只是其配置说明，实际统一内存峰值及本机时延仍待测。不为了短句输入默认加载强制对齐或说话人分离模型。

### Whisper large-v3-turbo：成熟的多语言对照，但当前运行时不够快

turbo 是 large-v3 的精简解码器版本，官方说明以轻度质量代价换取速度。当前 MLX 路径已可复用，但本轮热调用约 2 秒以上，留给后续 LLM 整理的延迟预算较紧，因此不建议直接替换现有 SenseVoice 默认。[官方模型卡](https://huggingface.co/openai/whisper-large-v3-turbo)

这不是否定所有 Mac Whisper 路径：**MLX、whisper.cpp 的 Metal、Core ML/ANE 是不同运行时和加速配置**。whisper.cpp 可以将编码器交给 ANE；首次设备编译还会影响冷启动。未经同机测试不能宣称 MLX 一定比 whisper.cpp 快，或反过来。本轮未安装/编译这些替代实现。[Apple MLX Whisper](https://github.com/ml-explore/mlx-examples/tree/main/whisper)、[whisper.cpp 加速说明](https://github.com/ggml-org/whisper.cpp#core-ml-support)

full large-v3 可作难样本质量参考，不先用作即时输入默认。即便更大的模型在公开数据集上好，也不能保证对个人口音与中英技术词更好。

## 下一步最小决策试验

1. 保留当前默认，不改服务；先准备30条用户授权且不含隐私的真人语音：10条中文夹技术词、10条纯英文、10条中文与改口，覆盖约5/15/30秒。至少一半含数字、缩写、URL或专有名词；再加6条噪声/旁人声与静音负例。
2. 在同机固定输入上比较 SenseVoice auto、Qwen3-ASR-0.6B 8-bit MLX、现有 Whisper turbo。Qwen 需要新模型与依赖，本轮没有擅自下载；如果后续执行，只下载一种候选，避免先堆模型。
3. 每引擎记录文件到最终文本的首调用与热调用、真实停止按键到 ASR final、内存与资源释放；与最终 LLM/回填耗时分开。每条3次、顺序随机交错，不拿同一段重复次数充当独立样本量。
4. 人工核听逐字参考，中文 CER、英文 WER、术语/数字/URL正确保留率分开报告。若 Qwen 明显减少技术词错误且热调用预算通过，再替换默认；若质量差距很小，继续 SenseVoice，保留更少接入复杂度。
5. 普通 ASR 的多语言能力不等于“只听主说话人”、从升调判断问句、可靠忽略邻桌人声。说话人分离也不自动知道谁是主体；这些必须独立语料验收，后续文本整理不能恢复缺失的声学信息。

本研究没有得到“本地方案已完全复刻 Typeless”的结论。能证实的是：现有 SenseVoice 双语基本可用、当前短样本等待低；Qwen3-ASR 是值得测的升级候选，准确率优胜尚未在本机证明。
