import type { PolishMode } from './types';
export function historyRows<T extends { createdAt: string }>(rows: T[]): T[] {
  return [...rows].sort((a, b) => (Date.parse(b.createdAt) || 0) - (Date.parse(a.createdAt) || 0));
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
