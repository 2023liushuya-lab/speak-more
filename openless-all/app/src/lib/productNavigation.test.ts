function equal(actual: unknown, expected: unknown) {
  if (JSON.stringify(actual) !== JSON.stringify(expected))
    throw new Error(`Expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
}
import {
  normalizeProductTab,
  PRODUCT_NAV_HINTS,
  PRODUCT_NAV_ITEMS,
  PRODUCT_NAV_LABELS,
  PRODUCT_SETTINGS_HINT,
  PRODUCT_SETTINGS_LABEL,
} from './productNavigation';
equal(
  PRODUCT_NAV_ITEMS.map((item) => item.id),
  ['history', 'vocab', 'style'],
);
for (const item of PRODUCT_NAV_ITEMS) {
  if (!PRODUCT_NAV_LABELS[item.id]?.trim()) {
    throw new Error(`Missing Chinese label for ${item.id}`);
  }
  if (!PRODUCT_NAV_HINTS[item.id]?.trim()) {
    throw new Error(`Missing Chinese hint for ${item.id}`);
  }
}
equal(PRODUCT_SETTINGS_LABEL, '设置');
if (!PRODUCT_SETTINGS_HINT.trim()) {
  throw new Error('Missing Chinese hint for settings');
}
for (const tab of [
  'overview',
  'marketplace',
  'translation',
  'selectionAsk',
  'quickNote',
  'corrections',
  'localAsr',
] as const)
  equal(normalizeProductTab(tab), 'history');
for (const tab of ['history', 'vocab', 'style'] as const) equal(normalizeProductTab(tab), tab);
console.log('product navigation tests passed');
