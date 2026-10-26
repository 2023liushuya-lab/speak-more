> 历史阶段记录。2026-10-27 最新实现与验证以 [PRD 验收记录](acceptance/PRD-20261027.md) 为准，下文不代表当前功能缺口或当前验收结论。

# 开发状态 · 2026-10-26（原生验收准备）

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
- Rust 1.99/rustfmt 已安装在父工作目录，未修改全局PATH。3个Core CAS真单测、1个原生隔离守卫真单测已通过；固定源码的.app编译封装、开发签名、首次启动与真实Prompt IPC保存已通过，见 native-acceptance-report.md；这些不替代录音/回填体验测试。
- npm run test:upstream 保留上游全量测试入口；原始上游发布/移动端工作流已移除，该入口不作为本项目本阶段通过声明。
- GitHub frontend workflow 只运行前端检查；没有发布、签名、镜像、安装或上传模型的动作。

## 浏览器交互回归（仅mock）

已验证：编辑Prompt后打开/关闭设置，切页仍弹出未保存确认；取消离开保留草稿；保存后重新进入可读回；恢复用户原文默认后可再次保存。浏览器任务结束，无真实音频或服务调用。

## 仍待实现/验证

1. 原生关闭/退出时的未保存保护与录音生命周期；测试包签名、首次启动与真实Prompt保存已验证。
2. 单页五部分设置、简单历史、词典导入/下载、本地模型下拉下载状态。
3. 真音量驱动的无边框录音条、toggle热键、目标校验与取消/去重全链路。
4. 本机Codex/Claude Code受限适配器，未安装/未登录/取消/超时/无工具调用校验；当前没有把Codex OAuth伪装为CLI。
5. 严格只同步词典/Prompt/输入偏好的账号同步。现有上游完整同步不等于此功能，开发预览不应使用它上传真实数据。
6. 真实中英混说质量、延迟和Typeless对照。公开两段ASR样本不是产品验收。

## 运行当前前端开发预览

在 openless-all/app 执行 npm ci --ignore-scripts，再执行 npm run dev。普通浏览器使用模拟IPC，不能录音或操作其他应用；不要把预览中的示例历史/连接状态当作本机真实状态。

## 第二批原生隔离改造

- 主bundle为 com.liushuya.voiceinput.dev / Voice Input Dev；appdata、日志、模型、主Keychain、SIWC、临时fallback和可选capsule helper身份独立。
- 上游updater插件/权限/feed移除；更新和云同步IPC硬拒绝；不构造production marketplace/sync依赖，不读取或迁移旧OpenLess目录。
- 首启contract覆盖onboarding只check权限、ambient flags默认false、macOS不启动warm capture、无CLI录音意图不start。
- 本轮前端测试范围增至74个文件；安全/隔离source contracts 12项；新增开发签名脚本只允许自己的bundle并做strict verify，不使用Apple账号/公证。
- 规范和质量审查无P0/P1；补齐首启contract、helper identity、临时fallback防御性隔离及签名负例测试。
- 应用包为Apple Silicon调试测试版，尚未达到完整PRD：原生录音条、单页设置、简化历史、词典导入/导出、CLI整理和三类云同步仍待实现/验收。不把当前上游界面或已有代码称为最终体验。
- 从未替换 /Applications/OpenLess.app。测试包、构建提交及签名/启动结果见 native-acceptance-report.md。用户接手配置后已停止UI操作，不读取或覆盖新凭据。

## Speak More 品牌修改

- 名称、静态Dock/Finder图标、主界面/启动/引导/关于页嘴巴标记已接入。素材来自微软Fluent Emoji，真实72帧APNG，双MIT及来源SHA保留。
- 默认静止，悬停/真实启动等待才播放；减少动态效果有picture静态回退。录音波纹方案未改。
- 包、菜单与权限文案使用Speak More；bundle/data/log/model/Keychain/SIWC命名空间保留，以兼容已输入配置。未读取运行中用户凭据、未关闭旧测试版。
- 前端76个测试文件通过；品牌/隔离审查无P0/P1。源码5bb9d02的新品牌包已原生编译、开发签名及ZIP解压后strict验证通过；未启动或覆盖正在使用的旧包。
- 本轮仅改品牌，不声称最终原型实现。差距、后续页面优先级见prototype-alignment.md。
