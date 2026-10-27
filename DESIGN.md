# Speak More visual system

## Current direction
2026-10-27: macOS system typography, warm near-white canvas, neutral stone sidebar, graphite text and a small system-blue focus/control accent. Reference Apple Human Interface Guidelines for familiar controls, hierarchy, legibility and progress feedback. Keep the approved navigation and one-page settings architecture.

## Identity
Approved folded S ribbon + three voice bars. The AI-assisted transparent master is versioned at `assets/brand/speak-more-master.png`; Dock/Finder and the sidebar use raster exports from that exact master. The menu bar uses a simplified transparent S + bars template at `openless-all/app/public/brand/speech-mark.svg`, so macOS supplies the appropriate tint. Sidebar is static and quiet. Previous Microsoft emoji assets and their attribution remain in the source but are no longer the product icon.

## Recorder
No outside panel. 128-point waveform, 232-point visible footprint including two 44-point hit targets. Recording amplitude follows actual RMS with a quick attack and slower release. Processing changes immediately to a 128-point indeterminate progress rail, with no invented percent or completion estimate. Normal recording and processing have no visible status text; accessible labels remain. Confirm disappears during processing; cancel remains until native insertion commits. Reduced motion uses a static progress segment. Errors retain useful visible text.

## First run
A standalone four-step setup workspace owns the initial window: permissions, recognition, cleanup, shortcut/first-use instructions. It reuses the real service forms and saved channels. Permissions and local-model activation or provider checks gate progress. Users can defer setup and reopen it in Settings. No background download or chargeable validation happens just by opening the guide.

## Surfaces
History, dictionary and one Prompt share an 820-point reading width, consistent heading scale and quiet actions. Settings remains one scrolling page with five logical groups; aligned labels, native semantic selects, light borders, keyboard focus rings and compact switch controls. No new dashboard, modes, settings tabs or decorative motion. Light and dark palettes preserve semantic error/success distinctions.

## Verification boundary
Browser mock screenshots validate layout, not service configuration or native ASR/insertion. Native helper behavior tests validate controls and waveform state. Compiled development bundles require actual macOS verification and do not imply Apple notarization, five-app compatibility or Typeless performance parity.
