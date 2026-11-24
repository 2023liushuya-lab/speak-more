import { historyEmptyText } from '../lib/productHistory';
import { useCallback, useEffect, useRef, useState } from 'react';
import { listHistory } from '../lib/ipc/history';
import { listTemporaryResults, dismissTemporaryResult } from '../lib/ipc/temporary-results';
import { repolish } from '../lib/ipc/style-packs';
import { copyTextToClipboard } from '../lib/ipc/vocab';
import { armRecovery, listRecoveries, type RecoveryAvailability } from '../lib/ipc/recovery';
import { isTauriNow } from '../lib/ipc/shared';
import {
  copyTemporaryResult,
  historyFailure,
  historyDisplayRows,
  retryHistoryText,
  historyRecoveryAction,
  armHistoryRecovery,
} from '../lib/productHistory';
import type { DictationSession } from '../lib/types';
import { Icon } from '../components/Icon';
import { Btn, PageHeader } from './_atoms';

function dayKey(date: Date): string {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
}

function formatDayLabel(iso: string, now = new Date()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return '更早';
  const key = dayKey(date);
  if (key === dayKey(now)) return '今天';
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (key === dayKey(yesterday)) return '昨天';
  if (date.getFullYear() === now.getFullYear())
    return `${date.getMonth() + 1}月${date.getDate()}日`;
  return `${date.getFullYear()}年${date.getMonth() + 1}月${date.getDate()}日`;
}

function groupHistoryByDay(items: DictationSession[]) {
  const groups: { key: string; label: string; entries: DictationSession[] }[] = [];
  const now = new Date();
  for (const item of items) {
    const date = new Date(item.createdAt);
    const key = Number.isNaN(date.getTime()) ? 'other' : dayKey(date);
    const last = groups[groups.length - 1];
    if (last && last.key === key) last.entries.push(item);
    else groups.push({ key, label: formatDayLabel(item.createdAt, now), entries: [item] });
  }
  return groups;
}

