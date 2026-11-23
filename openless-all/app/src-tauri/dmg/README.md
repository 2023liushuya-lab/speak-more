# Speak More Apple Silicon 安装界面

背景采用与 `DESIGN.md` 一致的暖白与石墨色 macOS HIG 视觉规范，只包含标题、拖动箭头与底部「首次打开若提示“Apple 无法验证”」三步放行指引卡片，不包含模拟的应用或文件夹图标；真正的 `Speak More.app` 和 `Applications` 别名由 Finder 展示，支持原生拖动安装。

- `installer-background@2x.png`：1536 × 1024，高分屏安装背景图。
- `installer-background.tiff`：包含 768 × 512（72 dpi）和 1536 × 1024（144 dpi）两种表示（LZW 压缩），供 Finder Retina 背景使用。
- `layout.json`：真实图标 128 pt、文字 14 pt；窗口及图标位置以 `../tauri.macos.conf.json` 为准（图标中心位于 `y = 206`，为底部指引卡片留出安全间距）。

## 重新生成与打包

修改文案或版式时，调整 `../../scripts/render-dmg-background.mjs` 后在 `openless-all/app/` 下运行：

```sh
node scripts/render-dmg-background.mjs
```

发版脚本 `scripts/release-speak-more-macos.sh` 会调用 `openless-all/app/scripts/macos-dmg-layout.py build`（本地开发脚本 `openless-all/app/scripts/build-mac.sh` 也会通过 `wrap`）在压缩前写入 Finder 布局并校验 Retina 背景与 `.DS_Store` 几何信息；背景图像只用于安装盘，不进入应用运行时。
