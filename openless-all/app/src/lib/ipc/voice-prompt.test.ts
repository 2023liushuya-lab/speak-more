import * as stylePacks from './style-packs';
import { cloneMockStylePacks, mockSaveStylePack, mockSetActiveStylePack } from './mock-data';
import type { StylePack } from '../types';
function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}
assert(
  typeof stylePacks.saveVoicePrompt === 'function',
  'Prompt saving must use its own atomic IPC',
);
const baseline = cloneMockStylePacks().find((pack) => pack.active)!;
assert(baseline, 'mock must start with an active pack');
const raw = '  User Prompt\n\n Keep spacing.  ';
const saved = await stylePacks.saveVoicePrompt(
  baseline.id,
  raw,
  baseline.prompt,
  baseline.updatedAt ?? null,
);
assert(saved.prompt === raw, 'saving must preserve raw text');
assert(typeof saved.updatedAt === 'string', 'saving must return a revision timestamp');
const { prompt: _beforePrompt, updatedAt: _beforeAt, ...beforeMetadata } = baseline;
const { prompt: _afterPrompt, updatedAt: _afterAt, ...afterMetadata } = saved;
assert(
  JSON.stringify(beforeMetadata) === JSON.stringify(afterMetadata),
  'all other fields must remain untouched',
);
async function rejects(operation: () => Promise<StylePack>, reason: string) {
  const before = JSON.stringify(cloneMockStylePacks());
  try {
    await operation();
  } catch (error) {
    assert(
      (error as { details?: { reason?: string } }).details?.reason === reason,
      'structured error reason must agree with Core',
    );
    assert(JSON.stringify(cloneMockStylePacks()) === before, 'rejection must not mutate any pack');
    return;
  }
  throw new Error('expected save rejection');
}
await rejects(
  () => stylePacks.saveVoicePrompt(saved.id, 'stale', baseline.prompt, baseline.updatedAt ?? null),
  'voice_prompt_conflict',
);
await rejects(
  () => stylePacks.saveVoicePrompt(saved.id, ' \n ', saved.prompt, saved.updatedAt ?? null),
  'voice_prompt_validation',
);
await rejects(
  () => stylePacks.saveVoicePrompt('missing-pack', raw, '', null),
  'voice_prompt_conflict',
);
// The timestamp guard also catches a metadata-only writer, even when prompt is unchanged.
mockSaveStylePack({
  ...saved,
  description: 'concurrent edit',
  updatedAt: 'revision-from-another-writer',
});
await rejects(
  () => stylePacks.saveVoicePrompt(saved.id, 'new', saved.prompt, saved.updatedAt ?? null),
  'voice_prompt_conflict',
);
const external = cloneMockStylePacks().find((pack) => pack.id !== saved.id)!;
mockSetActiveStylePack(external.id);
const current = cloneMockStylePacks().find((pack) => pack.id === saved.id)!;
await stylePacks.saveVoicePrompt(
  current.id,
  'stored without activation',
  current.prompt,
  current.updatedAt ?? null,
);
assert(
  cloneMockStylePacks().find((pack) => pack.active)?.id === external.id,
  'saving must never reactivate its target',
);
console.log('Voice prompt mock CAS behavior tests passed');
