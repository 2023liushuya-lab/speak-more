// @ts-nocheck — Node behavioral and source-contract tests.
import assert from 'node:assert/strict';
import {
  previewVocabularyTxt,
  decodeVocabularyTxt,
  normalizeVocabularyPhrase,
  vocabularyTxt,
} from './vocabularyTxt';
import { historyRows, retryHistoryText } from './productHistory';
assert.equal(normalizeVocabularyPhrase('  e\u0301  '), 'é');
assert.equal(normalizeVocabularyPhrase('  Open AI  '), 'Open AI');
assert.throws(() => normalizeVocabularyPhrase('a'.repeat(101)));
assert.equal(normalizeVocabularyPhrase('😀'.repeat(100)).length, 200);
const preview = previewVocabularyTxt(' Codex\r\ncodex\né\ne\u0301\n\nOpen AI\n', ['Codex']);
assert.deepEqual(preview, {
  phrases: ['codex', 'é', 'Open AI'],
  added: 3,
  duplicate: 2,
  invalid: 0,
});
assert.equal(previewVocabularyTxt('x\n' + 'a'.repeat(101), []).invalid, 1);
assert.throws(() =>
  previewVocabularyTxt(
    'x',
    Array.from({ length: 10000 }, (_, i) => String(i)),
  ),
);
assert.throws(() => decodeVocabularyTxt(new Uint8Array([0xff])));
assert.throws(() => decodeVocabularyTxt(new Uint8Array(2 * 1024 * 1024 + 1)));
assert.equal(decodeVocabularyTxt(new TextEncoder().encode('\ufeff词条')), '词条');
assert.equal(vocabularyTxt(['  e\u0301 ', 'é', 'Codex', 'codex']), 'é\nCodex\ncodex\n');
assert.equal(vocabularyTxt([]), '');
const rows = [
  { id: 'old', createdAt: '2026-10-20T12:00:00Z' },
  { id: 'new', createdAt: '2026-10-25T12:00:00Z' },
];
assert.deepEqual(
  historyRows(rows).map((row) => row.id),
  ['new', 'old'],
);
assert.equal(rows[0].id, 'old');
let calls = 0;
assert.equal(
  await retryHistoryText('raw', async (text, mode) => {
    calls++;
    assert.equal(text, 'raw');
    assert.equal(mode, 'structured');
    return 'final';
  }),
  'final',
);
assert.equal(calls, 1);
await assert.rejects(() =>
  retryHistoryText(' ', async () => {
    calls++;
    return '';
  }),
);
assert.equal(calls, 1);
await assert.rejects(() => retryHistoryText('raw', async () => '  '));
const { historyFailure } = await import('./productHistory');
assert.deepEqual(
  historyFailure({ errorCode: 'insertFailed', finalText: 'ready', rawTranscript: 'raw' }),
  { reason: '文字未能自动填入，可复制后粘贴。', canRetry: false },
);
assert.equal(
  historyFailure({ errorCode: 'polishFailed', finalText: 'raw', rawTranscript: 'raw' })?.canRetry,
  true,
);
assert.equal(historyFailure({ errorCode: null, finalText: 'done', rawTranscript: 'raw' }), null);
assert.deepEqual(
  historyRows([
    { id: 'offset', createdAt: '2026-10-26T10:00:00+08:00' },
    { id: 'utc', createdAt: '2026-10-26T03:00:00Z' },
  ]).map((row) => row.id),
  ['utc', 'offset'],
);
assert.equal(
  historyFailure({
    errorCode: null,
    finalText: 'uncertain',
    rawTranscript: 'raw',
    insertStatus: 'pasteSent',
  })?.reason,
  '已尝试插入，尚未确认文字是否已填入；可手动复制。',
);
const { copyTemporaryResult } = await import('./productHistory');
let cleared = 0;
const pendingResult = {
  id: 'pending',
  rawTranscript: 'raw',
  finalText: 'final',
  insertStatus: 'pasteSent',
  errorCode: null,
};
assert.deepEqual(
  await copyTemporaryResult(
    pendingResult,
    async () => false,
    async () => {
      cleared++;
    },
  ),
  { copied: false, removed: false },
);
assert.equal(cleared, 0);
assert.deepEqual(
  await copyTemporaryResult(
    pendingResult,
    async (text) => {
      assert.equal(text, 'final');
      return true;
    },
    async (id) => {
      assert.equal(id, 'pending');
      cleared++;
    },
  ),
  { copied: true, removed: true },
);
assert.equal(cleared, 1);
assert.deepEqual(
  await copyTemporaryResult(
    { ...pendingResult, insertStatus: 'inserted' },
    async () => true,
    async () => {
      cleared++;
    },
  ),
  { copied: true, removed: false },
);
assert.equal(cleared, 1);
assert.deepEqual(
  await copyTemporaryResult(
    pendingResult,
    async () => true,
    async () => {
      throw Error('clear failed');
    },
  ),
  { copied: true, removed: false },
);
console.log('product content behavior tests passed');
