import { useEffect, useRef, useState } from 'react';
import { VoiceOrbStage } from './VoiceOrbStage';
import { Icon } from './Icon';
import { useReducedMotion } from '../lib/motion';
import type { OS } from './WindowChrome';
import type { CapsuleState, CapsuleStyle } from '../lib/types';
import {
  capsuleControls,
  silverBars,
  settleSilver,
  processingProgress,
} from '../lib/borderlessCapsule';
import './CapsuleStyles.css';
import './OpenLessCapsule.css';
export const DEFAULT_CAPSULE_EXIT_MS = 150;
export function CapsuleWaveform({
  level,
  active = true,
  processing = false,
  phase = 'recording',
}: {
  level: number;
  active?: boolean;
  processing?: boolean;
  phase?: string;
}) {
  const root = useRef<SVGSVGElement>(null);
  const input = useRef({ level, active, processing, phase });
  input.current = { level, active, processing, phase };
  const animation = useRef({ smoothed: 0, blend: processing ? 1 : 0, time: 0, progress: 0 });
  const reduced = useReducedMotion();
  const running = active || processing;
  useEffect(() => {
    let frame = 0,
      previous = 0;
    const draw = (now: number) => {
      const dt = previous ? Math.min(0.05, (now - previous) / 1000) : 0.016;
      previous = now;
      const { level, active, processing, phase } = input.current;
      const state = animation.current;
      if (active && !processing) state.progress = 0;
      const target = Number.isFinite(level) && active ? Math.max(0, Math.min(1, level)) : 0;
      // Keep the last speech envelope while it morphs; do not remount on phase changes.
      if (!processing)
        state.smoothed = reduced
          ? target
          : state.smoothed +
            (target - state.smoothed) *
              (1 - Math.exp(-dt / (target > state.smoothed ? 0.035 : 0.09)));
      state.blend = settleSilver(state.blend, processing ? 1 : 0, dt, reduced);
      if (!reduced) state.time += dt;
      const bars = silverBars(state.smoothed, state.time, state.blend, reduced);
      Array.from(root.current?.querySelectorAll('[data-wavebar]') ?? []).forEach((bar, i) => {
        bar.setAttribute('y', String(12 - bars[i].height / 2));
        bar.setAttribute('height', String(bars[i].height));
        bar.setAttribute('opacity', String(bars[i].opacity * (1 - state.blend)));
      });
      const track = root.current?.querySelector('[data-progress-track]');
      const segment = root.current?.querySelector('[data-progress-segment]');
      const trackWidth = 62 + 30 * state.blend;
      track?.setAttribute('opacity', String(0.18 * state.blend));
      track?.setAttribute('width', String(trackWidth));
      // Only real workflow transitions advance the target; elapsed time never does.
      const goal = Math.max(state.progress, processingProgress(phase));
      state.progress = phase === 'done' ? 1 : settleSilver(state.progress, goal, dt, reduced);
      segment?.setAttribute('x', '1');
      segment?.setAttribute('width', String(trackWidth * state.progress));
      segment?.setAttribute('opacity', String(0.94 * state.blend));
      if (!reduced && (active || processing)) frame = requestAnimationFrame(draw);
    };
    draw(performance.now());
    return () => cancelAnimationFrame(frame);
  }, [running, reduced, reduced ? level : undefined, reduced ? processing : undefined, phase]);
  return (
    <svg
      ref={root}
      className="sm-recording-wave"
      width="64"
      height="24"
      viewBox="0 0 64 24"
      role={processing ? 'progressbar' : undefined}
      aria-label={
        processing
          ? phase === 'done'
            ? '已完成'
            : phase === 'polishing'
              ? '正在整理'
              : phase === 'inserting'
                ? '正在填入'
                : '正在识别'
          : undefined
      }
      aria-valuetext={processing ? '识别、整理、回填的阶段进度' : undefined}
      aria-hidden={processing ? undefined : true}
    >
      {Array.from({ length: 31 }, (_, i) => (
        <rect
          data-wavebar
          key={i}
          x={1.25 + i * 2}
          y="11"
          width="1.5"
          height="2"
          rx="1"
          fill="currentColor"
        />
      ))}
      <rect
        data-progress-track
        x="1"
        y="10.5"
        width="62"
        height="3"
        rx="1.5"
        fill="currentColor"
        opacity="0"
      />
      <rect
        data-progress-segment
        x="1"
        y="10.5"
        width="0"
        height="3"
        rx="1.5"
        fill="currentColor"
        opacity="0"
      />
    </svg>
  );
}

