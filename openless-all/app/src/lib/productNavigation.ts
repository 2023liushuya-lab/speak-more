import type { AppTab } from '../state/useAppState';
export const PRODUCT_NAV_ITEMS = [
  { kind: 'item', id: 'history', icon: 'history' },
  { kind: 'item', id: 'vocab', icon: 'vocab' },
  { kind: 'item', id: 'style', icon: 'style' },
] as const;
export function normalizeProductTab(tab: AppTab): 'history' | 'vocab' | 'style' {
  return tab === 'vocab' || tab === 'style' ? tab : 'history';
}
