# 开发状态 · 2026-10-26

## 已完成的第一批改造

- 私有 GitHub 仓库，main 基线/feature 开发分支/upstream 远程；保留 AGPL 许可证与固定提交来源。
- macOS 新增云 ASR 仅腾讯云、火山、阿里；兼容 LLM API 入口；已保存的其他供应商仍可编辑，不删除用户数据。
- 本地 SenseVoice 继续使用上游设置→高级→本地模型的真实下载/加载门禁；尚未整合最终单页设置。
- 主导航只显示历史、词典、整理 Prompt。旧概览/工具源码保留，但主入口已隐藏。
- 单一 Prompt 编辑页，挂载只读、显式保存、恢复原文默认、保存失败保留编辑、切页保护、设置覆盖层保留草稿。
- 新增 save_voice_prompt：Core 同一仓储锁内比较 Prompt/时间戳、仅改 Prompt 字段、成功落盘后更新内存。不创建、不激活、不抢回其他窗口选择。没有 active pack 时本批禁用保存并说明。
- 原始用户 Prompt 在 docs/product/default-prompt.md 与 src/assets/default-voice-prompt.md 中逐字保留。

## 验证边界

- 原始基线 npm build 已通过。
- 改造后的 TypeScript + Vite production build、全部 src TypeScript 行为测试与选定 macOS/source contracts 由 npm test 运行。本轮 npm test 通过72个前端/macOS测试文件；另执行了新增CAS接线合同与mock行为检查。
- 两阶段审查已完成：规范初审发现的3个P1已修复；复审和质量审查无剩余P0/P1。质量审查发现的快捷键闭包P2亦已修复。
- CAS新增Rust单测已编写，但本机无cargo/rustc/rustfmt：没有执行Rust编译/单测、没有构建或安装macOS应用，没有真实Tauri IPC/录音/回填验证。source contract和浏览器mock均不能替代这些检查。
- npm run test:upstream 保留上游全量测试入口；原始上游发布/移动端工作流已移除，该入口不作为本项目本阶段通过声明。
- GitHub frontend workflow 只运行前端检查；没有发布、签名、镜像、安装或上传模型的动作。

## 浏览器交互回归（仅mock）

已验证：编辑Prompt后打开/关闭设置，切页仍弹出未保存确认；取消离开保留草稿；保存后重新进入可读回；恢复用户原文默认后可再次保存。浏览器任务结束，无真实音频或服务调用。

## 仍待实现/验证

1. 原生Rust工具链和编译；独立应用身份/数据目录/自动更新配置；真机保存、关闭、退出与录音生命周期。
2. 单页五部分设置、简单历史、词典导入/下载、本地模型下拉下载状态。
3. 真音量驱动的无边框录音条、toggle热键、目标校验与取消/去重全链路。
4. 本机Codex/Claude Code受限适配器，未安装/未登录/取消/超时/无工具调用校验；当前没有把Codex OAuth伪装为CLI。
5. 严格只同步词典/Prompt/输入偏好的账号同步。现有上游完整同步不等于此功能，开发预览不应使用它上传真实数据。
6. 真实中英混说质量、延迟和Typeless对照。公开两段ASR样本不是产品验收。

## 运行当前前端开发预览

在 openless-all/app 执行 npm ci --ignore-scripts，再执行 npm run dev。普通浏览器使用模拟IPC，不能录音或操作其他应用；不要把预览中的示例历史/连接状态当作本机真实状态。

原生启动沿用上游配置，独立应用身份尚未完成，因此本批不提供安装包，也未替换本机OpenLess。原生启动前先完成上列第一项隔离与验证。
