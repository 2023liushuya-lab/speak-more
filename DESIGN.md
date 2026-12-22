# Speak More visual system

## Current direction
2026-11-23 (updated): Typeless-inspired monochrome neutral macOS desktop system—pure white canvas (`#ffffff`) and quiet cool-gray sidebar (`#f7f7f8`) in light mode, inverted charcoal (`#161618` / `#1d1d20` / `#111113`) in dark mode, graphite ink (`#18181b` / `#f4f4f5`) and neutral active pill (`#eaecef` / `rgba(255,255,255,0.09)`), with zero blue-on-black accent clashes, zero card shadows, and zero decorative gradients. Primary actions use solid monochrome pill CTAs (`9999px`: `#18181b` in light, `#f4f4f5` in dark) with subtle press feedback (`scale(0.97)`); secondary actions and inputs use `8–10px` radii. Keep the approved navigation, 820-point reading rail, one-page five-group settings architecture, and native recorder capsule.

## Identity
Approved folded S ribbon + three voice bars. The AI-assisted transparent master is versioned at `assets/brand/speak-more-master.png`; Dock/Finder and the sidebar use raster exports from that exact master. The menu bar uses a simplified transparent S + bars template at `openless-all/app/public/brand/speech-mark.svg`, so macOS supplies the appropriate tint. Sidebar is static and quiet. Previous Microsoft emoji assets and their attribution remain in the source but are no longer the product icon.

## Recorder
2026-12-22 screenshot-matched direction, aligned to Typeless scale: a near-flat charcoal capsule with a restrained gray edge, 74×34 points at rest and 116×34 when hovered or keyboard-focused. Ten bright, round-ended 2-point bars (4-point pitch) show recent microphone amplitude; silence settles to dots without decorative idle motion. The expanded state has 24-point circular controls within 34-point hit targets: gray cancel circle with a light X, near-white complete circle with a dark checkmark. Keep the 120ms exponential state blend and fade controls in only as the shell has room for them; controls travel with the shell edge. Do not add silver gradients, top highlights, glows, labels or metallic textures.

After submission, bars settle into a centered 46×2.5-point track that accumulates at recognition, cleanup and insertion milestones. The track represents workflow stages, not an exact provider percentage or ETA; only successful completion fills it. Preserve 35ms attack / 90ms release, immediate submit disable, pre-commit cancellation, focus-safe native window behavior, reduced motion, and readable error text above the shell. The geometry exporter at `openless-all/app/native-capsule/examples/visual-reference.rs` renders the actual painter's shapes for review without opening a microphone.

按 Fn 即可开始录音，不要求当时位于输入框，不查询或绑定启动时的焦点控件；只保留权限、安全输入和敏感应用的粗粒度保护。录音和整理期间可以换应用、输入框或移动光标；文字准备好后，在实际回填前绑定当前输入位置一次，随后保持目标校验。密码框与不可编辑目标不能接收回填，失败时保留结果并提供手动重试。整理上下文仅在结束录音时按偏好采集，不因最终输入位置变化追加读取或发送。

普通输入框的回填按当前控件能力统一处理，不设置业务场景或应用名称白名单。缺少焦点时，只对经过身份及隐私检查的当前应用协商其支持的辅助功能属性；不支持框架属性的原生应用仍可进行限时的只读焦点重查。权限、系统安全输入、密码框和提交期间的目标保护不因兼容协商而放宽；系统不暴露的自绘控件不能被当成已验证可写入的输入框。

## First run
A standalone four-step setup workspace owns the initial window: permissions, recognition, cleanup, shortcut/first-use instructions. It reuses the real service forms and saved channels. Permissions and local-model activation or provider checks gate progress. Users can defer setup and reopen it in Settings. No background download or chargeable validation happens just by opening the guide.

## Surfaces
History groups records by local day (`今天` / `昨天` / date) inside light-bordered cards with compact `HH:mm` rows and hover-revealed copy buttons that confirm inline (`已复制 ✓`). Dictionary pairs a compact single-line add bar and header overflow menu (`⋯`) with a responsive 3-column card grid where edit/delete actions reveal on hover. One Prompt uses a clean editor with `⌘S` save and minimal chrome. Settings uses a balanced two-column form (`340px` right control rail), section icons, concise copy, uniform `36px` inputs, `2px` neutral focus rings, and compact `36×21` switches. Light and dark monochrome palettes preserve WCAG AA text contrast and semantic error/success distinctions.

## Verification boundary
Browser mock screenshots validate layout, not service configuration or native ASR/insertion. Native helper behavior tests validate controls and waveform state. Compiled development bundles require actual macOS verification and do not imply Apple notarization, five-app compatibility or Typeless performance parity.

处理进度条从左向右累计填充，按后端识别、整理、回填阶段推进；只有成功完成才走满。阶段内部不返回精确工作量，因此不显示百分比、不按时长循环或自动走满；失败和取消不展示完成。

仅在识别失败或明确未回填时，用同一石墨色视觉自动显示简短的重试浮条，提供关闭和重试。成功、无需回填及已发送粘贴但结果未确认时保持安静，不把未确认当作失败。用户仍可从历史主动重试未知结果，并先确认未填入以避免重复。浮条不激活窗口，透明区域不拦截鼠标；用户回到输入框后明确点击重试，真正写入前选取当前光标。开始新录音即收起旧条，历史里的恢复入口继续保留到缓存过期。

自动学词实际保存成功后，显示约 2.4 秒的“已将「词语」加入词典”提示。提示不抢焦点，整块可穿透鼠标；重复词、保存失败和手动加词不冒出成功提示。录音和整理优先，旧提示的计时器不得关闭新任务界面。
