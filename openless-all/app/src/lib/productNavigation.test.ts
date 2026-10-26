function equal(actual: unknown, expected: unknown) {
  if (JSON.stringify(actual) !== JSON.stringify(expected))
    throw new Error(`Expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
}
import { normalizeProductTab, PRODUCT_NAV_ITEMS } from './productNavigation';
equal(
  PRODUCT_NAV_ITEMS.map((item) => item.id),
  ['history', 'vocab', 'style'],
);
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
