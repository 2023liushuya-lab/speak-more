# 参与 Speak More

先讨论具体问题，再提交范围清楚的改动。功能建议请描述使用场景；Bug 请给版本、macOS、芯片、识别和整理方式、重现步骤及预期结果。公开讨论中不要贴凭据或私人录音。

## 开发环境

当前目标为 macOS 14+ / Apple Silicon。需要 Xcode Command Line Tools、Rust 1.99+、Node.js 24 与 npm。首次编译原生模型依赖可能需要网络；本机 Codex / Claude Code 是可选服务，不是编译必需品。

```sh
cd openless-all/app
npm ci
npm test
cargo test --locked -p openless-core
node scripts/build-native-capsule.mjs --debug
npm run tauri -- build --debug --bundles app --ci
```

构建输出在相应 Cargo target 目录。开发包使用独立应用标识，不要将其改回 OpenLess 的标识或数据目录。打包流程见 [RELEASING.md](RELEASING.md)。

## 提交与验证

一个 PR 解决一个清楚的问题，写出行为变化、实际运行的检查和未验证的边界。原生麦克风、权限与回填需要 macOS 实测；浏览器模拟界面或核心单元测试不能代替原生验收。云端测试应使用自己的测试账户，不把密钥、音频、模型权重或个人配置提交到仓库。

沿用 AGPL-3.0 并保留第三方归属。未经许可不要把其他产品的私有代码、素材或品牌带入项目。
