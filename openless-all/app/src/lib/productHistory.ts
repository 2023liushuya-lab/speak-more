import type { PolishMode } from './types';
import type { RecoveryAvailability, RecoveryKind, RecoveryTicket } from './ipc/recovery';

export interface HistoryRecoveryAction {
  kind: RecoveryKind;
  label: string;
  reason: string;
  confirmation: string | null;
}

/** Eligibility comes from Core; stale UI metadata cannot reopen success/cancellation. */
export function historyRecoveryAction(
  item: {
    id: string;
    errorCode: string | null;
    insertStatus?: string;
    finalText: string;
  },
  recovery: RecoveryAvailability | undefined,
  receivedAt: number,
  now: number,
): HistoryRecoveryAction | null {
  if (
    !recovery ||
    recovery.sourceId !== item.id ||
    !Number.isFinite(recovery.expiresInSeconds) ||
    recovery.expiresInSeconds <= 0 ||
    now - receivedAt >= recovery.expiresInSeconds * 1000 ||
    item.errorCode === 'cancelled' ||
    item.insertStatus === 'inserted'
  )
    return null;
  if (recovery.kind === 'transcription')
    return {
      kind: recovery.kind,
      label: '重试识别',
      reason: '可用原录音重新识别，完成后回填到当前输入框。',
      confirmation: null,
    };
  const uncertain =
    recovery.requiresConfirmation ||
    item.insertStatus === 'pasteSent' ||
    item.errorCode === 'outcomeUnknown';
  const confirmation = uncertain
    ? '上次可能已填入文字。请先检查目标输入框，确认没有填入后再重试，以免重复。确认继续？'
    : null;
  if (recovery.kind === 'polishing')
    return {
      kind: recovery.kind,
      label: '重试整理',
      reason: '识别原文已保留，重新整理完成后回填到当前输入框。',
      confirmation,
    };
  if (!item.finalText.trim()) return null;
  return {
    kind: recovery.kind,
    label: '重试回填',
    reason: uncertain
      ? '尚未确认是否已填入。请先检查输入框，避免重复。'
      : '文字已保留，可重新填入当前输入框。',
    confirmation,
  };
}

export async function armHistoryRecovery(
  sourceId: string,
  action: HistoryRecoveryAction,
  arm: (sourceId: string) => Promise<RecoveryTicket>,
  confirm: (message: string) => boolean,
): Promise<RecoveryTicket | null> {
  if (action.confirmation && !confirm(action.confirmation)) return null;
  return arm(sourceId);
}

export function historyRows<T extends { createdAt: string }>(rows: T[]): T[] {
  return [...rows].sort((a, b) => (Date.parse(b.createdAt) || 0) - (Date.parse(a.createdAt) || 0));
}
/** A live result can be newer than its saved row when a disk update failed. */
export function historyDisplayRows<T extends { id: string; createdAt: string }>(
  saved: T[],
  temporary: T[],
): { saved: T[]; temporary: T[] } {
  const liveIds = new Set(temporary.map((item) => item.id));
  return {
    saved: historyRows(saved.filter((item) => !liveIds.has(item.id))),
    temporary: historyRows(temporary),
  };
}
export async function retryHistoryText(
  raw: string,
  polish: (text: string, mode: PolishMode) => Promise<string>,
): Promise<string> {
  if (!raw.trim()) throw Error('没有可整理的识别原文');
  const text = await polish(raw, 'structured');
  if (!text.trim()) throw Error('整理未返回文字，原文已保留');
  return text;
}
export function historyEmptyText(errorCode: string | null): string {
  return errorCode === 'transcribeFailed' ? '语音识别未完成。' : '没有识别到文字。';
}
export function historyFailure(item: {
  errorCode: string | null;
  finalText: string;
  rawTranscript: string;
  insertStatus?: string;
}): { reason: string; canRetry: boolean } | null {
  if (item.insertStatus === 'pasteSent')
    return { reason: '已尝试插入，尚未确认文字是否已填入；可手动复制。', canRetry: false };
  if (!item.errorCode && item.finalText.trim()) return null;
  if (item.errorCode === 'insertFailed' || item.errorCode === 'outcomeUnknown')
    return { reason: '文字未能自动填入，可复制后粘贴。', canRetry: false };
  if (item.errorCode === 'transcribeFailed' && !item.rawTranscript.trim())
    return { reason: '识别过程失败，本次未生成文字；这不代表没有录到声音。', canRetry: false };
  if (!item.rawTranscript.trim())
    return { reason: '本次未取得识别文字，请重新录音。', canRetry: false };
  if (item.errorCode === 'cancelled')
    return { reason: '本次输入已取消，识别原文已保留。', canRetry: false };
  return { reason: '整理未完成，识别原文已保留。', canRetry: true };
}
export async function copyTemporaryResult(
  item: {
    id: string;
    rawTranscript: string;
    finalText: string;
    insertStatus: string;
    errorCode: string | null;
  },
  copy: (text: string) => Promise<boolean>,
  dismiss: (id: string) => Promise<void>,
): Promise<{ copied: boolean; removed: boolean }> {
  const text = item.finalText.trim() ? item.finalText : item.rawTranscript;
  let copied = false;
  try {
    copied = !!text.trim() && (await copy(text));
  } catch {
    copied = false;
  }
  if (!copied) return { copied: false, removed: false };
  if (item.insertStatus === 'inserted' && !item.errorCode) return { copied: true, removed: false };
  try {
    await dismiss(item.id);
    return { copied: true, removed: true };
  } catch {
    return { copied: true, removed: false };
  }
}
