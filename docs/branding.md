# Speak More · 多说话

## 2026-10-27 视觉优化

应用图标改为原创黑白“张开的嘴巴＋两道声波”。可编辑源为 `openless-all/app/public/brand/speech-mark.svg` 与 `app-icon.svg`，未复用 Apple 或 Typeless 的商标素材。Dock/Finder 使用浅色圆角底，菜单栏使用独立透明 template 图标，由 macOS 按背景着色，避免把带底色的应用图标染成实心方块。旧 Microsoft Fluent 素材和 MIT 声明继续保留在仓库中，当前界面不再使用彩色嘴唇。

主界面保留历史、词典、唯一 Prompt 和单页五区设置。采用系统字体、轻分隔线、对齐的表单行、克制的选中态和一致的键盘焦点。视觉层不修改 bundle ID、数据目录、密钥、模型、账号或录音配置。

原生与 React 录音浮层同步缩短：波形从 216 pt 改为 128 pt，总可见宽度从约 328 pt 改为 232 pt；保留 44 pt 的操作命中区域。录音使用真实音量，整理使用独立循环波形并立即显示状态。未获得可计算的进度时不显示百分比。整理阶段隐藏对号，仍可取消；开始原生填入后不可取消。减少动态效果时波形静止，状态文字保留。

参考：[Apple 进度指示器规范](https://developer.apple.com/design/human-interface-guidelines/progress-indicators)、[Apple 应用图标规范](https://developer.apple.com/design/human-interface-guidelines/app-icons)、[Typeless 口述流程](https://www.typeless.com/help/quickstart/dictate)。这是符合本产品范围的交互借鉴，不宣称使用其内部实现或达到相同延迟。


## 2026-10-27 第二轮简化

用户取消嘴唇图标。当前图标采用原创黑白“对话气泡＋五条声线”，同步更新侧栏、应用图标及菜单栏模板。录音仅显示真实音量波纹，处理和填入改为短的不定进度条；不显示“正在录音／正在整理”，无可计算进度时不伪造百分比。可访问状态名称保留。

参考 Arco 的独立首次配置工作区与逐步设置方式，收敛为权限、语音识别、文字整理和快捷键四步。未复制品牌素材或会议功能。源代码参考：https://github.com/xilanhua12138/Arco/blob/main/DESIGN.md 。
