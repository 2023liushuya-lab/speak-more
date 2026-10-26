import { useEffect, useRef, useState } from 'react';
import { isTauri, listStylePacks, saveVoicePrompt } from '../lib/ipc';
import type { StylePack } from '../lib/types';
import { persistSinglePrompt } from '../lib/singlePrompt';
import DEFAULT_PROMPT from '../assets/default-voice-prompt.md?raw';

export function PromptEditor({
  onDirtyChange,
  onBusyChange,
}: {
  onDirtyChange?: (dirty: boolean) => void;
  onBusyChange?: (busy: boolean) => void;
}) {
  const [pack, setPack] = useState<StylePack | null>(null);
  const [text, setText] = useState('');
  const [baseline, setBaseline] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');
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
  const save = async () => {
    if (busy.current || loading) return;
    busy.current = true;
    setSaving(true);
    setStatus('');
    setError('');
    try {
      const result = await persistSinglePrompt(pack, text, {
        list: listStylePacks,
        save: saveVoicePrompt,
      });
      if (!mounted.current) return;
      setPack(result.pack);
      setBaseline(result.pack.prompt);
      if (result.active === true)
        setStatus(isTauri ? '已保存，下次录音生效' : '演示中已保存；桌面持久化与录音仍需原生验证');
      else if (result.active === false)
        setError('已保存，但当前启用的 Prompt 已发生变化；不会自动切换或覆盖其他选择。');
      else setStatus('已保存；暂时无法确认当前启用状态，请稍后重新打开此页检查。');
    } catch (reason) {
      if (mounted.current)
        setError(
          reason instanceof Error
            ? reason.message
            : typeof reason === 'object' && reason !== null && 'message' in reason
              ? String(reason.message)
              : String(reason),
        );
    } finally {
      busy.current = false;
      if (mounted.current) setSaving(false);
    }
  };
  return (
    <section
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
        disabled={loading || saving}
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
      {status && <p role="status">{status}</p>}
      <footer style={{ display: 'flex', justifyContent: 'space-between', gap: 12 }}>
        <button
          disabled={loading || saving}
          onClick={() => {
            if (window.confirm('将编辑区恢复为默认 Prompt？点击保存后生效。')) {
              setText(DEFAULT_PROMPT);
              setStatus('');
            }
          }}
        >
          恢复默认
        </button>
        <button disabled={loading || saving || !pack || !text.trim()} onClick={() => void save()}>
          {saving ? '正在保存…' : '保存'}
        </button>
      </footer>
    </section>
  );
}