export function History(_props: { quickNotesOnly?: boolean } = {}) {
  const [items, setItems] = useState<DictationSession[]>([]);
  const [temporary, setTemporary] = useState<DictationSession[]>([]);
  const [dismissing, setDismissing] = useState<Set<string>>(new Set());
  const dismissInFlight = useRef(new Set<string>());
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [message, setMessage] = useState('');
  const [retrying, setRetrying] = useState<Set<string>>(new Set());
  const inFlight = useRef(new Set<string>());
  const [results, setResults] = useState<Record<string, string>>({});
  const [recoveries, setRecoveries] = useState<RecoveryAvailability[]>([]);
  const recoveryReceivedAt = useRef(0);
  const [recoveryLoaded, setRecoveryLoaded] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const copyTimer = useRef<number>();
  useEffect(() => () => window.clearTimeout(copyTimer.current), []);
  const refresh = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [history, transient, recovery] = await Promise.all([
        listHistory(),
        listTemporaryResults(),
        // Older hosts or a transient recovery error must not hide saved results.
        listRecoveries().catch(() => null),
      ]);
      const display = historyDisplayRows(history, transient);
      setItems(display.saved);
      setTemporary(display.temporary);
      recoveryReceivedAt.current = performance.now();
      setRecoveries(recovery ?? []);
      setRecoveryLoaded(recovery !== null);
      setResults({});
    } catch {
      setError('历史记录加载失败，请重试。');
    } finally {
      setLoading(false);
    }
  }, []);
  useEffect(() => {
    void refresh();
  }, [refresh]);
  useEffect(() => {
    if (!recoveries.length) return;
    const elapsed = performance.now() - recoveryReceivedAt.current;
    const nextExpiry = Math.min(...recoveries.map((item) => item.expiresInSeconds * 1000));
    const timer = window.setTimeout(
      () => {
        const age = performance.now() - recoveryReceivedAt.current;
        setRecoveries((previous) => previous.filter((item) => item.expiresInSeconds * 1000 > age));
      },
      Math.max(0, nextExpiry - elapsed) + 10,
    );
    return () => window.clearTimeout(timer);
  }, [recoveries]);
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const update = () => {
      void refresh();
    };
    window.addEventListener('focus', update);
    if (isTauriNow())
      void import('@tauri-apps/api/event')
        .then(async ({ listen }) => {
          const stop = await listen<{ kind: { type: string } }>('backend:event', ({ payload }) => {
            if (payload.kind.type === 'history_changed') update();
          });
          if (disposed) stop();
          else unlisten = stop;
        })
        .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener('focus', update);
    };
  }, [refresh]);
  const copy = async (text: string, id?: string) => {
    setMessage('');
    try {
      if (isTauriNow()) await copyTextToClipboard(text);
      else await navigator.clipboard.writeText(text);
      if (id) {
        setCopiedId(id);
        window.clearTimeout(copyTimer.current);
        copyTimer.current = window.setTimeout(() => setCopiedId(null), 1600);
      } else {
        setMessage('已复制');
      }
      return true;
    } catch {
      setMessage('复制失败，请重试。');
      return false;
    }
  };
  const copyTemporary = async (item: DictationSession) => {
    if (dismissInFlight.current.has(item.id)) return;
    dismissInFlight.current.add(item.id);
    setDismissing(new Set(dismissInFlight.current));
    try {
      const result = await copyTemporaryResult(item, copy, dismissTemporaryResult);
      if (result.removed) {
        setTemporary((previous) => previous.filter((row) => row.id !== item.id));
        setMessage('已复制并清除待处理结果');
      } else if (result.copied && !(item.insertStatus === 'inserted' && !item.errorCode))
        setMessage('已复制，但暂未清除；文字仍在，可点放弃清除。');
    } finally {
      dismissInFlight.current.delete(item.id);
      setDismissing(new Set(dismissInFlight.current));
    }
  };
  const discardTemporary = async (id: string) => {
    if (dismissInFlight.current.has(id)) return;
    dismissInFlight.current.add(id);
    setDismissing(new Set(dismissInFlight.current));
    try {
      await dismissTemporaryResult(id);
      setTemporary((previous) => previous.filter((item) => item.id !== id));
      setMessage('已放弃此结果');
    } catch {
      setMessage('未能放弃结果，文字仍保留，请重试。');
    } finally {
      dismissInFlight.current.delete(id);
      setDismissing(new Set(dismissInFlight.current));
    }
  };
  const retry = async (item: DictationSession) => {
    if (inFlight.current.has(item.id)) return;
    inFlight.current.add(item.id);
    setRetrying(new Set(inFlight.current));
    setMessage('');
    try {
      const text = await retryHistoryText(item.rawTranscript, repolish);
      setResults((previous) => ({ ...previous, [item.id]: text }));
      setMessage('整理完成，可复制；不会自动填入其他应用。');
    } catch {
      setMessage('整理失败，原文仍保留，可重试或使用右侧复制。');
    } finally {
      inFlight.current.delete(item.id);
      setRetrying(new Set(inFlight.current));
    }
  };
  const recoveryFor = (item: DictationSession) =>
    historyRecoveryAction(
      item,
      recoveries.find((recovery) => recovery.sourceId === item.id),
      recoveryReceivedAt.current,
      performance.now(),
    );
  const recover = async (item: DictationSession) => {
    if (inFlight.current.has(item.id)) return;
    const action = recoveryFor(item);
    if (!action) {
      setMessage('这次重试已过期，请重新录音；已有文字仍可复制。');
      return;
    }
    inFlight.current.add(item.id);
    setRetrying(new Set(inFlight.current));
    setMessage('');
    try {
      const ticket = await armHistoryRecovery(item.id, action, armRecovery, (text) =>
        window.confirm(text),
      );
      if (ticket) setMessage('已准备好。回到要输入的位置，点击浮条上的“重试”。');
    } catch {
      setMessage('暂时无法重试。请结束当前录音后再试；已有结果仍保留。');
      void refresh();
    } finally {
      inFlight.current.delete(item.id);
      setRetrying(new Set(inFlight.current));
    }
  };
  const failureReason = (item: DictationSession) => {
    const recovery = recoveryFor(item);
    if (recovery) return recovery.reason;
    if (
      recoveryLoaded &&
      !item.rawTranscript.trim() &&
      !item.finalText.trim() &&
      (item.errorCode === 'transcribeFailed' || item.errorCode === 'emptyTranscript')
    ) {
      return '当前没有可重试的原录音，请重新录音。';
    }
    return historyFailure(item)?.reason;
  };
  return (
    <section
      className="sm-content-page sm-history-page"
      style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}
    >
      <PageHeader title="历史记录" />
      <div
        role="status"
        aria-live="polite"
        style={{ minHeight: message ? 28 : 0, color: 'var(--ol-ink-3)', fontSize: 13 }}
      >
        {message}
      </div>
      {error && (
        <div role="alert">
          {error}{' '}
          <Btn size="sm" onClick={() => void refresh()}>
            重新加载
          </Btn>
        </div>
      )}
      {loading && <p role="status">正在加载…</p>}
      {!loading && !error && items.length === 0 && temporary.length === 0 && (
        <p style={{ color: 'var(--ol-ink-3)' }}>还没有历史记录。完成一次语音输入后会显示在这里。</p>
      )}
      {temporary.length > 0 && (
        <section
          aria-label="本次运行的结果"
          style={{
            border: '1px solid var(--ol-line)',
            borderRadius: 10,
            padding: '16px 20px',
            marginBottom: 16,
            maxHeight: '40%',
            overflow: 'auto',
          }}
        >
          <h2 style={{ margin: '0 0 6px', fontSize: 16 }}>本次运行的结果</h2>
          <p style={{ margin: '0 0 10px', color: 'var(--ol-ink-3)', fontSize: 12 }}>
            仅保存在内存，退出后丢失。待处理结果复制成功后会清除；上次成功结果仍保留。也可直接放弃此结果。
          </p>
          {temporary.map((item) => {
            const text = item.finalText.trim() ? item.finalText : item.rawTranscript;
            const recovery = recoveryFor(item);
            return (
              <article
                key={item.id}
                style={{
                  borderTop: '1px solid var(--ol-line)',
                  padding: '12px 0',
                  display: 'flex',
                  gap: 12,
                  alignItems: 'start',
                }}
              >
                <div style={{ flex: 1, minWidth: 0 }}>
                  <time
                    dateTime={item.createdAt}
                    style={{ fontSize: 12, color: 'var(--ol-ink-3)' }}
                  >
                    {new Date(item.createdAt).toLocaleTimeString()}
                  </time>
                  <p
                    style={{
                      margin: '6px 0 0',
                      whiteSpace: 'pre-wrap',
                      overflowWrap: 'anywhere',
                      lineHeight: 1.6,
                    }}
                  >
                    {text || historyEmptyText(item.errorCode)}
                  </p>
                  {failureReason(item) && (
                    <p style={{ fontSize: 12, color: 'var(--ol-ink-3)', margin: '6px 0 0' }}>
                      {failureReason(item)}
                    </p>
                  )}
                </div>
                {recovery && (
                  <Btn
                    size="sm"
                    disabled={retrying.has(item.id) || dismissing.has(item.id)}
                    onClick={() => void recover(item)}
                  >
                    {retrying.has(item.id) ? '准备中…' : recovery.label}
                  </Btn>
                )}
                <Btn
                  size="sm"
                  icon="copy"
                  disabled={!text.trim() || dismissing.has(item.id)}
                  onClick={() => void copyTemporary(item)}
                >
                  {item.insertStatus === 'inserted' && !item.errorCode ? '复制' : '复制并清除'}
                </Btn>
                <Btn
                  size="sm"
                  variant="ghost"
                  disabled={dismissing.has(item.id)}
                  onClick={() => void discardTemporary(item.id)}
                >
                  放弃
                </Btn>
              </article>
            );
          })}
        </section>
      )}
      <div className="ol-thinscroll" style={{ overflow: 'auto', flex: 1, minHeight: 0 }}>
        <div className="sm-history-groups">
          {groupHistoryByDay(items).map((group) => (
            <section key={group.key} aria-label={group.label}>
              <h2 className="sm-history-day">{group.label}</h2>
              <div className="sm-history-group-card">
                {group.entries.map((item) => {
                  const text =
                    results[item.id] ??
                    (item.finalText.trim() ? item.finalText : item.rawTranscript);
                  const failure = historyFailure(item);
                  const recovery = recoveryFor(item);
                  const copied = copiedId === item.id;
                  return (
                    <article
                      key={item.id}
                      className="sm-history-entry"
                      data-copied={copied ? 'true' : undefined}
                    >
                      <time dateTime={item.createdAt}>
                        {new Date(item.createdAt).toLocaleTimeString([], {
                          hour: '2-digit',
                          minute: '2-digit',
                          hour12: false,
                        })}
                      </time>
                      <div className="sm-history-body">
                        <p>{text || historyEmptyText(item.errorCode)}</p>
                        {results[item.id] && (
                          <p className="sm-history-meta">
                            重试整理结果，可复制；刷新后仍显示原记录。
                          </p>
                        )}
                        {(failure || recovery) && !results[item.id] && (
                          <div className="sm-history-meta">
                            <span>{failureReason(item)}</span>
                            {recovery && (
                              <Btn
                                size="sm"
                                variant="ghost"
                                disabled={retrying.has(item.id)}
                                onClick={() => void recover(item)}
                              >
                                {retrying.has(item.id) ? '准备中…' : recovery.label}
                              </Btn>
                            )}
                            {failure?.canRetry && (
                              <Btn
                                size="sm"
                                variant="ghost"
                                disabled={retrying.has(item.id)}
                                onClick={() => void retry(item)}
                              >
                                {retrying.has(item.id) ? '正在整理…' : '重试整理'}
                              </Btn>
                            )}
                          </div>
                        )}
                      </div>
                      <div className="sm-history-actions">
                        <button
                          type="button"
                          className="sm-history-copy-btn"
                          data-copied={copied ? 'true' : undefined}
                          disabled={!text.trim()}
                          onClick={() => void copy(text, item.id)}
                          style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                        >
                          <Icon name={copied ? 'check' : 'copy'} size={13} />
                          {copied ? '已复制' : '复制'}
                        </button>
                      </div>
                    </article>
                  );
                })}
              </div>
            </section>
          ))}
        </div>
      </div>
    </section>
  );
}
