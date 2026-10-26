# PRD 1.1 完整实现与验收跟踪

权威输入：用户指定的 outputs/语音输入PRD/语音输入工具PRD.pdf，22页；docs/product/PRD.md保留对应可检索文本。后续品牌为Speak More。GitHub私有仓库加密同步已由用户确认，只包含词典、Prompt、输入偏好。

## 完成标准

不得再把局部改造/构建通过当产品完成。每项需代码、测试、真实IPC和对应截图；原生包整体验收后才交付。环境/账号/人工录音依赖明确记录，不虚报通过。

## 2026-10-27 进度口径

P01–P14 已落代码，Core 1707 项、前端/macOS 85 个测试文件及 Native 定向测试通过；SenseVoice 真引擎与合成数据 GitHub 生产运输已有实测。具体证据见 [验收记录](acceptance/PRD-20261027.md)。

下列复选框仍代表逐项真实应用/人工验收，未因代码完成而自动勾选。P15 的最终包/启动、P16 五应用、P17 真人和 P18 Typeless 基线需继续；本地 Codex 已观测约25秒，性能门槛尚未通过。

## 交付项

- [ ] P01 主界面：历史/词典/Prompt/设置，无概览、模式、工具/市场入口；首次未配置进入设置。
- [ ] P02 设置：一页五区，无分类页/Tab/渠道管理；最小自动保存字段，真实反馈。
- [ ] P03 ASR：腾讯/火山/阿里/本地SenseVoice；按厂商鉴权，真实校验与会话快照。
- [ ] P04 本地模型：下拉下载/进度/取消/校验/主动选用，当前会话不切换。
- [ ] P05 整理：兼容API、本地Codex、本地Claude Code；安装/登录/版本/模型检测；无工具、独立任务、取消/超时。
- [ ] P06 唯一Prompt：默认原文、显式保存、恢复、三选离开保护、CAS冲突、HOTWORDS合同与文本能力边界。
- [ ] P07 历史：时间/最终文字/复制的全量倒序列表；失败轻重试，无标签/详情/模式。
- [ ] P08 词典：词条增改删，UTF8 TXT导入预览/原子合并/NFC精确去重/下载，无备注。
- [ ] P09 云账号：GitHub私有仓库加密三类字段，登录/锁定/离线/冲突/删除/重试；绝不上传历史、音频、Key、模型或设备权限。
- [ ] P10 输入偏好/隐私：toggle、麦克风、提示音、局部上下文、开机启动；历史保存/清理/模型存储；默认不存原音频/正文日志。
- [ ] P11 录音条：仅×/真实波纹/✓，无框无计时无菜单，44pt、reduced motion、Starting/Processing/错误、取消/去重。
- [ ] P12 安全回填：目标和选区指纹、同框编辑变化不自动贴、无自动发送、未知结果不自动重试、剪贴板代次保护。
- [ ] P13 非持久结果：关闭历史时上次结果/最多3待复制，满额不覆盖，退出提示。
- [ ] P14 状态/时限：首尾音、最长5min、30s处理、取消优先、配置冻结、迟到结果拒绝。
- [ ] P15 原生构建/签名/独立身份与持久化测试。
- [ ] P16 五应用真实链路、失败/取消/焦点/重复回填测试与分组耗时成功率。
- [ ] P17 用户真人中英术语/改口/重复试用（需用户说话，不能代造）。
- [ ] P18 Typeless同音频对照、盲评、实体/质量/延迟与置信范围；不可观测内部ASR不虚构CER。

## 实施分工与文件边界

A. 设置Agent：重写components/SettingsModal.tsx，新增pages/product/ProductSettings.tsx、ProductServiceSettings.tsx、ProductModelSelect.tsx及纯逻辑测试。使用现有typed IPC、provider descriptor凭据schema，ASR三云+SenseVoice，LLM providerType约定local-codex/local-claude-code；IPC与Native provider实际定义由CLI agent给出。不得修改FloatingShell或其他agent负责的共享导出。

B. 内容Agent：History/Vocab页面与数据helper、必要词典原子TXT IPC/测试。保持外部export接口History/Vocab不变，不触碰设置/Capsule/API provider。

C. CLI Agent：Core/Host本机CLI polisher、provider IDs、native检测/typedIPC与隔离调用/超时/取消/无工具测试。provider IDs local-codex/local-claude-code；native程序探测只读，不读/复制令牌，不运行不可信口述指令。给设置Agent最小检测接口。

Controller：主shell/默认引导、Prompt完善、录音与回填门禁、临时结果、热词/日志/隐私、GitHub加密同步、集成测试/原型逐页对照/真实应用验收与Git提交。

## 验证纪律

所有外部真实调用仅使用用户已配置的服务/已有订阅额度或本地模型，不购买、不自动切收费服务。对话草稿测试不发送消息、不覆盖用户现有草稿。录音、系统权限和真人样本在可测包准备后与用户协作；工具可自动完成的部分继续执行。按用户要求完成整套，不在上述任一局部完成后结束。
