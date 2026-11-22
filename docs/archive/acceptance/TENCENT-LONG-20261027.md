# 腾讯云配置与长语音回填修复验证

日期：2026-10-27。基线：374b89f。修复分支：fix/tencent-config-long-dictation。

## 腾讯云：配置协议问题已修复，账号额度仍阻断真实识别

账号自动查询原先发 GET + application/json，腾讯云实际返回 UnsupportedProtocol。同一组用户提供的凭据，改成官方允许的 application/x-www-form-urlencoded 后返回有效 AppID。应用已同步修正 Content-Type、TC3 规范请求及独立签名向量；仍只需 SecretId、SecretKey，不增加手填 AppID。

验证：协议回归在修改前失败、修改后通过；生产 ReqwestProviderTransport 使用真实凭据查询成功。没有将凭据、AppID、签名或完整响应写入报告。

随后使用自动发现的 AppID、正式 ASR 实现做 WebSocket 握手，不发送音频，返回 AccountUnavailable(4004)。腾讯官方定义为资源包耗尽，需要可用资源包或开通后付费。因此这次修复不代表该账号已能云端识别；不能通过修改客户端绕过服务端计费状态，也没有购买、充值或接受后付费协议。当前可继续用本地 SenseVoice。

## 回填：修复焦点查询兼容性，保留目标保护

本机在 TextEdit 专用测试文稿保持不变、辅助功能权限正常时，全局 AX 焦点代理返回 kAXErrorCannotComplete（-25204），而前台应用的 AXFocusedUIElement 可用。旧实现的真实原生目标捕获失败：voiceEditTargetUnavailable。

现在通过当前前台应用的 AX 对象查询焦点，并验证控件所属 PID、前台 PID、控件身份、完整文本、UTF-16 光标范围及敏感输入限制。查询前后前台进程变化仍拒绝；重复提交和真实编辑后的失效保护保持有效。已有 f88de27 对无实际变化的重复 AX 通知的处理也予以保留。

这复现并修复了一条回填失败路径，不能据此断言已解释全部历史故障或所有应用差异。

## 实际执行的验证

- 核心测试：1481 通过、0 失败；7 个当时的显式外部环境测试忽略。后来新增的无音频真实 ASR 握手测试也默认忽略，单独执行结果为账号 4004。
- Tencent 单元测试：7 通过，真实环境测试仅显式运行；TC3 GET 独立 Python HMAC 向量已更新。
- 原生文档、输入框及安全门测试：35 通过；粘贴相关测试：14 通过。
- 产品前端与 macOS 合同：85 个测试文件全部通过。
- 原生短时真实粘贴：560 字合成测试文本，读回一致，并拒绝重复插入。
- 用户确认空闲后，专用“对照验收.txt”保持 125 秒，使用生产 target capture、observer、TextInserter、CGEvent 和 AX 读回链路，实际插入正确文字，重复插入被拒绝。
- 真实 AX 编辑后恢复文字：观察到目标失效，未调用粘贴；相同原始指纹被永久拒绝的单元回归也通过。
- 112.746 秒合成 WAV 使用实际本地 SenseVoice 引擎：模型加载 1.898 秒、识别 14.330 秒，输出 480 字。此次 ASR 代码没有改动，使用原有生产引擎与独立模型验收目录，没有访问用户录音。
- 上述合成识别结果调用 DeepSeek Flash 1 次，整理 862ms，正常 stop；输入 1798 tokens、输出 13 tokens。重复口述整理为 19 字，该成稿就是 125 秒测试实际插入并读回的文本。

这些是分阶段组合验证：录制音频来自预制 WAV；ASR 完成后通过固定测试产物交给整理和原生回填。没有冒充一次真实 Fn 麦克风全链路，也没有重新验证五个应用或 Typeless 对照性能。1.898、14.330、0.862 秒是组件用时，不是“停止录音到文字出现”的端到端耗时。

## 排除的无效试次与测试方法修正

首次长时 libtest 试次未读回预期文本，之后独立检查发现前台已切离 TextEdit；libtest 的工作线程没有正常服务 AppKit 主 runloop，NSWorkspace 前台信息可能停留在旧值。不能将这一试次认定为新的长语音产品失败，也不能计入成功率。

为此增加仅 debug 构建存在的 --speak-more-native-target-check，在可服务主 runloop 的主线程运行，严格要求明确指定的专用文稿文件名和完整路径；中途变化即失败，不激活窗口、不读取其他文稿、不访问密钥或云端。真正发送粘贴的长时验证不再挂在 libtest 工作线程中。

## 复现入口

普通后台回归：

```sh
cargo test --manifest-path openless-all/app/crates/openless-core/Cargo.toml --lib --locked tencent_account::tests
cargo test --manifest-path openless-all/app/src-tauri/Cargo.toml --lib --locked host_document::
cargo test --manifest-path openless-all/app/src-tauri/Cargo.toml --lib --locked insertion::
```

原生验收须事先经使用者同意，将其独立生成的“对照验收.txt”置前台；SPEAK_MORE_TEST_DOCUMENT 必须为该文件的绝对路径，SPEAK_MORE_TEST_RESULT_FILE 为合成成稿，SPEAK_MORE_TEST_WAIT_SECONDS 为 1–180（默认 125）。再运行 debug 应用的 --speak-more-native-target-check。期间不切换应用；若切换应停止，不抢回焦点。

真实凭据测试以 SPEAK_MORE_TEST_TENCENT_ID / SPEAK_MORE_TEST_TENCENT_KEY 通过子进程环境显式传入，只运行对应 --ignored 测试；不得通过命令行值、日志或仓库文件传递凭据。

## 使用边界

没有修改用户的 ASR / LLM 选择、Prompt、词典或快捷键。保持本地 SenseVoice + 原有 DeepSeek。新增 DeepSeek 调用 1 次；腾讯云上传音频 0 秒，无购买或充值。按公开峰值单价且完全不计缓存优惠，该次 DeepSeek 用量上界约 0.000555 美元，低于已批准的 ¥1 测试上限；这不是账户账单扣款核验。

修复包仍为开发签名测试包，尚未公证。新版原生签名可能需要 macOS 重新确认已有权限；此验证不代表已满足所有上线条件。

## 官方依据

- [腾讯云 TC3 签名规范](https://cloud.tencent.com/document/api/213/30654)：GET 只支持 form Content-Type。
- [GetUserAppId](https://cloud.tencent.com/document/product/598/70416)：通过凭据查询 AppID。
- [腾讯云 ASR WebSocket 错误码](https://cloud.tencent.com/document/api/1093/48982)：4004 为资源包耗尽。
- [DeepSeek 公开模型价格](https://api-docs.deepseek.com/quick_start/pricing/)：Flash 峰值输入 $0.3/M、输出 $1.2/M。
