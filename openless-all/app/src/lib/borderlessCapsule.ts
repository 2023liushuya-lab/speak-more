export function capsuleControls(
  state: string,
  warming: boolean,
  leaving: boolean,
  committing = false,
) {
  return {
    cancel: !committing && !leaving && ['recording', 'transcribing', 'polishing'].includes(state),
    confirm: !committing && !leaving && !warming && state === 'recording',
  };
}
/** Same normalized geometry as native-capsule/src/borderless.rs. */
export function waveformPoints(
  level: number,
  time: number,
  layer: number,
  reduced: boolean,
  processing = false,
): number[][] {
  const safe = Number.isFinite(level) ? Math.max(0, Math.min(1, level)) : 0;
  // Processing is an indeterminate activity signal, never a microphone meter
  // or an invented estimate of how much work has completed.
  const amplitude = processing ? 4.5 : 1.2 + 12 * Math.sqrt(Math.min(1, safe / 0.35));
  return Array.from({ length: 101 }, (_, i) => {
    const x = i / 100;
    const phase =
      x * Math.PI * 2 * (processing ? 2 : 1.5 + layer * 0.16) +
      layer * 0.9 -
      (reduced ? 0 : time * (processing ? 3.2 : 2.4));
    return [
      (x - 0.5) * 128,
      Math.sin(phase) * Math.sin(Math.PI * x) ** 2 * amplitude * (1 - layer * 0.11),
    ];
  });
}
