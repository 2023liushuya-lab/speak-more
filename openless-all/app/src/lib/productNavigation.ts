import type { AppTab } from '../state/useAppState';
export const PRODUCT_NAV_ITEMS = [
  { kind: 'item', id: 'history', icon: 'history' },
  { kind: 'item', id: 'vocab', icon: 'vocab' },
  { kind: 'item', id: 'style', icon: 'style' },
] as const;
export type ProductNavId = (typeof PRODUCT_NAV_ITEMS)[number]['id'];
export const PRODUCT_NAV_LABELS: Record<ProductNavId, string> = {
  history: '历史',
  vocab: '词典',
  style: '整理 Prompt',
};
export const PRODUCT_NAV_HINTS: Record<ProductNavId, string> = {
  history: '历史记录：查看、复制与重试过往听写',
  vocab: '个人词典：维护常用术语并导入导出',
  style: '整理 Prompt：编辑口述文字整理规则',
};
export const PRODUCT_SETTINGS_LABEL = '设置';
export const PRODUCT_SETTINGS_HINT = '设置：配置语音识别、文字整理、快捷键与同步';
export function normalizeProductTab(tab: AppTab): 'history' | 'vocab' | 'style' {
  return tab === 'vocab' || tab === 'style' ? tab : 'history';
}
