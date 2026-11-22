# Speak More 文档索引

当前交付范围：**macOS 14+（Apple Silicon）**。所有根级产品、视觉、发布与协作规则均以单一权威源为准，历史阶段快照已归入 `docs/archive/`。

## 1. 产品、视觉与使用规范（核心入口）

- [产品定位与边界](../PRODUCT.md)：Speak More 的产品范围、视觉参照与反例约束。
- [视觉与交互规范](../DESIGN.md)：颜色 token、录音胶囊尺寸/动效、表面几何、焦点绑定、重试与自动学词交互规范（权威源）。
- [使用指南](../USAGE.md)：首次安装、权限、识别与整理配置、日常听写流程与失败诊断。
- [协作与开发路由](../AGENTS.md)：AI 与工程协作路由表、发布红线与 `oil-dev` 测试/高风险目录约定。
- [产品需求基线](product/PRD.md)：PRD 1.1 需求基线与功能约束（后续视觉与 Prompt 变更以 `DESIGN.md` 和源码为准）。
- [默认整理 Prompt 镜像](product/default-prompt.md)：镜像 `openless-all/app/crates/openless-core/src/prompts/voice_default.md` 的当前线上默认文本。

## 2. 架构与工程

- [系统架构](architecture.md)：React/TS UI、Typed IPC、Tauri macOS Host、`native-capsule` 与 `openless-core` 分层，以及 `product_isolation` 隔离边界。
- [目录与工程结构](structure.md)：仓库目录总览、按任务源码定位与构建配置清单。
- [贡献指南](../CONTRIBUTING.md)：本地环境要求、分支提交与验证说明。
- [发布流程](../RELEASING.md)：五文件版本同步、签名打包、公开下载仓推送与安全边界。
- [来源与许可](../UPSTREAM.md) · [安全说明](../SECURITY.md)

## 3. 专题技术参考

- [品牌资产说明](branding.md)
- [macOS 本机稳定签名与双向 DR 验证](macos-local-signing.md)
- [录音启动延迟合同](audio-startup-latency.md)
- [本地 ASR 生命周期](local-asr-lifecycle.md)
- [ASR / LLM 渠道选择说明](provider-channel-selection.md)
- [Tauri CSP 安全边界](tauri-csp.md)
- [百炼（DashScope）ASR 模型](bailian-asr-models.md)
- [腾讯混元实时 ASR 长语音](tencent-long-audio.md)
- [火山引擎 ASR 配置](volcengine-setup.md)
- [macOS 构建耗时与缓存参考（上游参考）](macos-build-performance.md)

## 4. 发布记录与历史归档

- Beta 发布说明：[0.1.0-beta.5](releases/0.1.0-beta.5-release-notes.md) · [0.1.0-beta.4](releases/0.1.0-beta.4-release-notes.md) · [0.1.0-beta.3](releases/0.1.0-beta.3-release-notes.md) · [0.1.0-beta.2](releases/0.1.0-beta.2-release-notes.md)
- 历史归档（仅作过往证据留存，不作为现行开发规范）：
  - [2026-10-27 腾讯长语音与 PRD 验收证据](archive/acceptance/TENCENT-LONG-20261027.md)
  - [macOS 回填可靠性历史问题记录](archive/macos-insertion-reliability.md)
  - 其余历史基准与早期研究位于 `docs/archive/`。

## 5. 验证入口（在 `openless-all/app/` 执行）

- **前端与合约回归**：`npm test`（运行 `tsc && vite build` 后执行 `scripts/product-test-runner.mjs`，覆盖 `src/**/*.test.ts` 与 Speak More / macOS 合约测试）。
- **端到端 UI 回归**：`npx playwright test e2e/product-setup.spec.ts e2e/speak-more-update.spec.ts`
- **Rust Core 单测**：`cargo test --locked -p openless-core`
- **Tauri Host 与独立回归**：`cargo test --locked --manifest-path src-tauri/Cargo.toml --lib`、`cargo test --locked --manifest-path src-tauri/backend-tests/Cargo.toml`
- **签名更新本地验证**：`node scripts/verify-release-update.mjs <staging-dir>`（随 [发版脚本](../scripts/release-speak-more-macos.sh) 自动执行）
