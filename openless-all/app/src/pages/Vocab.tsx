import { useCallback, useEffect, useRef, useState } from 'react';
import { addVocab, listVocab, removeVocab, updateVocab } from '../lib/ipc/vocab';
import {
  chooseVocabularyTxt,
  exportVocabularyTxt,
  exportVocabularyTemplate,
  importVocabularyTxt,
} from '../lib/ipc/vocab-txt';
import { isTauriNow } from '../lib/ipc/shared';
import {
  decodeVocabularyTxt,
  normalizeVocabularyPhrase,
  previewVocabularyTxt,
  vocabularyTxt,
  VOCAB_MAX_BYTES,
  VOCAB_MAX_ENTRIES,
  type VocabularyPreview,
} from '../lib/vocabularyTxt';
import type { DictionaryEntry } from '../lib/types';
import { Btn, PageHeader } from './_atoms';

const fieldStyle = {
  width: '100%',
  boxSizing: 'border-box',
  flex: '1 1 0',
  minWidth: 0,
  padding: '12px 14px',
  border: '1px solid var(--ol-line)',
  borderRadius: 8,
  background: 'var(--ol-surface)',
  color: 'var(--ol-ink)',
  font: 'inherit',
} as const;
export function Vocab() {
  const [items, setItems] = useState<DictionaryEntry[]>([]);
  const [draft, setDraft] = useState('');
  const [editing, setEditing] = useState<string | null>(null);
  const [editDraft, setEditDraft] = useState('');
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState(false);
  const [busy, setBusy] = useState(false);
  const mutation = useRef(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const [message, setMessage] = useState('');
  const [pending, setPending] = useState<{ text: string; preview: VocabularyPreview } | null>(null);
  const refresh = useCallback(async () => {
    setLoading(true);
    setLoadError(false);
    try {
      setItems(await listVocab());
    } catch {
      setLoadError(true);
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
            if (payload.kind.type === 'vocabulary_changed') update();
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
  const run = async (action: () => Promise<void>) => {
    if (mutation.current) return;
    mutation.current = true;
    setBusy(true);
    setMessage('');
    try {
      await action();
    } catch (error) {
      setMessage(error instanceof Error ? error.message : '操作失败，请重试。');
    } finally {
      mutation.current = false;
      setBusy(false);
    }
  };
  const validate = (value: string, id?: string) => {
    const phrase = normalizeVocabularyPhrase(value);
    if (items.some((item) => item.id !== id && item.phrase.trim().normalize('NFC') === phrase))
      throw Error('词条已存在');
    if (!id && items.length >= VOCAB_MAX_ENTRIES) throw Error('词典已达 10,000 条');
    return phrase;
  };
  const add = () =>
    run(async () => {
      await addVocab(validate(draft));
      setDraft('');
      await refresh();
      setMessage('已添加');
    });
  const save = () =>
    run(async () => {
      if (!editing) return;
      await updateVocab(editing, validate(editDraft, editing));
      setEditing(null);
      await refresh();
      setMessage('已保存');
    });
  const preview = async (text: string) => {
    // Refresh before preview; Core merges against current data again on confirmation.
    const current = await listVocab();
    setItems(current);
    setPending({
      text,
      preview: previewVocabularyTxt(
        text,
        current.map((item) => item.phrase),
      ),
    });
  };
  const choose = () => {
    if (!isTauriNow()) {
      fileInput.current?.click();
      return;
    }
    void run(async () => {
      const text = await chooseVocabularyTxt();
      if (text !== null) await preview(text);
    });
  };
  const readFile = async (file: File | undefined) => {
    if (!file) return;
    await run(async () => {
      if (!file.name.toLowerCase().endsWith('.txt')) throw Error('请选择 UTF-8 TXT 文件');
      if (file.size > VOCAB_MAX_BYTES) throw Error('文件超过 2 MB，未导入');
      await preview(decodeVocabularyTxt(new Uint8Array(await file.arrayBuffer())));
    });
  };
  const download = () =>
    run(async () => {
      if (isTauriNow()) {
        if (await exportVocabularyTxt())
          setMessage(items.length ? '词典已下载' : '词典为空，已下载空 TXT 文件');
        return;
      }
      const current = await listVocab();
      const url = URL.createObjectURL(
        new Blob([vocabularyTxt(current.map((item) => item.phrase))], {
          type: 'text/plain;charset=utf-8',
        }),
      );
      const link = document.createElement('a');
      link.href = url;
      link.download = 'Speak-More-词典.txt';
      document.body.appendChild(link);
      link.click();
      link.remove();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
      setMessage(current.length ? '词典已下载' : '词典为空，已下载空 TXT 文件');
    });
  const downloadTemplate = () =>
    run(async () => {
      if (isTauriNow()) {
        if (await exportVocabularyTemplate()) setMessage('模板已下载');
        return;
      }
      const link = document.createElement('a');
      link.href = '/templates/词典模板.txt';
      link.download = 'Speak-More-词典模板.txt';
      document.body.appendChild(link);
      link.click();
      link.remove();
      setMessage('模板已下载');
    });
  return (
    <section className="sm-content-page sm-vocab-page" style={{ minHeight: 0 }}>
      <PageHeader
        title="个人词典"
        desc="让常用词按你希望的写法出现。"
        right={
          <>
            <Btn
              icon="download"
              disabled={busy || loading || loadError}
              onClick={() => void download()}
            >
              下载词典
            </Btn>
            <Btn
              icon="upload"
              title="UTF-8 TXT，每行一个词，文件不超过 2 MB。"
              disabled={busy || loading || loadError}
              onClick={choose}
            >
              导入词典
            </Btn>
            <Btn
              icon="download"
              title="下载 TXT 模板，按每行一个词填写。"
              disabled={busy}
              onClick={() => void downloadTemplate()}
            >
              下载模板
            </Btn>
          </>
        }
      />
      <input
        ref={fileInput}
        type="file"
        accept=".txt,text/plain"
        hidden
        onChange={(event) => {
          void readFile(event.currentTarget.files?.[0]);
          event.currentTarget.value = '';
        }}
      />
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void add();
        }}
        className="sm-vocab-add"
        style={{ display: 'flex', gap: 12, marginBottom: 24 }}
      >
        <input
          aria-label="输入词语"
          placeholder="输入词语，例如 worktree"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          style={fieldStyle}
          disabled={busy || loading || loadError}
        />
        <Btn variant="primary" disabled={busy || loading || loadError || !draft.trim()}>
          添加
        </Btn>
      </form>
      <p
        role="status"
        aria-live="polite"
        style={{ fontSize: 13, color: 'var(--ol-ink-3)', minHeight: 18 }}
      >
        {message}
      </p>
      {loadError && (
        <p role="alert">
          词典加载失败。<Btn onClick={() => void refresh()}>重新加载</Btn>
        </p>
      )}
      {loading && <p role="status">正在加载…</p>}
      {pending && (
        <div
          role="dialog"
          aria-label="词典导入预览"
          style={{
            padding: 20,
            border: '1px solid var(--ol-line)',
            borderRadius: 10,
            marginBottom: 20,
          }}
        >
          <h2 style={{ fontSize: 16, margin: '0 0 12px' }}>导入预览</h2>
          <p>
            新增 {pending.preview.added} 条 · 重复 {pending.preview.duplicate} 条 · 无效{' '}
            {pending.preview.invalid} 条
          </p>
          {pending.preview.invalid > 0 ? (
            <p role="alert">存在无效词条，请修正后重新导入。此次不会写入任何词条。</p>
          ) : (
            <p>确认后合并到当前词典，保留已有词条。</p>
          )}
          <div style={{ display: 'flex', gap: 8 }}>
            <Btn
              variant="primary"
              disabled={busy || pending.preview.invalid > 0 || pending.preview.added === 0}
              onClick={() =>
                void run(async () => {
                  const result = await importVocabularyTxt(pending.text);
                  setPending(null);
                  await refresh();
                  setMessage(`已导入 ${result.added} 条，跳过重复 ${result.duplicate} 条。`);
                })
              }
            >
              确认导入
            </Btn>
            <Btn disabled={busy} onClick={() => setPending(null)}>
              取消
            </Btn>
          </div>
        </div>
      )}
      {items.map((item) => (
        <div
          key={item.id}
          style={{
            display: 'flex',
            gap: 12,
            alignItems: 'center',
            padding: '20px 4px',
            borderBottom: '1px solid var(--ol-line)',
          }}
        >
          {editing === item.id ? (
            <>
              <input
                aria-label="编辑词条"
                value={editDraft}
                onChange={(event) => setEditDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') {
                    event.preventDefault();
                    void save();
                  }
                  if (event.key === 'Escape') setEditing(null);
                }}
                style={fieldStyle}
                disabled={busy}
                autoFocus
              />
              <Btn disabled={busy} onClick={() => void save()}>
                保存
              </Btn>
              <Btn disabled={busy} onClick={() => setEditing(null)}>
                取消
              </Btn>
            </>
          ) : (
            <>
              <span style={{ flex: 1, minWidth: 0, overflowWrap: 'anywhere' }}>{item.phrase}</span>
              <Btn
                icon="edit"
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  setEditing(item.id);
                  setEditDraft(item.phrase);
                }}
              >
                编辑
              </Btn>
              <Btn
                icon="trash"
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    await removeVocab(item.id);
                    await refresh();
                    setMessage('已删除');
                  })
                }
              >
                删除
              </Btn>
            </>
          )}
        </div>
      ))}
      <p style={{ fontSize: 12, color: 'var(--ol-ink-3)', marginTop: 24 }}>
        UTF-8 TXT，一行一个词。导入自动合并重复词；最多 10,000 条，单条最多 100 个 Unicode
        字符，文件不超过 2 MB。
      </p>
    </section>
  );
}
