import { capsuleControls, waveformPoints, silverBars, settleSilver } from './borderlessCapsule';
const assert = (value: unknown, message: string) => {
  if (!value) throw new Error(message);
};
assert(!capsuleControls('recording', true, false).confirm, 'cannot finish before first PCM');
assert(capsuleControls('recording', true, false).cancel, 'startup remains cancellable');
assert(capsuleControls('recording', false, false).confirm, 'real recording can finish');
assert(!capsuleControls('polishing', false, false).confirm, 'processing cannot submit again');
assert(capsuleControls('polishing', false, false).cancel, 'processing remains cancellable');
assert(!capsuleControls('done', false, false).cancel, 'completed cannot cancel');
assert(!capsuleControls('recording', false, true).confirm, 'leaving cannot submit');
const peak = (points: number[][]) => Math.max(...points.map((p) => Math.abs(p[1])));
assert(
  peak(waveformPoints(0.8, 0, 0, false)) > peak(waveformPoints(0, 0, 0, false)) * 3,
  'RMS changes amplitude',
);
assert(
  JSON.stringify(waveformPoints(0.4, 0, 2, true)) ===
    JSON.stringify(waveformPoints(0.4, 100, 2, true)),
  'reduced motion stops time animation',
);
assert(
  waveformPoints(NaN, 0, 0, false).every((p) => p.every(Number.isFinite)),
  'invalid meter cannot corrupt SVG',
);
assert(
  waveformPoints(1, 0, 0, false)[100][0] - waveformPoints(1, 0, 0, false)[0][0] === 128,
  'compact 128 point wave',
);
assert(
  JSON.stringify(waveformPoints(0, 1, 1, false, true)) ===
    JSON.stringify(waveformPoints(1, 1, 1, false, true)),
  'processing must not pretend to measure microphone input',
);
assert(
  JSON.stringify(waveformPoints(0, 1, 1, false, true)) !==
    JSON.stringify(waveformPoints(0, 2, 1, false, true)),
  'indeterminate activity keeps moving',
);
assert(
  JSON.stringify(waveformPoints(0, 1, 1, true, true)) ===
    JSON.stringify(waveformPoints(0, 2, 1, true, true)),
  'processing respects reduced motion',
);
console.log('borderless capsule behavior passed');
assert(
  !capsuleControls('polishing', false, false, true).cancel,
  'native commit disables cancellation',
);
assert(
  !capsuleControls('recording', false, false, true).confirm,
  'commit flag overrides stale recording frame',
);
assert(
  capsuleControls('polishing', false, false, false).cancel,
  'precommit processing stays cancellable',
);

const barsPeak = (level: number) =>
  Math.max(...silverBars(level, 0, 0, false).map((b) => b.height));
assert(barsPeak(0.8) > barsPeak(0) * 3, 'silver bars follow actual RMS');
assert(
  JSON.stringify(silverBars(0, 1, 1, false)) === JSON.stringify(silverBars(1, 1, 1, false)),
  'settled processing ignores audio',
);
assert(
  JSON.stringify(silverBars(0.5, 1, 1, true)) === JSON.stringify(silverBars(0.5, 99, 1, true)),
  'reduce motion freezes processing',
);
assert(
  silverBars(NaN, 1, 0, false).every((b) => Number.isFinite(b.height)),
  'invalid RMS is sanitized',
);
let mix = 0;
for (let i = 0; i < 18; i++) {
  const next = settleSilver(mix, 1, 1 / 60, false);
  assert(next > mix && next - mix < 0.14, 'phase transition has no sudden jump');
  mix = next;
}
assert(mix > 0.9 && mix < 1, 'transition settles within 300ms');
assert(settleSilver(0, 1, 0.016, true) === 1, 'reduce motion switches immediately');
console.log('silver capsule motion passed');

const { processingProgress } = await import('./borderlessCapsule');
const milestones = ['transcribing', 'polishing', 'inserting', 'done'].map(processingProgress);
assert(
  milestones.every((v, i) => v > (milestones[i - 1] ?? 0)),
  'real stages advance monotonically',
);
assert(
  milestones.slice(0, -1).every((v) => v < 1),
  'never complete before successful insertion',
);
assert(processingProgress('done') === 1, 'success fills the whole track');
assert(
  processingProgress('cancelled') === 0 && processingProgress('error') === 0,
  'failure/cancel never manufacture completion',
);
