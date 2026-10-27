import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from 'react';
import { isTauri, listStylePacks, saveVoicePrompt } from '../lib/ipc';
import type { StylePack } from '../lib/types';
import {
  compareCurrentPrompt,
  createPromptLeaveGuard,
  isVoicePromptConflict,
  persistComparedPrompt,
  persistSinglePrompt,
  type PromptComparison,
} from '../lib/singlePrompt';
import DEFAULT_PROMPT from '../assets/default-voice-prompt.md?raw';

export interface PromptEditorHandle {
  requestLeave(): Promise<boolean>;
}
interface PromptEditorProps {
  onDirtyChange?: (dirty: boolean) => void;
  onBusyChange?: (busy: boolean) => void;
}
export const PromptEditor = forwardRef<PromptEditorHandle, PromptEditorProps>(function PromptEditor(
  { onDirtyChange, onBusyChange },
  ref,
) {
  const [pack, setPack] = useState<StylePack | null>(null);
  const [text, setText] = useState('');
  const [baseline, setBaseline] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');
  const [leaveOpen, setLeaveOpen] = useState(false);
  const [conflicted, setConflicted] = useState(false);
  const [comparison, setComparison] = useState<PromptComparison | null>(null);
  const mounted = useRef(false);
  const busy = useRef(false);
  const dirty = text !== baseline;
  useEffect(() => {
    mounted.current = true;
    void listStylePacks()
      .then((packs) => {
        if (!mounted.current) return;
        const active = packs.find((item) => item.active) ?? null;
        setPack(active);
        if (!active)
          setError(
            '未找到当前启用的 Prompt。请完成初始化后重新打开；此页不会自动创建或覆盖已有规则。',
          );
        const body = active?.prompt ?? DEFAULT_PROMPT;
        setText(body);
        setBaseline(body);
      })
      .catch((reason) => {
        if (mounted.current) setError(String(reason));
      })
      .finally(() => {
        if (mounted.current) setLoading(false);
      });
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    onDirtyChange?.(dirty);
  }, [dirty, onDirtyChange]);
  useEffect(() => {
    onBusyChange?.(saving);
  }, [saving, onBusyChange]);
  useEffect(() => () => onBusyChange?.(false), [onBusyChange]);
  useEffect(() => () => onDirtyChange?.(false), [onDirtyChange]);
  useEffect(() => {
    if (!dirty && !saving) return;
    const guard = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = '';
    };
    window.addEventListener('beforeunload', guard);
    return () => window.removeEventListener('beforeunload', guard);
  }, [dirty, saving]);
  const save = async (compared?: PromptComparison): Promise<boolean> => {
    if (busy.current || loading) return false;
    busy.current = true;
    setSaving(true);
    setStatus('');
    setError('');
    try {
      const store = { list: listStylePacks, save: saveVoicePrompt };
      const result = compared
        ? await persistComparedPrompt(compared, store)
        : await persistSinglePrompt(pack, text, store);
      if (!mounted.current) return false;
      setPack(result.pack);
      setConflicted(false);
      setComparison(null);
      setBaseline(result.pack.prompt);
      if (result.active === true)
        setStatus(isTauri ? '已保存，下次录音生效' : '演示中已保存；桌面持久化与录音仍需原生验证');
      else if (result.active === false)
        setError('已保存，但当前启用的 Prompt 已发生变化；不会自动切换或覆盖其他选择。');
      else setStatus('已保存；暂时无法确认当前启用状态，请稍后重新打开此页检查。');
      return true;
    } catch (reason) {
      if (mounted.current && isVoicePromptConflict(reason)) {
        setConflicted(true);
        setComparison(null);
      }
      if (mounted.current)
        setError(
          isVoicePromptConflict(reason)
            ? 'Prompt 已在其他地方更新。你的草稿仍保留，请比较版本后选择。'
            : reason instanceof Error
              ? reason.message
              : typeof reason === 'object' && reason !== null && 'message' in reason
                ? String(reason.message)
                : String(reason),
        );
      return false;
    } finally {
      busy.current = false;
      if (mounted.current) setSaving(false);
    }
  };
  const compare = async () => {
    if (!pack || busy.current) return;
    busy.current = true;
    setSaving(true);
    setError('');
    try {
      const next = await compareCurrentPrompt(pack, text, { list: listStylePacks });
      if (mounted.current) setComparison(next);
    } catch (reason) {
      if (mounted.current) setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      busy.current = false;
      if (mounted.current) setSaving(false);
    }
  };
  const latest = useRef({ dirty, save, baseline });
  latest.current = { dirty, save, baseline };
  const guard = useRef<ReturnType<typeof createPromptLeaveGuard> | null>(null);
  if (!guard.current)
    guard.current = createPromptLeaveGuard({
      hasChanges: () => latest.current.dirty,
      isBusy: () => busy.current,
      show: setLeaveOpen,
      save: () => latest.current.save(),
      discard: () => {
        setText(latest.current.baseline);
        setStatus('');
        setError('');
      },
    });
  useImperativeHandle(ref, () => ({ requestLeave: () => guard.current!.requestLeave() }), []);
  useEffect(() => () => guard.current?.dispose(), []);
  return (
    <section
      className="sm-content-page sm-prompt-page"
      style={{
        display: 'flex',
        flexDirection: 'column',
        gap: 18,
        flex: 1,
        minHeight: 500,
        maxWidth: 1050,
      }}
      aria-label="整理 Prompt"
    >
      <header>
        <h1 style={{ margin: 0, fontSize: 28 }}>整理 Prompt</h1>
        <p style={{ color: 'var(--ol-ink-3)', lineHeight: 1.7 }}>
          按照你的习惯整理口述。只有一个 Prompt，不需要选择表达模式。
        </p>
      </header>
      {!isTauri && <p role="note">浏览器演示：此页使用模拟数据，不代表桌面服务已连接。</p>}
      <label htmlFor="voice-prompt">
        整理规则 <span style={{ color: 'var(--ol-ink-3)' }}>{dirty ? '· 未保存' : ''}</span>
      </label>
      <textarea
        id="voice-prompt"
        value={text}
        disabled={loading || saving || !!comparison}
        onChange={(event) => {
          setText(event.target.value);
          setStatus('');
        }}
        spellCheck={false}
        style={{
          flex: 1,
          minHeight: 420,
          resize: 'vertical',
          borderRadius: 12,
          padding: 20,
          border: '1px solid var(--ol-line)',
          background: 'var(--ol-surface)',
          color: 'var(--ol-ink)',
          font: '14px/1.85 var(--ol-font-sans)',
        }}
      />
      <p style={{ margin: 0, color: 'var(--ol-ink-3)', fontSize: 13 }}>
        可用 {'{{HOTWORDS}}'} 引用词典。文字整理只接收识别结果，无法恢复未识别的声音或判断原始语调。
      </p>
      {error && (
        <p role="alert" style={{ color: 'var(--ol-red, #b44747)' }}>
          {error}
        </p>
      )}
      {conflicted && !comparison && (
        <button disabled={saving} onClick={() => void compare()}>
          比较当前已保存版本
        </button>
      )}
      {comparison && (
        <section
          aria-label="比较 Prompt 版本"
          style={{ border: '1px solid var(--ol-line)', borderRadius: 10, padding: 16 }}
        >
          <h2 style={{ fontSize: 17, marginTop: 0 }}>Prompt 已被其他修改更新</h2>
          <p>双方文字都保留。选择保留哪一版；保存仍会检查期间是否再次发生变动。</p>
          <div
            style={{ display: 'grid', gridTemplateColumns: 'repeat(2, minmax(0, 1fr))', gap: 12 }}
          >
            <label>
              我的草稿
              <textarea
                readOnly
                value={comparison.draft}
                style={{ width: '100%', minHeight: 180 }}
              />
            </label>
            <label>
              当前已保存版本
              <textarea
                readOnly
                value={comparison.saved.prompt}
                style={{ width: '100%', minHeight: 180 }}
              />
            </label>
          </div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10, marginTop: 12 }}>
            <button
              disabled={saving}
              onClick={() => {
                if (!window.confirm('放弃当前草稿，使用刚刚读取的已保存版本？')) return;
                setPack(comparison.saved);
                setText(comparison.saved.prompt);
                setBaseline(comparison.saved.prompt);
                setComparison(null);
                setConflicted(false);
                setError('');
                setStatus('已载入所比较的版本；后续保存仍会检查更新。');
              }}
            >
              使用已保存版本
            </button>
            <button disabled={saving} onClick={() => void save(comparison)}>
              保留我的修改并保存
            </button>
            <button disabled={saving} onClick={() => setComparison(null)}>
              继续编辑
            </button>
          </div>
        </section>
      )}
      {status && <p role="status">{status}</p>}
      {leaveOpen && (
        <div
          style={{
            position: 'fixed',
            inset: 0,
            zIndex: 10000,
            display: 'grid',
            placeItems: 'center',
            background: 'rgba(0,0,0,.28)',
          }}
          onKeyDown={(event) => {
            if (event.key === 'Escape' && !saving) {
              event.preventDefault();
              void guard.current?.choose('stay');
            }
            if (event.key === 'Tab') {
              const buttons = Array.from(
                event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'),
              );
              const first = buttons[0],
                last = buttons[buttons.length - 1];
              if (event.shiftKey && document.activeElement === first) {
                event.preventDefault();
                last?.focus();
              } else if (!event.shiftKey && document.activeElement === last) {
                event.preventDefault();
                first?.focus();
              }
            }
          }}
        >
          <div
            role="dialog"
            aria-modal="true"
            aria-labelledby="prompt-leave-title"
            style={{
              background: 'var(--ol-surface)',
              color: 'var(--ol-ink)',
              border: '1px solid var(--ol-line)',
              borderRadius: 14,
              padding: 24,
              maxWidth: 440,
              margin: 20,
            }}
          >
            <h2 id="prompt-leave-title" style={{ fontSize: 18, marginTop: 0 }}>
              Prompt 尚未保存
            </h2>
            <p>保存后离开，或放弃这次修改。也可以留在此页继续编辑。</p>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
              <button disabled={saving} onClick={() => void guard.current?.choose('save')}>
                {saving ? '正在保存…' : '保存并离开'}
              </button>
              <button disabled={saving} onClick={() => void guard.current?.choose('discard')}>
                放弃修改
              </button>
              <button
                disabled={saving}
                onClick={() => void guard.current?.choose('stay')}
                autoFocus
              >
                留在此页
              </button>
            </div>
          </div>
        </div>
      )}
      <footer style={{ display: 'flex', justifyContent: 'space-between', gap: 12 }}>
        <button
          disabled={loading || saving || !!comparison}
          onClick={() => {
            if (window.confirm('将编辑区恢复为默认 Prompt？点击保存后生效。')) {
              setText(DEFAULT_PROMPT);
              setStatus('');
            }
          }}
        >
          恢复默认
        </button>
        <button
          disabled={loading || saving || !!comparison || !pack || !text.trim()}
          onClick={() => void save()}
        >
          {saving ? '正在保存…' : '保存'}
        </button>
      </footer>
    </section>
  );
});
