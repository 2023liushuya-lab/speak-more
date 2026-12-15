export const CAPSULE_COMPACT_WIDTH = 104;
export const CAPSULE_EXPANDED_WIDTH = 164;
export const CAPSULE_HEIGHT = 46;
export const CAPSULE_BAR_COUNT = 10;
export const CAPSULE_BAR_REST_HEIGHT = 3;
export const CAPSULE_SAMPLE_INTERVAL_S = 0.045;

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

export function capsuleExpanded(
  interactive: boolean,
  hovered: boolean,
  focused: boolean,
  preview = false,
): boolean {
  return Boolean(interactive && !preview && (hovered || focused));
}

function sanitizeLevel(level: number): number {
  return Number.isFinite(level) ? Math.max(0, Math.min(1, level)) : 0;
}

/**
 * Push a smoothed microphone level into the 10-bar rolling history.
 * Reduced motion fills all bars uniformly with no scrolling wave.
 */
export function pushCapsuleLevel(
  levels: readonly number[],
  nextLevel: number,
  reduced: boolean,
): number[] {
  const safe = sanitizeLevel(nextLevel);
  if (reduced) {
    return Array.from({ length: CAPSULE_BAR_COUNT }, () => safe);
  }
  const normalized = Array.from({ length: CAPSULE_BAR_COUNT }, (_, i) =>
    sanitizeLevel(levels[i] ?? 0),
  );
  return [...normalized.slice(1), safe];
}

/**
 * Same 10-bar geometry as `native-capsule/src/borderless.rs::bar_samples`:
 * recent microphone levels drive bar height, silence settles to 3pt dots with
 * no decorative sine wave or idle motion.
 */
export function capsuleBarSamples(levels: readonly number[]): number[] {
  return Array.from({ length: CAPSULE_BAR_COUNT }, (_, index) => {
    const safe = sanitizeLevel(levels[index] ?? 0);
    const envelope = Math.max(0.12, Math.sin((Math.PI * index) / (CAPSULE_BAR_COUNT - 1)));
    return CAPSULE_BAR_REST_HEIGHT + 23 * Math.sqrt(Math.min(1, safe / 0.35)) * envelope;
  });
}

/** Same 120ms exponential blend as `native-capsule/src/borderless.rs::approach`. */
export function approachCapsule(
  value: number,
  target: number,
  dt: number,
  reduced: boolean,
): number {
  return reduced ? target : value + (target - value) * (1 - Math.exp(-dt / 0.12));
}

export function controlsReady(expanded: boolean, opacity: number): boolean {
  return expanded && opacity >= 0.95;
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
