# Speak More 本机稳定签名

本流程只为本机开发测试准备稳定的代码身份，避免每次使用 ad-hoc 签名后，macOS 把新构建当作另一份代码。它不代表回填功能已通过实测，也不提供正式下载分发所需的 Developer ID、公证或默认 Gatekeeper 信任。

## 当前状态与授权边界

- 仓库脚本只消费明确指定的现有身份，不创建或导入证书、不生成私钥、不安装或重启应用。实际执行状态另记在本机工作目录，本文不代表用户当前的钥匙串库存。
- **创建一个专用于 Speak More 的本地私钥和自签代码签名证书，需要用户明确同意。** 脚本不创建身份、不扫描 Keychain、不选择“第一个可用证书”。若用户选择免费 Apple Account / Xcode Personal Team，也应由用户本人登录并授权 Xcode 管理开发证书。
- 本地自签不需要购买开发者会员。Apple 将它定位为内部开发测试；它不等于 Apple Development，也不等于 Developer ID，不应作为正式发行签名宣传。
- 不把自签证书自动设成可信根，不使用“Always Trust”，不修改 trust、TCC、Keychain 条目 ACL、quarantine 或 Gatekeeper 设置，不自动处理密码或 Touch ID。
- 首次从 ad-hoc 迁移到证书身份时，新构建不能继承旧 cdhash 身份的承诺。**必要的麦克风、辅助功能和 Keychain 访问授权由用户通过原生系统界面完成。** 后续稳定性必须用两个不同构建实际验证。
- 私钥只保留在用户选定的本机安全位置，不入库、不打进安装包、不发往 GitHub 或飞书。公钥证书及其指纹不是私钥，但仍应避免混淆身份。

## 输入与保护

入口位于 `openless-all/app/scripts/sign-macos-local.mjs`，只显式接受用户提供的现有签名 identity 的 **40 位十六进制 SHA-1 证书指纹**。名称、`-`、缺失值和模糊匹配均被拒绝；找不到身份或签名失败时直接退出，不回落到 ad-hoc。

输入应为完整、现有签名可通过严格验证的 staging `.app` 副本。脚本会拒绝 `/Applications`、`/System/Applications` 和用户 `~/Applications` 下的安装包，并在解析真实路径后再次检查，避免通过路径别名误改安装版。脚本就地修改传入副本的签名，不提供事务回滚；任一后续步骤失败时，该副本可能已部分改签，应保留原始副本并重新准备 staging。脚本不会复制、安装或启动应用。

固定允许的代码项为：

- 主应用：`com.liushuya.voiceinput.dev`，主程序 `Contents/MacOS/openless`。
- 原生胶囊：`com.liushuya.voiceinput.dev.capsule`，`Contents/MacOS/openless-native-capsule`。

会同时核对 Info.plist 与现有代码签名中的标识，拒绝 app 或必要组件的符号链接。签名顺序为 helper 后主应用；不使用 `--deep` 递归签名未知嵌套代码。最终使用 `--verify --deep --strict` 检查完整应用。

签名保留原有 entitlements、option flags、hardened runtime 版本及现有 launch/library constraints；不增加授权。链接器签名输入会被拒绝，因为 `codesign` 对此类输入会忽略 metadata preservation。若本机工具不支持所需保留选项，命令失败，应先检查工具能力，不能去掉保护来通过。

每个代码项都让 `codesign` 根据 identity 生成默认 designated requirement（DR）；不传自定义 `--requirements`，也不保留旧 ad-hoc DR。之后核对证书叶节点 SHA-1 与传入指纹相同、签名不是 ad-hoc、DR 包含对应代码标识及证书约束，并用 `codesign` 实际验证 DR。证书提取只读取应用签名里的公钥证书，临时文件随即删除，不读取私钥。

## 经用户批准后的使用

以下命令是人工执行入口示例，不会由文档或测试自动执行。先准备 staging 副本，并替换指纹和路径；`sign` 会写入该副本：

```sh
cd '/path/to/speak more/openless-all/app'
node scripts/sign-macos-local.mjs sign \
  --identity '<用户已确认的40位现有证书SHA1>' \
  '/path/to/staging/Speak More.app'
```

