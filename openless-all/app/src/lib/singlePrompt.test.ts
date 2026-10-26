import type { StylePack } from './types';
import { persistSinglePrompt, type PromptStore } from './singlePrompt';
function equal(actual: unknown, expected: unknown) {
  if (JSON.stringify(actual) !== JSON.stringify(expected))
    throw Error(`Expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
}
async function rejects(promise: Promise<unknown>, pattern: RegExp) {
  try {
    await promise;
  } catch (error) {
    if (!pattern.test(String(error))) throw error;
    return;
  }
  throw Error('Expected rejection');
}
const original: StylePack = {
  id: 'existing',
  name: 'keep name',
  description: 'metadata',
  version: '1.0.0',
  kind: 'imported',
  baseMode: 'light',
  selectionPrompt: 'selection',
  voiceEditPrompt: 'voice',
  prompt: 'original',
  examples: [],
  tags: ['keep'],
  enabled: true,
  active: true,
  updatedAt: 'old',
};
let current = { ...original };
let writes = 0;
let args: unknown[] = [];
const store: PromptStore = {
  save: async (id, prompt, expectedPrompt, expectedUpdatedAt) => {
    args = [id, prompt, expectedPrompt, expectedUpdatedAt];
    if (expectedPrompt !== current.prompt || expectedUpdatedAt !== current.updatedAt)
      throw Error('conflict');
    writes++;
    current = { ...current, prompt, updatedAt: 'new' };
    return current;
  },
  list: async () => [{ ...current }],
};
const result = await persistSinglePrompt(original, '中文 {{HOTWORDS}}', store);
equal(result.pack.prompt, '中文 {{HOTWORDS}}');
equal(result.active, true);
equal(result.pack.description, 'metadata');
equal(args, ['existing', '中文 {{HOTWORDS}}', 'original', 'old']);
equal(original.prompt, 'original');
await rejects(persistSinglePrompt(original, ' ', store), /不能为空/);
await rejects(persistSinglePrompt(null, 'edit', store), /未找到/);
const beforeConflict = writes;
await rejects(persistSinglePrompt(original, 'stale', store), /conflict/);
equal(writes, beforeConflict);
// A different active pack is never overwritten or reactivated by saving this prompt.
const changedActive = await persistSinglePrompt(current, 'edit again', {
  ...store,
  list: async () => [
    { ...current, active: false },
    { ...original, id: 'external', active: true },
  ],
});
equal(changedActive.active, false);
equal(changedActive.pack.prompt, 'edit again');
// Persistence success must survive a status read failure; do not call save again automatically.
const savedWithUnknownStatus = await persistSinglePrompt(current, 'last', {
  ...store,
  list: async () => {
    throw Error('read failed');
  },
});
equal(savedWithUnknownStatus.active, null);
equal(savedWithUnknownStatus.pack.prompt, 'last');
console.log('single Prompt CAS boundary tests passed');

// Conflict recovery reads the same pack and saves only against the compared revision.
const recovery = await import('./singlePrompt');
current = { ...original, prompt: 'remote version', updatedAt: 'remote-1' };
const comparison = await recovery.compareCurrentPrompt(original, 'my draft', store);
equal(comparison.saved.prompt, 'remote version');
equal(comparison.draft, 'my draft');
equal(current.prompt, 'remote version');
current = { ...current, prompt: 'newer remote version', updatedAt: 'remote-2' };
const beforeSecondConflict = writes;
await rejects(recovery.persistComparedPrompt(comparison, store), /conflict/);
equal(writes, beforeSecondConflict);
equal(comparison.draft, 'my draft');
const freshComparison = await recovery.compareCurrentPrompt(original, comparison.draft, store);
const resolved = await recovery.persistComparedPrompt(freshComparison, store);
equal(resolved.pack.prompt, 'my draft');
equal(args, ['existing', 'my draft', 'newer remote version', 'remote-2']);
await rejects(
  recovery.compareCurrentPrompt(original, 'keep draft', {
    ...store,
    list: async () => [{ ...original, id: 'other' }],
  }),
  /不存在/,
);
equal(recovery.isVoicePromptConflict({ details: { reason: 'voice_prompt_conflict' } }), true);
equal(recovery.isVoicePromptConflict({ details: { reason: 'voice_prompt_validation' } }), false);
