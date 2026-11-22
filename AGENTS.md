# Speak More 仓库协作规范

Speak More 是基于 OpenLess 改造的 **macOS 14+（Apple Silicon）** 中文/中英混说语音输入应用。本文件是仓库级唯一协作入口；单一领域细则按下方路由表按需加载。

## 1. 核心目录与按任务规范路由表

| 任务类型 | 先读权威文档 | 核心代码 / 脚本入口 |
| --- | --- | --- |
| UI 样式、录音胶囊、交互行为 | [DESIGN.md](DESIGN.md) | `openless-all/app/src/styles/`、`src/components/FloatingShell.tsx`、`src/pages/product/`、`native-capsule/` |
| 产品范围、边界与需求基线 | [PRODUCT.md](PRODUCT.md)、[PRD.md](docs/product/PRD.md) | `openless-all/app/src/lib/productNavigation.ts`、`src-tauri/src/product_isolation.rs` |
| 默认文字整理 Prompt 与术语 | [default-prompt.md](docs/product/default-prompt.md) | `openless-all/app/crates/openless-core/src/prompts/voice_default.md`、`prompt_compose.rs` |
| 架构分层与文件定位 | [architecture.md](docs/architecture.md)、[structure.md](docs/structure.md) | `openless-all/app/crates/openless-core/`、`openless-all/app/src-tauri/` |
| 打包发布与客户端自动更新 | [RELEASING.md](RELEASING.md) | `scripts/release-speak-more-macos.sh`、`src-tauri/src/speak_more_update.rs`、`src/components/SpeakMoreUpdates.tsx` |
| 使用说明、本地签名与技术参考 | [USAGE.md](USAGE.md)、[docs/index.md](docs/index.md)、[CONTRIBUTING.md](CONTRIBUTING.md) | `openless-all/app/scripts/sign-macos-dev.mjs`、`verify-release-update.mjs` |

## 2. 全局协作与发布红线

1. **只承诺并交付 macOS 能力**：仓库虽残留上游 iOS / Android / Windows / Linux / HarmonyOS 代码与未启用旧模块，但不得在 Speak More 产品链路中重新暴露已下线页面，也不得用“本地存在源码/浏览器 mock 截图”替代真机或原生验证结论。
2. **分支与工作区纪律**：严禁直接 push 到 `main`；功能与整改必须走独立分支 + PR。`outputs/`、密钥文件（`*.key`）与个人运行日志不得提交入库。
3. **UI 单源与中英文一致**：Speak More 产品界面仅使用 `tokens.css` / `speakMore.css` 等已定义的 CSS 变量，禁止使用未定义变量或硬编码绕开深浅色主题；桌面主导航与产品设置文案保持规范简体中文，避免系统非中文时出现混语。
4. **测试分层与控频**：编码途中只跑对应局部快测或 `tsc --noEmit`；整批改完或合并主干前再统一跑门禁测试（`npm test`）与必要的 Rust / E2E 重测。
5. **发版硬前置条件**：仅从干净的 `main` 提交构建，确认 5 处版本号一致、已更新对应版本 release notes 并跑通相关测试后，再执行 `scripts/release-speak-more-macos.sh`。

## 3. 常用入口命令速查

所有前端与 Rust 命令默认在 `openless-all/app/` 下执行（发布脚本在仓库根目录执行）：

- **类型检查**：`npx tsc --noEmit`
- **产品前端 + macOS 合约回归**：`npm test`（内部先 `npm run build`，再执行 `scripts/product-test-runner.mjs`）
- **单条静态/合约快速测试**：`node scripts/speak-more-ui-hygiene-contract.test.mjs`、`npx tsx src/lib/productNavigation.test.ts`
- **Rust Core 局部/全量测试**：`cargo test --locked -p openless-core <关键词>`
- **macOS 原生打包发布**：`bash scripts/release-speak-more-macos.sh`（仓库根目录执行）

## 开发约定（oil-dev）

- 快测：`cd openless-all/app && npx tsx {target}`、`cd openless-all/app && cargo test --locked -p openless-core {target}`
- 重测：`cd openless-all/app && npx playwright test e2e/product-setup.spec.ts e2e/speak-more-update.spec.ts`、`cd openless-all/app && cargo test --locked --manifest-path src-tauri/Cargo.toml --lib`、`cd openless-all/app && cargo test --locked --manifest-path src-tauri/backend-tests/Cargo.toml`
- 门禁：`cd openless-all/app && npm test`
- 高风险：`openless-all/app/src-tauri/src/host_document/**`、`openless-all/app/src-tauri/src/persistence/**`、`openless-all/app/src-tauri/src/speak_more_update.rs`、`openless-all/app/crates/openless-core/src/dictation_engine.rs`、`openless-all/app/crates/openless-core/src/api.rs`、`openless-all/app/crates/openless-core/src/style_pack_store.rs`、`scripts/release-speak-more-macos.sh`
- 禁改：`openless-all/app/third_party/`、`openless-all/app/crates/openless-core/src/vendor/`、`openless-all/app/crates/openless-core/src/prompts/vibehub_catalog.tsv`
