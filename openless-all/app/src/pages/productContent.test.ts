// @ts-nocheck — Node behavioral and source-contract tests.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const history = readFileSync(new URL('./History.tsx', import.meta.url), 'utf8');
const vocab = readFileSync(new URL('./Vocab.tsx', import.meta.url), 'utf8');
for (const forbidden of [
  'readAudioRecording',
  'LearnVocabulary',
  'selectedId',
  'setQuery',
  'Pill',
  'retranscribeRecording',
  'listStylePacks',
])
  assert.ok(!history.includes(forbidden), `history must omit ${forbidden}`);
for (const forbidden of ['VocabPreset', 'note:', 'setVocabEnabled', 'CorrectionRule'])
  assert.ok(!vocab.includes(forbidden), `vocabulary must omit ${forbidden}`);
assert.ok(history.includes('retryHistoryText'));
assert.ok(vocab.includes('previewVocabularyTxt'));
assert.ok(vocab.includes('importVocabularyTxt'));

assert.ok(history.includes('本次运行的结果'));
assert.ok(history.includes('dismissTemporaryResult'));

const sync = readFileSync(new URL('./product/GitHubSync.tsx', import.meta.url), 'utf8');
assert.ok(sync.includes('自动同步'));
assert.ok(sync.includes('conflict.local'));
assert.ok(sync.includes('conflict.cloud'));
console.log('product page surface contracts passed');
