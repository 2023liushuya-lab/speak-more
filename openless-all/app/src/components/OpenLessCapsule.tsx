import { useEffect, useRef, useState } from 'react';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { VoiceOrbStage } from './VoiceOrbStage';
import { Icon } from './Icon';
import { useReducedMotion } from '../lib/motion';
import type { OS } from './WindowChrome';
import type { CapsuleState, CapsuleStyle } from '../lib/types';
import {
  CAPSULE_BAR_COUNT,
  CAPSULE_COMPACT_WIDTH,
  CAPSULE_EXPANDED_WIDTH,
  CAPSULE_HEIGHT,
  controlsReady,
  CAPSULE_BAR_REST_HEIGHT,
  CAPSULE_SAMPLE_INTERVAL_S,
  approachCapsule,
  capsuleBarSamples,
  capsuleControls,
  capsuleExpanded,
  processingProgress,
  pushCapsuleLevel,
} from '../lib/borderlessCapsule';
import './CapsuleStyles.css';
import './OpenLessCapsule.css';

export const DEFAULT_CAPSULE_EXIT_MS = 150;

const WAVE_VIEWBOX_WIDTH = 64;
const WAVE_VIEWBOX_HEIGHT = 28;
const WAVE_BAR_WIDTH = 2.9;
const WAVE_BAR_RADIUS = 1.45;
const WAVE_BAR_START_OFFSET = -25.2;
const WAVE_BAR_STEP = 5.6;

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
  const animation = useRef({
    smoothed: 0,
    blend: processing ? 1 : 0,
    progress: 0,
    sampleElapsed: 0,
    levels: Array.from({ length: CAPSULE_BAR_COUNT }, () => 0),
  });
  const reduced = useReducedMotion();
  const running = active || processing;

  useEffect(() => {
    let frame = 0;
    let previous = 0;
    const draw = (now: number) => {
      const dt = previous ? Math.min(0.05, (now - previous) / 1000) : 0.016;
      previous = now;
      const { level, active, processing, phase } = input.current;
      const state = animation.current;
      if (active && !processing) state.progress = 0;

      const target = Number.isFinite(level) && active ? Math.max(0, Math.min(1, level)) : 0;
      if (!active && !processing) {
        state.smoothed = 0;
        state.sampleElapsed = 0;
        state.levels = Array.from({ length: CAPSULE_BAR_COUNT }, () => 0);
      } else if (!processing) {
        // Preserve 35ms attack / 90ms release smoothing, matching borderless.rs.
        state.smoothed = reduced
          ? target
          : state.smoothed +
            (target - state.smoothed) *
              (1 - Math.exp(-dt / (target > state.smoothed ? 0.035 : 0.09)));
        if (reduced) {
          state.levels = pushCapsuleLevel(state.levels, state.smoothed, true);
        } else {
          state.sampleElapsed += dt;
          if (state.sampleElapsed >= CAPSULE_SAMPLE_INTERVAL_S) {
            state.sampleElapsed %= CAPSULE_SAMPLE_INTERVAL_S;
            state.levels = pushCapsuleLevel(state.levels, state.smoothed, false);
          }
        }
      }

      state.blend = approachCapsule(state.blend, processing ? 1 : 0, dt, reduced);
      const heights = capsuleBarSamples(state.levels);
      const barOpacity = Math.max(0, 1 - state.blend);
      Array.from(root.current?.querySelectorAll('[data-wavebar]') ?? []).forEach((bar, i) => {
        const height = heights[i] ?? CAPSULE_BAR_REST_HEIGHT;
        bar.setAttribute('y', String(WAVE_VIEWBOX_HEIGHT / 2 - height / 2));
        bar.setAttribute('height', String(height));
        bar.setAttribute('opacity', String(barOpacity));
      });

      const track = root.current?.querySelector('[data-progress-track]');
      const segment = root.current?.querySelector('[data-progress-segment]');
      track?.setAttribute('opacity', String(0.18 * state.blend));
      // Only real workflow transitions advance the target; elapsed time never does.
      const goal = Math.max(state.progress, processingProgress(phase));
      state.progress = phase === 'done' ? 1 : approachCapsule(state.progress, goal, dt, reduced);
      segment?.setAttribute('width', String(WAVE_VIEWBOX_WIDTH * state.progress));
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
      width={WAVE_VIEWBOX_WIDTH}
      height={WAVE_VIEWBOX_HEIGHT}
      viewBox={`0 0 ${WAVE_VIEWBOX_WIDTH} ${WAVE_VIEWBOX_HEIGHT}`}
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
      {Array.from({ length: CAPSULE_BAR_COUNT }, (_, i) => {
        const centerX = WAVE_VIEWBOX_WIDTH / 2 + WAVE_BAR_START_OFFSET + i * WAVE_BAR_STEP;
        return (
          <rect
            data-wavebar
            key={i}
            x={centerX - WAVE_BAR_WIDTH / 2}
            y={WAVE_VIEWBOX_HEIGHT / 2 - CAPSULE_BAR_REST_HEIGHT / 2}
            width={WAVE_BAR_WIDTH}
            height={CAPSULE_BAR_REST_HEIGHT}
            rx={WAVE_BAR_RADIUS}
            fill="currentColor"
          />
        );
      })}
      <rect
        data-progress-track
        x="0"
        y={WAVE_VIEWBOX_HEIGHT / 2 - 1.5}
        width={WAVE_VIEWBOX_WIDTH}
        height="3"
        rx="1.5"
        fill="currentColor"
        opacity="0"
      />
      <rect
        data-progress-segment
        x="0"
        y={WAVE_VIEWBOX_HEIGHT / 2 - 1.5}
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
  os,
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
  const pill = useRef<HTMLDivElement>(null);
  const nativePointer = os === 'mac' && isTauri() && !preview;
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);

  const interactive = !preview && !leaving && !committing && (controls.cancel || controls.confirm);
  const expanded = capsuleExpanded(interactive, hovered, focused, preview);
  const armed = useRef(false);
  useEffect(() => {
    if (!expanded) armed.current = false;
  }, [expanded]);

  // WKWebView receives no mouseenter while the transparent NSPanel ignores clicks.
  // Sample the actual animated bounds, with at most one outstanding IPC request.
  useEffect(() => {
    if (!nativePointer || !interactive) return;
    let disposed = false;
    let frame = 0;
    const poll = async () => {
      const rect = pill.current?.getBoundingClientRect();
      if (!rect || disposed) return;
      const hit = await invoke<boolean>('capsule_pointer_hit', {
        width: rect.width,
        height: rect.height,
        bottom: window.innerHeight - rect.bottom,
      }).catch(() => false);
      if (disposed) return;
      setHovered(hit);
      frame = requestAnimationFrame(poll);
    };
    void poll();
    return () => {
      disposed = true;
      cancelAnimationFrame(frame);
    };
  }, [interactive, nativePointer]);

  const armControl = (event: React.PointerEvent<HTMLButtonElement>) => {
    armed.current = controlsReady(expanded, Number(getComputedStyle(event.currentTarget).opacity));
  };
  const acceptClick = (event: React.MouseEvent<HTMLButtonElement>) => {
    const accepted = event.detail === 0 || (expanded && armed.current);
    armed.current = false;
    return accepted;
  };

  useEffect(() => {
    if (state === 'recording') {
      setSubmitted(false);
      setCancelled(false);
    }
  }, [state]);

  useEffect(() => {
    if (!interactive) {
      setHovered(false);
      setFocused(false);
    }
  }, [interactive]);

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
  const cancelHidden = committing || state === 'done';
  const confirmHidden = processing || committing || submitted || state === 'done';

  return (
    <div
      ref={pill}
      className="sm-borderless-capsule"
      data-expanded={expanded}
      data-interactive={interactive}
      data-processing={processing || committing || state === 'done'}
      data-leaving={leaving}
      style={{
        opacity: leaving ? 0 : 1,
        width: expanded ? CAPSULE_EXPANDED_WIDTH : CAPSULE_COMPACT_WIDTH,
        height: CAPSULE_HEIGHT,
      }}
      onMouseEnter={() => {
        if (!nativePointer && interactive) setHovered(true);
      }}
      onMouseLeave={() => { if (!nativePointer) setHovered(false); }}
      onFocus={() => {
        if (interactive) setFocused(true);
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          setFocused(false);
        }
      }}
    >
      <button
        type="button"
        className="sm-recording-action sm-recording-action--cancel"
        aria-label="取消录音"
        aria-hidden={cancelHidden}
        data-hidden={cancelHidden}
        disabled={!controls.cancel || preview || cancelled}
        onPointerDown={armControl}
        onPointerCancel={() => { armed.current = false; }}
        onMouseDown={(e) => e.preventDefault()}
        onClick={(e) => {
          if (!acceptClick(e)) return;
          setCancelled(true);
          onCancel?.();
        }}
      >
        <span className="sm-recording-action-circle">
          <Icon name="close" size={14} strokeWidth={1.8} />
        </span>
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
        className="sm-recording-action sm-recording-action--confirm"
        aria-label="完成录音"
        aria-hidden={confirmHidden}
        data-hidden={confirmHidden}
        disabled={!controls.confirm || preview || submitted || cancelled}
        onPointerDown={armControl}
        onPointerCancel={() => { armed.current = false; }}
        onMouseDown={(e) => e.preventDefault()}
        onClick={(e) => {
          if (!acceptClick(e)) return;
          setSubmitted(true);
          onConfirm?.();
        }}
      >
        <span className="sm-recording-action-circle">
          <Icon name="check" size={16} strokeWidth={2.2} />
        </span>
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
