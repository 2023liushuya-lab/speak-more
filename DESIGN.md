# Speak More visual system

## Current direction
2026-10-27: macOS system typography, warm near-white canvas, neutral stone sidebar, graphite text and a small system-blue focus/control accent. Reference Apple Human Interface Guidelines for familiar controls, hierarchy, legibility and progress feedback. Keep the approved navigation and one-page settings architecture.

## Identity
Original monochrome open-mouth + two sound-wave mark, editable at `openless-all/app/public/brand/speech-mark.svg`. Dock/Finder use the light rounded tile from `app-icon.svg`; menu bar uses a separate transparent template glyph, so macOS supplies the appropriate tint. Sidebar is static and quiet. Previous Microsoft emoji assets and their attribution remain in the source but are no longer the product icon.

## Recorder
No outside panel. 128-point waveform, 232-point visible footprint including two 44-point hit targets. Recording amplitude follows actual RMS with a quick attack and slower release. Processing changes immediately to a small travelling wave independent of microphone input; it is an indeterminate activity indicator, with no invented percent or completion estimate. Short labels identify recording, processing, warming and insertion. Confirm disappears during processing; cancel remains until native insertion commits. Three neutral paths with local contrast halos remain readable over documents. Reduced motion stops time animation and preserves status text and controls.

## Surfaces
History, dictionary and one Prompt share an 820-point reading width, consistent heading scale and quiet actions. Settings remains one scrolling page with five logical groups; aligned labels, native semantic selects, light borders, keyboard focus rings and compact switch controls. No new dashboard, modes, settings tabs or decorative motion. Light and dark palettes preserve semantic error/success distinctions.

## Verification boundary
Browser mock screenshots validate layout, not service configuration or native ASR/insertion. Native helper behavior tests validate controls and waveform state. Compiled development bundles require actual macOS verification and do not imply Apple notarization, five-app compatibility or Typeless performance parity.
