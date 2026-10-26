export const PRODUCT_NAME = 'Speak More';
/** Decorative animation never stands in for real microphone/processing state. */
export function brandAssetFor(active: boolean, reducedMotion: boolean): string {
  return active && !reducedMotion ? '/brand/mouth-animated.png' : '/brand/mouth.png';
}