interface OpenLessPillProps {
  os?: OS;
  state: CapsuleState;
  committing?: boolean;
  level: number;
  insertedChars?: number;
  message?: string;
  operating?: boolean;
  translation?: boolean;
  warming?: boolean;
  leaving?: boolean;
  onCancel?: () => void;
  onConfirm?: () => void;
  preview?: boolean;
}
export function OpenLessPill({
  state,
  committing = false,
  level,
  message,
  warming = false,
  leaving = false,
  onCancel,
  onConfirm,
  preview = false,
}: OpenLessPillProps) {
  const controls = capsuleControls(state, warming, leaving, committing);
  const processing = !committing && (state === 'transcribing' || state === 'polishing');
  const [submitted, setSubmitted] = useState(false);
  const [cancelled, setCancelled] = useState(false);
  useEffect(() => {
    if (state === 'recording') {
      setSubmitted(false);
      setCancelled(false);
    }
  }, [state]);
  const cancelRef = useRef(onCancel);
  cancelRef.current = onCancel;
  useEffect(() => {
    if (!controls.cancel || preview || cancelled) return;
    const cancel = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !event.repeat) {
        event.preventDefault();
        setCancelled(true);
        cancelRef.current?.();
      }
    };
    window.addEventListener('keydown', cancel);
    return () => window.removeEventListener('keydown', cancel);
  }, [controls.cancel, preview, cancelled]);
  const notice = state === 'error' ? message || '处理失败，请重试' : '';
  return (
    <div
      className="sm-borderless-capsule"
      data-processing={processing || committing || state === 'done'}
      data-leaving={leaving}
      style={{ opacity: leaving ? 0 : 1 }}
    >
      <button
        type="button"
        className="sm-recording-action"
        aria-label="取消录音"
        aria-hidden={committing || state === 'done'}
        style={{ visibility: committing || state === 'done' ? 'hidden' : undefined }}
        disabled={!controls.cancel || preview || cancelled}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => {
          setCancelled(true);
          onCancel?.();
        }}
      >
        <Icon name="close" size={23} strokeWidth={1.7} />
      </button>
      <CapsuleWaveform
        level={level}
        active={state === 'recording' && !warming && !leaving}
        processing={
          processing ||
          committing ||
          state === 'done' ||
          warming ||
          (submitted && state === 'recording')
        }
        phase={committing ? 'inserting' : state}
      />
      <button
        type="button"
        className="sm-recording-action"
        aria-label="完成录音"
        aria-hidden={processing || committing || state === 'done'}
        style={{
          opacity: processing || committing || submitted || state === 'done' ? 0 : undefined,
          pointerEvents:
            processing || committing || submitted || state === 'done' ? 'none' : undefined,
        }}
        disabled={!controls.confirm || preview || submitted || cancelled}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => {
          setSubmitted(true);
          onConfirm?.();
        }}
      >
        <Icon name="check" size={26} strokeWidth={1.7} />
      </button>
      <span
        className="sm-recording-notice"
        role={state === 'error' ? 'alert' : 'status'}
        aria-live="polite"
      >
        {notice}
      </span>
      <span className="sm-recording-sr" role="status">
        {committing
          ? '正在填入'
          : warming
            ? '正在启动'
            : processing
              ? '正在整理'
              : state === 'recording'
                ? '正在录音'
                : ''}
      </span>
    </div>
  );
}

export function CapsuleStylePreview({ style }: { style: CapsuleStyle }) {
  return (
    <div className="ol-capsule-style-preview" data-style={style} aria-hidden="true">
      {style === 'siri' ? (
        <div className="ol-siri-capsule-preview">
          <VoiceOrbStage os="mac" state="recording" level={0.2} />
        </div>
      ) : (
        <OpenLessPill state="recording" level={0.2} preview />
      )}
    </div>
  );
}
