# Speak More 测试版发布

仅从已提交、工作区干净、同步云端 `main` 且通过自动化门禁测试的版本打包。源码与安装包均保留 AGPL / 上游许可。

## 1. 版本同步与检查

使用统一脚本同步并核对五个版本文件（`package.json`、`package-lock.json`、`src-tauri/Cargo.toml`、`Cargo.lock`、`src-tauri/tauri.conf.json`）：

```sh
bash scripts/bump-version.sh 0.1.0-beta.5   # 同步更新（支持 -beta.X 等 SemVer 预发布号）
bash scripts/bump-version.sh --check        # 只读校验五处版本号是否一致
```

## 2. 一键发布流程与硬门禁

1. 更新五处版本号、参照 [docs/releases/TEMPLATE.md](docs/releases/TEMPLATE.md) 填写 `docs/releases/<版本>-release-notes.md`（保留其中的「首次安装提示」三步指引）并同步 `README.en.md` 中的版本下载链接，经 PR 合并到 `main`。
2. 在 Apple Silicon Mac 切回干净且与 `origin/main` 一致的 `main`，运行：

```sh
bash scripts/release-speak-more-macos.sh
```

脚本会在编译与推送前自动强制执行以下门禁：
- 校验运行环境（`Darwin arm64`）、签名私钥与非空发布说明，拒绝脏工作树或未合入 `main` 分支（除非显式调试）。
- 运行 `bash scripts/bump-version.sh --check` 与 `README.en.md` 版本检查。
- 运行 `npm test` 与 `cargo test --locked -p openless-core`，任一失败立即中止。
- 完成 ad-hoc 开发签名（未公证，不宣称 Apple 公证），通过 `openless-all/app/scripts/macos-dmg-layout.py build` 生成带 Retina 指引背景图（`src-tauri/dmg/installer-background.tiff`）和 `.DS_Store` Finder 布局的 DMG、版本绑定签名包 `.app.tar.gz`、`BUILD_INFO.json` / `SHA256SUMS.txt` 与对应源码快照。
- 启动本地回环验签冒烟（`verify-release-update.mjs`），确认损坏签名被拒、合法签名可装且 `PlistBuddy`/`codesign` 一致。
- 校验目标版本号严格高于公开更新源 `2023liushuya-lab/speak-more-downloads` 的 `main/latest.json`，创建公开 prerelease 并逐一反下载校验 SHA-256。
- 在写入新版 `latest.json` 前自动将上一版清单备份至下载仓 `history/v<prev>.latest.json`，随后推进公开更新源。

## 3. 更新前配置备份与紧急回滚

- **客户端更新前自动备份**：自 `beta.4` 后续版本起，`speak_more_update.rs` 在取得核心独占锁后、替换 `.app` 前，自动把 `preferences.json`、`vocabulary.json`、`style_packs.json`、`history.json` 备份到数据目录下的 `backups/pre-update-*`（最多保留最近 5 份；不含 Keychain 与录音）。
- **紧急回滚公开更新源**：如已推进的 `latest.json` 发现严重问题，可运行只读预演后再执行回滚：

```sh
bash scripts/rollback-speak-more-feed.sh 0.1.0-beta.4          # Dry-run 校验与对比
bash scripts/rollback-speak-more-feed.sh 0.1.0-beta.4 --apply  # 实际回退公开 latest.json
```

> **回滚边界说明：** 回退 `latest.json` 会立即阻止未升级客户端继续拉取问题版本；已升级到更高版本的客户端受限于 SemVer 单调保护不会自动降级，需引导受影响用户手动安装目标 DMG 或利用安全模式恢复。

## 4. 更新签名密钥

更新私钥默认放在发布机 `~/.tauri/speak-more/update.key`，可通过 `SPEAK_MORE_SIGNING_KEY` 覆盖。请备份到受控密钥管理器；私钥丢失后，已安装客户端将无法验证新签出的更新包。
