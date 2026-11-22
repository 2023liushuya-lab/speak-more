# 仓库目录与工程结构

分层与数据流见 [系统架构](architecture.md)，全局规则与测试命令见 [AGENTS.md](../AGENTS.md)。

## 1. 仓库顶层结构

```text
speak more/
├── AGENTS.md / CLAUDE.md          AI 协作路由、开发红线与 oil-dev 开发约定（单一权威入口）
├── PRODUCT.md / DESIGN.md         产品范围约束与视觉/交互规范（权威源）
├── README.md / README.en.md       中英文项目主页
├── USAGE.md / CONTRIBUTING.md     用户使用指南与开发贡献指南
├── RELEASING.md / UPSTREAM.md     macOS Beta 发布流程与上游许可归属
├── .github/workflows/             GitHub PR/主干前端、Rust Core 与 Speak More E2E 门禁
├── scripts/
│   ├── release-speak-more-macos.sh macOS 签名打包、校验并推进下载仓清单的一键发版脚本
│   ├── rollback-speak-more-feed.sh 更新 feed 紧急回滚脚本（默认 dry-run）
│   └── bump-version.sh             五处版本号同步与 `--check` 校验脚本（支持预发布 `-beta.X`）
├── docs/                          活文档、专题参考、版本发布说明与 archive/ 历史归档
├── assets/brand/                  Speak More 品牌主图标源图
└── openless-all/
    └── app/                       前端、Rust Core、Tauri Host 与 native-capsule 工作目录
```

## 2. `openless-all/app/` 核心目录

| 路径 | 职责与说明 |
| --- | --- |
| `src/App.tsx`、`src/main.tsx` | 前端入口、主题与语言初始化、`ProductOnboarding` / `FloatingShell` 主流程路由 |
| `src/components/FloatingShell.tsx`、`SettingsModal.tsx`、`SpeakMoreUpdates.tsx` | 主窗口侧栏导航（`历史` / `词典` / `整理 Prompt` + 底部 `设置`）、设置容器与签名更新弹窗 |
| `src/pages/History.tsx`、`Vocab.tsx`、`PromptEditor.tsx` | Speak More 核心三大主页面 |
| `src/pages/product/`、`src/components/ProductOnboarding.tsx` | 单页五区设置（ASR/整理配置、本地模型、GitHub 私有同步）与四步首次引导 |
| `src/lib/productNavigation.ts`、`src/styles/tokens.css`、`src/styles/speakMore.css` | 产品导航白名单/文案、基础设计 token 与 Speak More macOS 表面样式 |
| `src/i18n/`、`src/lib/ipc/` | 多语言词条与 Typed IPC 封装（含 `mock-data.ts` 浏览器预览数据） |
| `crates/openless-core/` | 核心业务 Rust crate：听写引擎、Prompt 组装与 VibeHub 词库、词典/历史/风格包仓储、GitHub 私有同步 |
| `crates/micyou-dsp/`、`crates/micyou-infer/` | 音频降噪/回声消除 DSP 与内嵌推理权重 |
| `crates/openless-capsule/`、`native-capsule/` | macOS 原生无边框录音胶囊 sidecar 与状态协议 |
| `src-tauri/` | Tauri macOS Host、热键/麦克风/AX 回填、Keychain 凭据、本地实验 ASR 与 `speak_more_update.rs` |
| `src-tauri/backend-tests/` | 独立 Rust 集成回归测试 crate |
| `e2e/` | Playwright UI 测试（含 `product-setup.spec.ts`、`speak-more-update.spec.ts`） |
| `scripts/` | `product-test-runner.mjs`、合约检查、macOS 签名与更新校验脚本 |

> **第 4 阶段裁剪说明**：独立的非 macOS 子工程与安装/资产目录（`openless-all/ios/`、`openless-all/app/{android,harmony,linux-egui,mobile-ime,windows-ime,third_party/}`、`src-tauri/{nsis,wix,tauri.android.conf.json,tauri.windows.conf.json}`、`Casks/openless.rb`、`assets/people/`）、130 个跨平台/停用上游脚本、前端停用旧页面与 Tailwind 依赖栈，以及 `src-tauri/` 内纯 Android / Mobile / Windows Rust 模块与 `Cargo.toml` Android/Windows 平台依赖（Stage 4C Batch 1）均已移除；当前仅剩 `src-tauri/` 与 `openless-core/` 内的旧桌面兼容模块与条件包装待后续 Stage 4C-2 / 4D 继续瘦身。
