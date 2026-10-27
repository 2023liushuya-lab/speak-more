import { capsuleControls, waveformPoints } from './borderlessCapsule';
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
