# 默认口述整理：成稿计划与回归记录

状态：已获用户授权安装并启动，新版默认规则已保存启用，两项权限均显示已授权；用户已确认本机两次中文录音的整理与回填均正常。基线 main c2d2589；开发分支 codex/dictation-intent-structure。

## 问题与变化

原有同一模型、同一接口的 26 个合成用例各跑 3 次，单评审初评 69/78 达标。9 次未达标集中在短要求没有分点、交错主题归属错误、替换操作留下旧要求。

本次默认规则先判断本稿最终意图；整理供应商返回一次内部成稿计划，程序按稳定编号落实 replace/remove/restore，并合并同主题普通列表。步骤保持顺序。没有增加第二次模型调用，也不执行外部操作。引文、转述和发给别人的修改要求仍作为内容。

内部 JSON 不发布到流式回填观察者；解析完成后交给引擎原有最终文本事件、取消检查及提交保护。格式错误返回固定诊断 invalidDictationPlan，由原有整理失败流程保留转录和重试入口，不回填内部 JSON。

仅未修改的新版默认 structured 规则使用该协议。自定义规则、翻译、选中文字编辑和 Voice Edit 保持原协议。已有非空规则不自动覆盖；旧版默认规则也需要用户明确恢复新版默认后才启用。前后端默认文本与文档同步，浏览器 mock 同步。

## 真实接口复测

DeepSeek Flash；temperature 0.3；thinking disabled；max_tokens 768；同一批合成输入，无个人历史或录音。26 个原用例及 13 个新增用例，各跑 2 次。完整请求 78/78，计划解析 78/78；单评审按既定语义与格式要求核查：

- 原用例 52/52 达标；Q06、Q09、Q24 各 2/2 达标。
- 新增 24/26 达标，覆盖引文保护、外部修改要求、部分字段替换、交错归组、否定条件、步骤依赖、恢复删除和指代不确定。
- 新增长英文 N09 两次擅自翻译为中文。语言保留检查已通过捕获结果离线回放：该情形保留原英文。它仍未做好分点，故两次均记 partial，不计为通过。此检查仅覆盖拉丁字母占主导的输入被转成以中文为主的输出，不是通用语种检测。
- 总计 76/78 达标；小样本与单评审限制仍在，不能推断总体成功率。
- 接口延迟 p50 1019 ms、p95 1908 ms、最大 2354 ms。基线 p50 984.5 ms、p95 2007 ms。调用时段与样本数不同，只能说本轮没有出现明显额外耗时，不能据此宣称提速。

新增调用共 120 次（42 次探索、78 次最终复测），已停止调用。两轮累计账本按保守费率计入约 0.76 元，包含 0.50 元未计量测试预留；未读取真实账单。

7 条合成输入对应的真实响应已固化为 tests/fixtures/dictation_plans.json，通过 dictation_plan_regression 离线复放，不需要密钥、个人数据或额外费用。

## 回填验收范围

本次不修改输入框检测、系统权限、密码框或安全输入保护，也不改变“准备好内容后获取当前合法目标，再冻结本次提交”的产品契约。Core 目标绑定与原生适配用例使用模拟系统接口，不能换算为真机回填成功率。

本轮不使用先前失守系统焦点的浏览器测试器，不操作 Codex 自身界面，不向真实终端投递测试内容。没有新增 Typeless 配对测试。候选通过构建后仍需用户授权安装及真机验收；不把源码测试描述成用户正在使用的版本已经改善。

## 本次构建与代码回归

- 110 项 Core 回归通过：供应商路由 9、成稿计划 5、规则存储与保存 30、流式回填 20、目标绑定 39、提示组装 6、真实合成响应离线复放 1（7 条 fixture）。
- 前端生产构建、浏览器默认规则一致性、规则保存 CAS 检查、git diff --check 通过。
- 39 个已评测请求与新编译的正式提示组装函数逐字一致；没有再次调用 API。
- Apple Silicon 应用构建成功，以既有本机证书签署候选副本。主程序及浮层 helper 的双向静态签名兼容检查通过；运行时权限尚未验收。
- 安装前核对的应用主程序 SHA256 为 dc33965a25333a15b9e0bda1de8734b0071d52dbbd8cbd551cbc0cbcad768c22；当时未替换、重签或重启它，也未修改权限。
- 本轮未重跑原生 OS 适配的 160 项模拟测试，也未测得真实回填成功率；本次新跑的焦点与提交保护检查是上述 39 项 Core 目标绑定测试。

## 获准安装后的状态

用户明确选择“现在安装并验证”后，旧版正常退出并备份，新版安装至 /Applications/Speak More.app，主程序 SHA256 为 ee65836b62d72e2ad407f89205faaff7cf83d0c699a6a57823a5c72b9a608292。未更改系统权限或信任设置。

在用户手动打开设置页后，界面显示麦克风、辅助功能均已授权。本轮第一次连接旧应用时，工具自动展开了历史页正文；已告知用户并停止该读取，未将其用于分析或模型评测。随后不再自动读取历史页。

已通过应用“恢复默认 → 保存”启用新版规则，界面显示“已保存，下次录音生效”。磁盘规则 SHA256 为 a964cda796409639cdf18fd3a1bcb70a36f3b87c68decb61651b34813661be78，与候选默认规则一致。其他规则包逐项一致；目标规则包仅 prompt 和 updatedAt 改变。

用户完成两次手动测试后确认“两次整理和回填都正常”，覆盖交错主题归组及本稿事项的删除/替换。测试卡允许第二次在录音中切换输入框，但未单独确认是否跨应用；不能将本次结果描述成跨应用普遍通过。

按测试前时间基线，仅由程序提取时间、会话标识、应用标识、insertStatus 和 errorCode：新增两条记录的最终目标均为 Codex；状态分别为 pasteSent、inserted，errorCode 均为空。pasteSent 单独不代表系统确认成功，本次结合用户明确观察到文字填入记录验收。没有关联到 insertStatus=failed 的新故障；学习阶段的回执线索不算回填失败。本次验收不读取历史正文、音频或剪贴板。

结论只适用于本机这两条中文用例，不是整体稳定性或 Typeless 对照成功率。长英文分点仍保持 partial，未升级为通过。

## 复现代码检查

以下检查不调用模型接口，也不操作真实输入框：

```bash
cd openless-all/app
source scripts/macos-build-env.sh
for filter in provider_registry dictation_plan style_pack_store streaming_insert; do
  cargo test --manifest-path crates/openless-core/Cargo.toml --release --locked --lib "$filter"
done
cargo test --manifest-path crates/openless-core/Cargo.toml --release --locked \
  --test dictation_plan_regression --test prompt_contract \
  --test commit_target_binding --test dictation_target_capture --test stop_target_binding
npm run build
node scripts/mock-default-prompt.test.mjs
node scripts/voice-prompt-cas-contract.test.mjs
```
