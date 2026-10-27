import { useCallback, useEffect, useRef, useState } from 'react';
import { listHistory } from '../lib/ipc/history';
import { listTemporaryResults, dismissTemporaryResult } from '../lib/ipc/temporary-results';
import { repolish } from '../lib/ipc/style-packs';
import { copyTextToClipboard } from '../lib/ipc/vocab';
import { isTauriNow } from '../lib/ipc/shared';
import {
  copyTemporaryResult,
  historyFailure,
  historyRows,
  retryHistoryText,
} from '../lib/productHistory';
import type { DictationSession } from '../lib/types';
import { Btn, PageHeader } from './_atoms';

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
  const refresh = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [history, transient] = await Promise.all([listHistory(), listTemporaryResults()]);
      setItems(historyRows(history));
      setTemporary(historyRows(transient));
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
  const copy = async (text: string) => {
    setMessage('');
    try {
      if (isTauriNow()) await copyTextToClipboard(text);
      else await navigator.clipboard.writeText(text);
      setMessage('已复制');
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
      setMessage('整理失败，原文仍保留，可重试或复制原文。');
    } finally {
      inFlight.current.delete(item.id);
      setRetrying(new Set(inFlight.current));
    }
  };
  return (
    <section className="sm-content-page sm-history-page" style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      <PageHeader title="历史记录" desc="仅保存在本机。" />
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
                    {text}
                  </p>
                  {historyFailure(item) && (
                    <p style={{ fontSize: 12, color: 'var(--ol-ink-3)', margin: '6px 0 0' }}>
                      {historyFailure(item)!.reason}
                    </p>
                  )}
                </div>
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
        {items.map((item) => {
          const text =
            results[item.id] ?? (item.finalText.trim() ? item.finalText : item.rawTranscript);
          const failure = historyFailure(item);
          return (
            <article
              key={item.id}
              style={{
                display: 'grid',
                gridTemplateColumns: '120px minmax(0, 1fr) auto',
                gap: 18,
                padding: '24px 0',
                borderBottom: '1px solid var(--ol-line)',
                alignItems: 'start',
              }}
            >
              <time
                dateTime={item.createdAt}
                style={{ fontSize: 13, color: 'var(--ol-ink-3)', lineHeight: 1.8 }}
              >
                {new Date(item.createdAt).toLocaleString(undefined, {
                  year: 'numeric',
                  month: '2-digit',
                  day: '2-digit',
                  hour: '2-digit',
                  minute: '2-digit',
                })}
              </time>
              <div style={{ minWidth: 0 }}>
                <p
                  style={{
                    margin: 0,
                    whiteSpace: 'pre-wrap',
                    overflowWrap: 'anywhere',
                    lineHeight: 1.8,
                  }}
                >
                  {text || '没有识别到文字。'}
                </p>
                {results[item.id] && (
                  <p style={{ fontSize: 12, color: 'var(--ol-ink-3)', margin: '6px 0 0' }}>
                    重试整理结果，可复制；刷新后仍显示原记录。
                  </p>
                )}
                {failure && !results[item.id] && (
                  <div style={{ marginTop: 8, color: 'var(--ol-ink-3)', fontSize: 12 }}>
                    {failure.reason}
                    {item.rawTranscript.trim() && (
                      <span
                        style={{ display: 'inline-flex', flexWrap: 'wrap', gap: 8, marginLeft: 8 }}
                      >
                        {failure.canRetry && (
                          <Btn
                            size="sm"
                            variant="ghost"
                            disabled={retrying.has(item.id)}
                            onClick={() => void retry(item)}
                          >
                            {retrying.has(item.id) ? '正在整理…' : '重试整理'}
                          </Btn>
                        )}
                        <Btn
                          size="sm"
                          variant="ghost"
                          onClick={() => void copy(item.rawTranscript)}
                        >
                          复制原文
                        </Btn>
                      </span>
                    )}
                  </div>
                )}
              </div>
              <Btn
                icon="copy"
                size="sm"
                variant="ghost"
                disabled={!text.trim()}
                onClick={() => void copy(text)}
              >
                复制
              </Btn>
            </article>
          );
        })}
      </div>
    </section>
  );
}
