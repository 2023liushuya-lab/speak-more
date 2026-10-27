# Speak More 测试版发布

仅从已提交、工作区干净且完成相关验证的版本打包。源码与安装包都保留 AGPL / 上游许可。

1. 在产品的 package.json、package-lock.json、src-tauri/Cargo.toml、Cargo.lock 和 tauri.conf.json 中保持版本一致。
2. 运行产品前端检查与相关核心/原生测试；修改图标时检查 PNG、ICNS、菜单栏模板和侧栏实际引用。
3. 在 Apple Silicon Mac 构建原生 helper 和 Tauri app。未持有 Developer ID 时，只能将包标为开发签名 Beta，不声称公证。
4. 用项目的 sign-macos-dev.mjs 对独立的 Speak More bundle 签名并验证，再创建含 Applications 快捷方式的 DMG。
5. 验证 DMG 校验和、只读挂载、应用签名和二进制一致性；记录源码 commit、架构、版本和未完成的验收。
6. 在自己的仓库创建 prerelease，上传 DMG、SHA-256 和构建说明。标签必须指向实际打包的源码，不使用自动生成的上游发行说明。
7. 检查下载可达性与文件哈希。公开仓库前检查所有提交历史和 Release 附件中的敏感信息。

当前仅发布 macOS 14+ / Apple Silicon。发布页应明确首次配置、服务自行计费、签名状态和已知限制；不要将组件耗时写成端到端耗时。