只读比较两个已经签好的不同构建：

```sh
node scripts/sign-macos-local.mjs verify-compatible \
  --identity '<同一40位证书SHA1>' \
  '/path/to/older/Speak More.app' \
  '/path/to/newer/Speak More.app'
```

兼容检查要求两个 app 路径不同，主应用签名 metadata 中的 CDHash 有效且不同，代码项标识正确、严格签名有效、叶证书均匹配指定 identity，并分别验证：旧主应用 DR 能接受新主应用、新主应用 DR 能接受旧主应用；helper 同样双向验证，即使该 helper 本次没有变化。它只读取应用，不修改签名；用于核对指纹的公开证书会暂存于系统临时目录后删除。

`compatible: true` 只表示上述静态检查成功。返回值明确带有 `runtimePermissionsVerified: false`，不能把它解释为麦克风、辅助功能、Keychain 或真实回填验收通过。不要仅复制同一个二进制到两个路径来充当跨版本验证。

## 验收与未覆盖事项

1. 在两个确有代码变化的构建上使用同一证书，保留 app/helper 标识和 entitlements，完成双向 DR 检查。
2. 首次迁移安装与必要的原生授权需用户确认；记录当前进程权限，而不是只看系统设置开关。
3. 用户在同一输入框分别用 Fn、浮层完成按钮验证回填；检查悬停、取消、切换窗口和安全输入保护。不能取消保护来使验收通过。
4. 再安装第二个构建并正常重启，核对权限是否保留。只检查固定状态码和成功/失败元数据；不读取口述正文、剪贴板或真实 Keychain 条目。
5. 应用若仍弹出 Keychain 访问确认，由用户处理并核对来源。macOS 有文件 Keychain ACL 和 Data Protection access groups 两套模型；稳定 DR 不能保证任意旧条目 ACL 自动迁移。

更换或丢失自签证书/私钥、更换开发团队、改变 app 标识、从 Apple Development 切换到 Developer ID，以及系统版本或策略变化，都可能带来新的授权或迁移要求。不能承诺以后永不弹窗。

免费 Personal Team 是开发测试路径，相关资产由 Xcode 管理并存在 provisioning 期限和能力限制；目前不据此宣称本项目已可签，或所有独立 macOS 构建都受统一七天期限。后续需要给其他人正常下载安装时，再评估 Developer ID 和公证；不得通过移除 quarantine 或关闭 Gatekeeper 冒充正式分发方案。

## 不接触系统签名身份的回归测试

```sh
cd openless-all/app
node --test scripts/sign-macos-local.test.mjs
```

测试只使用临时文本 app fixture 和注入的命令执行器，不调用真实 `codesign`、Keychain、系统授权或应用安装。测试覆盖 identity 与代码标识限制、内层优先顺序、metadata 保留、签名/证书/DR 失败关闭、符号链接防护及只读双向 DR 检查；不作为真实签名或权限迁移证据。

## Apple 官方依据

- [TN3127: Inside Code Signing: Requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements)：DR 用于跨版本代码身份与隐私授权；ad-hoc 身份绑定单个构建。
- [TN2206: macOS Code Signing In Depth](https://developer.apple.com/library/archive/technotes/tn2206/)：DR 稳定性、Keychain 与信任策略的区别；自签身份适用边界。
- [Code Signing Tasks](https://developer.apple.com/library/archive/documentation/Security/Conceptual/CodeSigningGuide/Procedures/Procedures.html)：自签身份用于内部开发测试、同一标识和 DR 的版本识别、嵌套代码从内向外签名。
- [TN3137: On Mac keychain APIs and implementations](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains)：两套 Keychain 实现及不同访问控制模型。
- [Developer account overview](https://developer.apple.com/help/account/basics/about-your-developer-account)：免费 Personal Team 与会员能力边界。
- [Signing your apps for Gatekeeper](https://developer.apple.com/developer-id/)：Developer ID 与公证的正式分发用途。

本机 `man codesign` 另外说明了 `--preserve-metadata` 的明确选项、链接器签名例外、证书提取格式与签名非事务性。脚本对未知或失败结果采取退出处理。
