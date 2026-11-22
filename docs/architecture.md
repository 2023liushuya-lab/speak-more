# Speak More 系统架构

当前交付范围：**macOS 14+（Apple Silicon）**。产品边界见 [PRODUCT.md](../PRODUCT.md)，视觉与交互规范见 [DESIGN.md](../DESIGN.md)，文件定位见 [目录结构](structure.md)。

## 1. 分层概览

应用源码位于 `openless-all/app/`。主工作区以 React / TypeScript 作为桌面主界面与首次引导界面，通过 Typed IPC 调用独立的 Tauri macOS Host（`src-tauri/`）和无边框原生录音胶囊 sidecar（`native-capsule/`），核心会话状态、音频缓冲、ASR/整理编排与仓储由共享 Rust crate `openless-core` 统一承担。

| 层 | 位置 | 当前职责 |
| --- | --- | --- |
| 桌面界面与引导 | `src/`（React 18 / TypeScript / Vite） | 主壳层（`FloatingShell`）、`History` / `Vocab` / `PromptEditor`、`ProductOnboarding`、`ProductSettings`、`GitHubSync`、`SpeakMoreUpdates` |
| 原生胶囊 Sidecar | `native-capsule/` + `crates/openless-capsule/` | 无焦点抢占的 macOS 104×46 / 164×46 炭灰胶囊、音量波纹、进度条、自动重试浮条与自动学词轻提示 |
| Tauri macOS Host | `src-tauri/`（crate `openless`） | `product_isolation.rs` 隔离门控、全局热键（`CGEventTap`）、麦克风采集、AX/剪贴板回填、Keychain 凭据、独立本地模型运行与签名应用内更新（`speak_more_update.rs`） |
| 核心业务 Crate | `crates/openless-core/` + `crates/micyou-dsp/` + `crates/micyou-infer/` | 听写会话状态机（`dictation_engine.rs`）、结构化/VibeHub Prompt 组装（`prompt_compose.rs`）、个人词典、历史、GitHub 私有仓库加密同步（`github_private_sync/`）与本地文件存储 |

> **上游遗留说明：** 原独立多平台目录（`ios/`、`android/`、`harmony/`、`linux-egui/`、`mobile-ime/`、`windows-ime/`、`third_party/`）、前端已下线页面（`Overview`、`Marketplace`、`QaPanel`、`LessComputerPanel`、`Style`、`components/chat/` 等），以及 `src-tauri/` 中纯 Android / Mobile / Windows Rust 模块与平台依赖（Stage 4C Batch 1）均已移除；`src-tauri/` 与 `openless-core/` 中仍留有部分旧桌面服务（`remote_server`、停用的 Q&A/划词工具服务与 `foundry` / `sherpa` 兼容包装）及大文件拆分项，当前由 `src/lib/productNavigation.ts` 与 `src-tauri/src/product_isolation.rs` 强制隔离屏蔽（待 Stage 4C-2 / 4D 裁剪），产品只提供上述 macOS Speak More 核心链路。

## 2. 听写与更新核心数据流

```mermaid
flowchart TB
  UI["React 主窗口 / ProductOnboarding"] -->|Typed IPC| TAURI["Tauri Host (src-tauri)"]
  HOTKEY["macOS 全局热键 (默认 Fn)"] --> COORD["Coordinator + product_isolation"]
  COORD --> CAPSULE["native-capsule 浮层 (无焦点)"]
  COORD --> CORE["openless-core · dictation_engine"]
  CORE -->|先开麦后准备 ASR| AUDIO["有界 PCM 缓冲 (上限 5 分钟)"]
  AUDIO --> ASR["云端 ASR / 本地 SenseVoice Small / Qwen3-ASR"]
  ASR --> PROMPT["prompt_compose + 个人词典 + VibeHub 目录"]
  PROMPT --> CLEAN["兼容 LLM API / 本机 Codex / Claude Code"]
  CLEAN --> GUARD["host_document/macos.rs · 插入前捕获并校验当前光标"]
  GUARD --> APP["目标可编辑输入框 (拒绝密码框/安全输入)"]
  CORE --> STORE["本地历史 / 词典 / Prompt / 偏好 (GitHub 私有加密同步)"]
```

