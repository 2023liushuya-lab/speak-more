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
/** Legacy wave geometry retained for existing consumers; the recorder uses silverBars. */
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

/** Same 31-bar geometry and 120ms exponential settling as the native renderer. */
export function silverBars(level: number, time: number, blend: number, reduced: boolean) {
  const safe = Number.isFinite(level) ? Math.max(0, Math.min(1, level)) : 0;
  const t = reduced ? 0 : time;
  const amount = Math.max(0, Math.min(1, blend));
  return Array.from({ length: 31 }, (_, i) => {
    const u = i / 30;
    const envelope = Math.max(0, Math.sin(Math.PI * u)) ** 0.8;
    const wave = 0.38 + 0.62 * Math.abs(Math.sin(i * 0.39 - t * Math.PI));
    const recording = 2 + envelope * 16 * Math.sqrt(Math.min(1, safe / 0.35)) * wave;
    const light = (0.5 + 0.5 * Math.cos(u * Math.PI * 2 - t * Math.PI)) ** 7;
    const processing = 2 + 6 * light;
    return {
      height: recording * (1 - amount) + processing * amount,
      opacity: (0.37 + 0.63 * envelope) * (1 - amount) + (0.24 + 0.76 * light) * amount,
    };
  });
}
export function settleSilver(value: number, target: number, dt: number, reduced: boolean) {
  return reduced ? target : value + (target - value) * (1 - Math.exp(-dt / 0.12));
}

/** Workflow milestones, not a time estimate or provider completion percentage. */
export function processingProgress(phase: string): number {
  switch (phase) {
    case 'transcribing':
      return 0.18;
    case 'polishing':
      return 0.65;
    case 'inserting':
      return 0.9;
    case 'done':
    case 'completed':
      return 1;
    default:
      return 0;
  }
}
