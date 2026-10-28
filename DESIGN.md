# Speak More visual system

## Current direction
2026-10-27: macOS system typography, warm near-white canvas, neutral stone sidebar, graphite text and a small system-blue focus/control accent. Reference Apple Human Interface Guidelines for familiar controls, hierarchy, legibility and progress feedback. Keep the approved navigation and one-page settings architecture.

## Identity
Approved folded S ribbon + three voice bars. The AI-assisted transparent master is versioned at `assets/brand/speak-more-master.png`; Dock/Finder and the sidebar use raster exports from that exact master. The menu bar uses a simplified transparent S + bars template at `openless-all/app/public/brand/speech-mark.svg`, so macOS supplies the appropriate tint. Sidebar is static and quiet. Previous Microsoft emoji assets and their attribution remain in the source but are no longer the product icon.

## Recorder
2026-10-28 refined direction: smoke-silver dark capsule, 136×30 points. Recording retains the 31 RMS bars; after submission they settle into one fine horizontal track that fills from its fixed left edge at recognition, cleanup and insertion milestones, extending into the vacated submit area. The track represents workflow stages rather than an exact provider percentage or ETA; only successful completion fills it. Preserve 120ms exponential phase blending, the continuous animation clock across recognition/cleanup, 35ms attack / 90ms release, 44-point action targets, immediate submit disable, pre-commit cancellation, and no visible status label. Reduced motion applies the same stage targets immediately. Errors retain readable visible text above the shell.

## First run
A standalone four-step setup workspace owns the initial window: permissions, recognition, cleanup, shortcut/first-use instructions. It reuses the real service forms and saved channels. Permissions and local-model activation or provider checks gate progress. Users can defer setup and reopen it in Settings. No background download or chargeable validation happens just by opening the guide.

## Surfaces
History, dictionary and one Prompt share an 820-point reading width, consistent heading scale and quiet actions. Settings remains one scrolling page with five logical groups; aligned labels, native semantic selects, light borders, keyboard focus rings and compact switch controls. No new dashboard, modes, settings tabs or decorative motion. Light and dark palettes preserve semantic error/success distinctions.

## Verification boundary
Browser mock screenshots validate layout, not service configuration or native ASR/insertion. Native helper behavior tests validate controls and waveform state. Compiled development bundles require actual macOS verification and do not imply Apple notarization, five-app compatibility or Typeless performance parity.

处理进度条从左向右累计填充，按后端识别、整理、回填阶段推进；只有成功完成才走满。阶段内部不返回精确工作量，因此不显示百分比、不按时长循环或自动走满；失败和取消不展示完成。