- **Capture-first 与延迟绑定**：按 `Fn` 立即开麦（不要求当时光标已在输入框），录音与整理阶段允许用户切换应用或移动光标；整理完成后在实际回填前绑定当前获得焦点的合法输入框，并在短暂提交窗口内校验身份、窗口与编辑状态（详见 [DESIGN.md](../DESIGN.md) 与 [录音启动合同](audio-startup-latency.md)）。
- **文字整理与 VibeHub 按需注入**：`prompt_compose.rs` 读取唯一默认 Prompt（`crates/openless-core/src/prompts/voice_default.md`）并注入相关词典热词；`{{VIBEHUB_TERMS}}` 会在请求时按本次口述在本地检索最相关的术语子集（最多 24 项 / 1,200 字符），日常聊天不再展开全部 360 词。
- **签名一键更新与前备份（beta.4+）**：`speak_more_update.rs` 仅允许从已安装的 `Speak More.app` 主窗口检查公开下载仓 `2023liushuya-lab/speak-more-downloads` 的 `main/latest.json`，强制校验版本绑定签名与下载 URL 路径；取得核心独占锁后自动将用户配置/词典/Prompt/历史备份至 `backups/pre-update-*`，再原地安装并重启。详细发布与回滚流程见 [RELEASING.md](../RELEASING.md) 与 [release-speak-more-macos.sh](../scripts/release-speak-more-macos.sh)。
- **崩溃安全模式（Safe Mode）**：`src-tauri/src/safe_mode.rs` 安装全局 panic hook 与启动计数门锁（连续 2 次未完成启动崩溃，或携带 `--safe-mode` / `SPEAK_MORE_SAFE_MODE=1` 时自动触发），启动时跳过全局热键监听、原生胶囊与后台同步，仅渲染最小恢复界面 `src/components/SafeModeScreen.tsx`（下载稳定版、先备份再重置偏好、打开日志目录、尝试正常重启）。

## 3. 安全、凭据与本地存储边界

- **凭据**：macOS 使用 `src-tauri/src/persistence/credentials/macos_vault.rs` 在 Keychain 中存储 API Key 与同步相关本机密钥；前端仅读取脱敏配置状态或按用户显式操作揭示单个字段。
- **同步边界**：`github_private_sync` 通过本机已登录的 GitHub CLI（`gh`）连接用户自己的私有仓库，仅加密同步个人词典、整理 Prompt 与白名单输入偏好；历史记录、录音、API Key 与系统权限均不进入同步。
- **诊断边界**：回填与识别失败事件写入 `~/Library/Logs/Voice Input Dev/failure-cases.jsonl`（512 KiB 轮换），仅记录阶段、原因码与会话标识，不落盘正文或密钥。更多安全限制见 [Tauri CSP 边界](tauri-csp.md) 与 [本地签名说明](macos-local-signing.md)。

## 4. 验证与 CI 入口

- GitHub Actions 门禁工作流：
  - [frontend.yml](../.github/workflows/frontend.yml)：PR 与 `main` 推送时在 Ubuntu runner 执行 `npm ci --ignore-scripts` 与 `npm test`（并行运行 Speak More 产品单测与合约，已剥离无关平台 `prebuild` 耗时）。
  - [speak-more-ci.yml](../.github/workflows/speak-more-ci.yml)：PR 与 `main` 推送时执行 `cargo test --locked -p openless-core` 与 Speak More 专属 Playwright E2E（`product-setup.spec.ts`、`speak-more-update.spec.ts`、`speak-more-safe-mode.spec.ts`）。
- 本地全部验证命令、快慢分层及高风险目录请统一查阅 [AGENTS.md](../AGENTS.md) 与 [索引页](index.md)。
