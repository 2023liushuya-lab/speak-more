// @ts-nocheck — Node behavior test.
import assert from 'node:assert/strict';
import { historyEmptyText, historyFailure } from './productHistory';
assert.equal(historyEmptyText('transcribeFailed'), '语音识别未完成。');
assert.equal(historyEmptyText('emptyTranscript'), '没有识别到文字。');
assert.equal(historyFailure({ errorCode: 'transcribeFailed', rawTranscript: '', finalText: '' })?.reason,
  '识别过程失败，本次未生成文字；这不代表没有录到声音。');
assert.equal(historyFailure({errorCode:'transcribeFailed', rawTranscript:'partial fixture', finalText:''})?.canRetry,true);
