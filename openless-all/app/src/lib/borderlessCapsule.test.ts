import {
  CAPSULE_BAR_COUNT,
  CAPSULE_BAR_REST_HEIGHT,
  CAPSULE_COMPACT_WIDTH,
  CAPSULE_EXPANDED_WIDTH,
  CAPSULE_HEIGHT,
  approachCapsule,
  capsuleBarSamples,
  capsuleControls,
  capsuleExpanded,
  processingProgress,
  pushCapsuleLevel,
  controlsReady,
} from './borderlessCapsule';

const assert = (value: unknown, message: string) => {
  if (!value) throw new Error(message);
};

// Control availability across dictation states
assert(!capsuleControls('recording', true, false).confirm, 'cannot finish before first PCM');
assert(capsuleControls('recording', true, false).cancel, 'startup remains cancellable');
assert(capsuleControls('recording', false, false).confirm, 'real recording can finish');
assert(!capsuleControls('polishing', false, false).confirm, 'processing cannot submit again');
assert(capsuleControls('polishing', false, false).cancel, 'processing remains cancellable');
assert(!capsuleControls('done', false, false).cancel, 'completed cannot cancel');
assert(!capsuleControls('recording', false, true).confirm, 'leaving cannot submit');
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

// Dimensions & hover/focus expansion
assert(
  CAPSULE_COMPACT_WIDTH === 104 && CAPSULE_EXPANDED_WIDTH === 164 && CAPSULE_HEIGHT === 46,
  'capsule dimensions match DESIGN.md (104x46 compact, 164x46 expanded)',
);
assert(!capsuleExpanded(true, false, false), 'rest state stays compact');
assert(capsuleExpanded(true, true, false), 'hover expands interactive capsule');
assert(capsuleExpanded(true, false, true), 'keyboard focus expands interactive capsule');
assert(!capsuleExpanded(false, true, true), 'non-interactive capsule stays compact');
assert(!capsuleExpanded(true, true, true, true), 'preview capsule stays compact');

// 10-bar audio-driven waveform: silence settles to dots with no idle sine motion
assert(CAPSULE_BAR_COUNT === 10, 'waveform uses 10 bars');
const silent = capsuleBarSamples(Array(10).fill(0));
assert(silent.length === 10, 'bar samples count is 10');
assert(
  silent.every((height) => height === CAPSULE_BAR_REST_HEIGHT),
  'silence settles every bar to a 3pt dot without decorative idle motion',
);
assert(
  JSON.stringify(capsuleBarSamples(Array(10).fill(0))) ===
    JSON.stringify(capsuleBarSamples(Array(10).fill(0))),
  'silence output is deterministic with no time-driven idle oscillation',
);

const speechLevels = Array(10).fill(0);
speechLevels[5] = 0.5;
const speechBars = capsuleBarSamples(speechLevels);
assert(speechBars[5] > speechBars[0] * 3, 'bars respond to real microphone RMS');
assert(
  capsuleBarSamples(Array(10).fill(Number.NaN)).every(Number.isFinite),
  'invalid RMS values are sanitized',
);

const rolled = pushCapsuleLevel(Array(10).fill(0), 0.4, false);
assert(
  rolled.length === 10 && rolled[9] === 0.4 && rolled[0] === 0,
  'normal mode rolls recent levels',
);
const reducedRoll = pushCapsuleLevel(Array(10).fill(0), 0.4, true);
assert(
  reducedRoll.length === 10 && reducedRoll.every((value) => value === 0.4),
  'reduced motion fills all bars uniformly',
);

// 120ms exponential blend
let mix = 0;
for (let i = 0; i < 18; i++) {
  const next = approachCapsule(mix, 1, 1 / 60, false);
  assert(next > mix && next - mix < 0.14, 'phase transition has no sudden jump');
  mix = next;
}
assert(mix > 0.9 && mix < 1, 'transition settles within 300ms');
assert(approachCapsule(0, 1, 0.016, true) === 1, 'reduced motion switches immediately');
assert(!controlsReady(true, 0.949), 'ignore clicks during expansion');
assert(controlsReady(true, 0.95), 'accept at native opacity threshold');
assert(!controlsReady(false, 1), 'collapse disarms immediately');

// Workflow stage progress milestones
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

console.log('borderless capsule 10-bar & interaction behavior passed');
