// @ts-nocheck — Node behavioral tests use synthetic recovery metadata only.
import assert from 'node:assert/strict';
import { historyRecoveryAction, armHistoryRecovery, historyDisplayRows } from './productHistory';

const failed = {
  id: 'fixture-source',
  errorCode: 'transcribeFailed',
  insertStatus: 'failed',
  rawTranscript: '',
  finalText: '',
};
const recovery = {
  sourceId: failed.id,
  kind: 'transcription',
  expiresInSeconds: 60,
  requiresConfirmation: false,
};
assert.equal(historyRecoveryAction(failed, recovery, 1_000, 1_001)?.label, '重试识别');
assert.equal(historyRecoveryAction(failed, recovery, 1_000, 61_000), null);
assert.equal(historyRecoveryAction(failed, { ...recovery, expiresInSeconds: 0 }, 0, 0), null);
assert.equal(historyRecoveryAction(failed, { ...recovery, sourceId: 'other' }, 0, 0), null);
assert.equal(historyRecoveryAction({ ...failed, errorCode: 'cancelled' }, recovery, 0, 0), null);
assert.equal(historyRecoveryAction({ ...failed, insertStatus: 'inserted' }, recovery, 0, 0), null);
assert.equal(historyRecoveryAction(failed, undefined, 0, 0), null);

const insertion = { ...recovery, kind: 'insertion' };
const polishing = { ...recovery, kind: 'polishing' };
const polishFailed = { ...failed, errorCode: 'polishFailed', finalText: 'synthetic raw' };
assert.equal(historyRecoveryAction(polishFailed, polishing, 0, 0)?.label, '重试整理');
assert.equal(
  historyRecoveryAction({ ...polishFailed, finalText: '' }, polishing, 0, 0)?.label,
  '重试整理',
  'Core has retained the raw transcript even if the displayed final text is empty',
);
assert.match(
  historyRecoveryAction(polishFailed, { ...polishing, requiresConfirmation: true }, 0, 0)
    ?.confirmation ?? '',
  /确认/,
  'polishing followed by insertion must retain uncertain-delivery confirmation',
);
const insertFailed = { ...failed, errorCode: 'insertFailed', finalText: 'synthetic text' };
assert.equal(historyRecoveryAction(insertFailed, insertion, 0, 0)?.label, '重试回填');
assert.equal(historyRecoveryAction(insertFailed, insertion, 0, 0)?.confirmation, null);
assert.match(
  historyRecoveryAction(insertFailed, { ...insertion, requiresConfirmation: true }, 0, 0)
    ?.confirmation ?? '',
  /确认/,
  'Core may mark delivery uncertain even when the displayed history snapshot is stale',
);
assert.equal(historyRecoveryAction(failed, insertion, 0, 0), null);
const unknown = { ...insertFailed, errorCode: 'outcomeUnknown' };
assert.match(historyRecoveryAction(unknown, insertion, 0, 0)?.confirmation ?? '', /重复/);
const sent = { ...insertFailed, insertStatus: 'pasteSent', errorCode: null };
assert.match(historyRecoveryAction(sent, insertion, 0, 0)?.confirmation ?? '', /确认/);

let armed = 0;
let confirmed = 0;
const arm = async (sourceId: string) => {
  armed++;
  assert.equal(sourceId, failed.id);
  return { token: 'opaque-attempt', sourceId, kind: 'insertion', requiresConfirmation: true };
};
const action = historyRecoveryAction(unknown, insertion, 0, 0)!;
assert.equal(await armHistoryRecovery(unknown.id, action, arm, () => false), null);
assert.equal(armed, 0);
const ticket = await armHistoryRecovery(unknown.id, action, arm, (message) => {
  confirmed++;
  assert.match(message, /确认/);
  return true;
});
assert.equal(ticket?.token, 'opaque-attempt');
assert.equal(armed, 1);
assert.equal(confirmed, 1);
await armHistoryRecovery(
  insertFailed.id,
  historyRecoveryAction(insertFailed, insertion, 0, 0)!,
  arm,
  () => {
    throw Error('confirmed failure does not need an extra question');
  },
);
assert.equal(armed, 2);
await assert.rejects(
  () =>
    armHistoryRecovery(
      failed.id,
      action,
      async () => {
        throw Error('expired');
      },
      () => true,
    ),
  /expired/,
);
const savedFailed = {
  ...insertFailed,
  createdAt: '2026-01-01T00:00:00Z',
};
const temporaryInserted = { ...savedFailed, insertStatus: 'inserted', errorCode: null };
const unrelatedSaved = { ...savedFailed, id: 'unrelated-source' };
const display = historyDisplayRows([savedFailed, unrelatedSaved], [temporaryInserted]);
assert.deepEqual(
  display.saved.map((item) => item.id),
  ['unrelated-source'],
);
assert.deepEqual(display.temporary, [temporaryInserted]);
assert.equal(
  [...display.saved, ...display.temporary].filter((item) => item.id === failed.id).length,
  1,
);
assert.equal(
  historyRecoveryAction(display.temporary[0], insertion, 0, 0),
  null,
  'native-confirmed success must not show the stale persistent failure or offer retry',
);
assert.equal(
  savedFailed.insertStatus,
  'failed',
  'display reconciliation must not mutate stored records',
);
assert.deepEqual(historyDisplayRows([savedFailed], []).saved, [savedFailed]);
console.log('productRecovery.test.ts passed');
