import { useState } from 'react';
import { useReducedMotion } from 'framer-motion';
import { brandAssetFor, PRODUCT_NAME } from '../lib/brand';

/** Quiet original mouth + sound waves. Never an artificial microphone meter. */
export function MouthMark({ size = 32, pending = false }: { size?: number; pending?: boolean }) {
  const [hovered, setHovered] = useState(false);
  const reduceMotion = useReducedMotion() ?? true;
  return (
    <span
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      title={PRODUCT_NAME}
      aria-hidden="true"
      className="sm-speaking-mark"
      data-pending={pending && !reduceMotion}
      style={{ display: 'inline-flex', width: size, height: size, flexShrink: 0 }}
    >
      <picture style={{ display: 'contents' }}>
        <source media="(prefers-reduced-motion: reduce)" srcSet="/brand/speech-mark.svg" />
        <img
          src={brandAssetFor(pending || hovered, reduceMotion)}
          alt=""
          width={size}
          height={size}
          draggable={false}
          style={{ objectFit: 'contain', width: '100%', height: '100%' }}
        />
      </picture>
    </span>
  );
}
