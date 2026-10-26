import { productProviderDescriptors } from './productProfile';
import type { ProviderDescriptor } from './ipc/providers';
import descriptors from './ipc/mock-provider-descriptors.json';

function assert(condition: unknown): asserts condition {
  if (!condition) throw new Error('Product provider assertion failed');
}
function equal(actual: unknown, expected: unknown): void {
  if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    throw new Error(`Expected ${JSON.stringify(expected)}, received ${JSON.stringify(actual)}`);
  }
}

// Use the actual Core snapshot to avoid testing invented provider IDs or defaults.
const catalog = descriptors as ProviderDescriptor[];
const asr = catalog.filter((descriptor) => descriptor.kind === 'asr');
const llm = catalog.filter((descriptor) => descriptor.kind === 'llm');
const ids = (items: readonly ProviderDescriptor[]) => items.map((item) => item.providerType);
const expectedCloud = ['volcengine', 'bailian', 'tencent-cloud'];
equal(ids(productProviderDescriptors('asr', 'mac', asr)).sort(), expectedCloud.sort());
const compatible = productProviderDescriptors('llm', 'mac', llm);
equal(ids(compatible), ['custom']);
equal(compatible[0].defaultRequestFormat, 'chat_completions');

// Managed local channels are created only after the existing experimental download/runtime gates.
assert(!ids(productProviderDescriptors('asr', 'mac', asr)).includes('experimental-sensevoice'));
assert(
  ids(productProviderDescriptors('asr', 'mac', asr, 'experimental-sensevoice')).includes(
    'experimental-sensevoice',
  ),
);
for (const [kind, source, current] of [
  ['asr', asr, 'bailian-qwen3-realtime'],
  ['asr', asr, 'apple-speech'],
  ['llm', llm, 'codex_oauth'],
] as const) {
  assert(ids(productProviderDescriptors(kind, 'mac', source, current)).includes(current));
}
assert(
  !ids(productProviderDescriptors('llm', 'mac', llm, 'unknown-provider')).includes(
    'unknown-provider',
  ),
);
assert(!ids(productProviderDescriptors('asr', 'mac', asr, 'codex_oauth')).includes('codex_oauth'));
equal(productProviderDescriptors('asr', 'mac', [], 'volcengine'), []);

// Filtering does not change descriptors, protocol choices, caller ordering or the caller's array.
const before = JSON.stringify(catalog);
const frozen = Object.freeze([...llm]);
productProviderDescriptors('llm', 'mac', frozen, 'codex_oauth');
equal(JSON.stringify(catalog), before);
equal(
  compatible[0],
  llm.find((item) => item.providerType === 'custom'),
);
for (const os of ['win', 'android', 'harmony'] as const) {
  equal(productProviderDescriptors('llm', os, frozen), llm);
  equal(productProviderDescriptors('asr', os, asr), asr);
}
console.log('Product provider profile tests passed');
