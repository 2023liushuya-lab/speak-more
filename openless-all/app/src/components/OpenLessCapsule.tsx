import { useEffect, useRef, useState } from 'react';
import { VoiceOrbStage } from './VoiceOrbStage';
import { Icon } from './Icon';
import { useReducedMotion } from '../lib/motion';
import type { OS } from './WindowChrome';
import type { CapsuleState, CapsuleStyle } from '../lib/types';
import { capsuleControls, waveformPoints } from '../lib/borderlessCapsule';
import './CapsuleStyles.css';
import './OpenLessCapsule.css';
export const DEFAULT_CAPSULE_EXIT_MS = 150;
export function CapsuleWaveform({
  level,
  active = true,
  processing = false,
}: {
  level: number;
  active?: boolean;
  processing?: boolean;
}) {
  const root = useRef<SVGSVGElement>(null);
  const input = useRef(level);
  input.current = level;
  const reduced = useReducedMotion();
  useEffect(() => {
    let frame = 0,
      previous = 0,
      smoothed = 0;
    const draw = (now: number) => {
      const dt = previous ? Math.min(50, now - previous) : 16;
      previous = now;
      const target =
        Number.isFinite(input.current) && active ? Math.max(0, Math.min(1, input.current)) : 0;
      smoothed = reduced
        ? target
        : smoothed + (target - smoothed) * (1 - Math.exp(-dt / (target > smoothed ? 35 : 90)));
      const paths = root.current?.children;
      if (paths)
        Array.from(paths).forEach((path, index) => {
          const points = waveformPoints(smoothed, now / 1000, index, reduced, processing);
          path.setAttribute(
            'd',
            points
              .map(([x, y], i) => `${i ? 'L' : 'M'}${(x + 64).toFixed(2)},${(y + 18).toFixed(2)}`)
              .join(' '),
          );
        });
      if (!reduced && (active || processing)) frame = requestAnimationFrame(draw);
    };
    draw(performance.now());
    return () => cancelAnimationFrame(frame);
  }, [active, processing, reduced, reduced ? level : undefined]);
  return (
    <svg
      ref={root}
      className="sm-recording-wave"
      width="128"
      height="36"
      viewBox="0 0 128 36"
      role={processing ? 'progressbar' : undefined}
      aria-label={processing ? '正在整理' : undefined}
      aria-hidden={processing ? undefined : true}
    >
      {Array.from({ length: 3 }, (_, i) => (
        <path
          key={i}
          fill="none"
          stroke="currentColor"
          strokeWidth={i === 0 ? 1.8 : 1.25}
          opacity={1 - i * 0.24}
          strokeLinecap="round"
        />
      ))}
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
  const notice =
    state === 'error'
      ? message || '处理失败，请重试'
      : committing
        ? '正在填入'
        : warming
          ? '正在启动'
          : processing
            ? '正在整理'
            : state === 'recording'
              ? '正在录音'
              : '';
  return (
    <div
      className="sm-borderless-capsule"
      data-processing={processing}
      data-leaving={leaving}
      style={{ opacity: leaving ? 0 : 1 }}
    >
      <button
        type="button"
        className="sm-recording-action"
        aria-label="取消录音"
        aria-hidden={committing}
        style={{ visibility: committing ? 'hidden' : undefined }}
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
        active={state === 'recording' && !warming && !leaving && !committing}
        processing={processing}
      />
      <button
        type="button"
        className="sm-recording-action"
        aria-label="完成录音"
        aria-hidden={processing || committing}
        style={{ visibility: processing || committing ? 'hidden' : undefined }}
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
