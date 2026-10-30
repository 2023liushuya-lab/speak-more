import {
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import {
  getCredentialPresence,
  readCredential,
  setCredential,
} from '../../lib/ipc/asr-credentials';
import { CredentialDraft } from '../settings/credentialDraft';
import { ProviderFormContext } from '../settings/ProviderForm';
import type { CredentialField } from './productSettingsLogic';

const credentialApi = {
  read: readCredential,
  write: setCredential,
  presence: getCredentialPresence,
};

export function CredentialEditor({
  channelId,
  field,
  onSaved,
  onPending,
  onEdited,
  disabled = false,
  api = credentialApi,
}: {
  channelId: string;
  disabled?: boolean;
  field: CredentialField;
  onSaved?: () => void;
  onPending?: (pending: boolean) => void;
  onEdited?: () => void;
  api?: typeof credentialApi;
}) {
  const form = useContext(ProviderFormContext);
  const suggestionsId = useId();
  const [shown, setShown] = useState(false);
  const [revealedValue, setRevealedValue] = useState<string | null>(null);
  const [revealing, setRevealing] = useState(false);
  const [revealError, setRevealError] = useState('');
  const [editing, setEditing] = useState(false);
  const [configured, setConfigured] = useState<boolean | null>(null);
  const revealGeneration = useRef(0);
  const liveDraft = useRef<CredentialDraft | null>(null);
  const callbacks = useRef({ onSaved, onPending, onEdited, disabled });
  callbacks.current = { onSaved, onPending, onEdited, disabled };
  const draft = useMemo(() => {
    const next = new CredentialDraft(
      async () => {
        if (!field.secret) return api.read(field.account, channelId);
        const presence = await api.presence([field.account], channelId);
        if (liveDraft.current === next) setConfigured(presence[field.account] === true);
        return '';
      },
      async (value) => {
        if (callbacks.current.disabled) throw new Error('configuration is frozen');
        // Empty secret drafts and the visual mask are never deletion requests.
        if (field.secret && !value.trim()) return;
        callbacks.current.onPending?.(true);
        try {
          await api.write(field.account, value.trim(), channelId);
          if (liveDraft.current === next) {
            ++revealGeneration.current;
            setRevealing(false);
            setConfigured(!!value.trim());
            setShown(false);
            setRevealedValue(null);
            callbacks.current.onSaved?.();
          }
        } finally {
          callbacks.current.onPending?.(false);
        }
      },
    );
    return next;
  }, [api, channelId, field.account, field.secret]);
  const state = useSyncExternalStore(draft.subscribe, draft.snapshot, draft.snapshot);
  useEffect(() => {
    liveDraft.current = draft;
    setConfigured(null);
    setShown(false);
    setRevealedValue(null);
    setEditing(false);
    void draft.load();
    return () => {
      liveDraft.current = null;
      ++revealGeneration.current;
      draft.dispose();
    };
  }, [draft]);
  useEffect(
    () => form?.register(field.account, draft.flush),
    [form?.register, field.account, draft],
  );
  useEffect(() => {
    form?.track(
      field.account,
      !state.loaded || state.dirty || ['saving', 'readError', 'saveError'].includes(state.status),
    );
  }, [form?.track, field.account, state.loaded, state.dirty, state.status]);
  useEffect(() => {
    const hide = () => {
      ++revealGeneration.current;
      setShown(false);
      setRevealedValue(null);
      setRevealing(false);
    };
    window.addEventListener('blur', hide);
    return () => window.removeEventListener('blur', hide);
  }, []);
  const toggleReveal = async () => {
    if (shown) {
      ++revealGeneration.current;
      setShown(false);
      setRevealedValue(null);
      return;
    }
    if (state.dirty) {
      setShown(true);
      return;
    }
    if (!configured) {
      setShown(true);
      return;
    }
    const request = ++revealGeneration.current;
    setRevealing(true);
    setRevealError('');
    try {
      const saved = await api.read(field.account, channelId);
      if (request === revealGeneration.current) {
        setRevealedValue(saved ?? '');
        setEditing(false);
        setShown(true);
      }
    } catch {
      if (request === revealGeneration.current) setRevealError('无法显示密钥，请重试。');
    } finally {
      if (request === revealGeneration.current) setRevealing(false);
    }
  };
  const value =
    field.secret && !state.dirty && !editing
      ? shown
        ? (revealedValue ?? state.value)
        : ''
      : state.value;
  const message =
    revealError ||
    (state.status === 'saving'
      ? '正在保存…'
      : state.status === 'saveError'
        ? '保存失败，请重试。'
        : state.status === 'readError'
          ? '读取配置失败，请重试。'
          : state.status === 'saved'
            ? field.secret && !state.value.trim() && configured
              ? '已保留原有密钥'
              : '已保存'
            : '');
  return (
    <div className="sm-field">
      <label>
        {field.label}
        <input
          disabled={!state.loaded || disabled}
          type={field.secret && !shown ? 'password' : 'text'}
          autoComplete="off"
          required={field.required}
          list={field.suggestions?.length ? suggestionsId : undefined}
          value={value}
          placeholder={
            field.secret
              ? configured === true
                ? '********'
                : configured === false
                  ? '尚未配置'
                  : '读取配置状态…'
              : field.placeholder
          }
          onChange={(e) => {
            ++revealGeneration.current;
            setRevealing(false);
            setRevealedValue(null);
            setEditing(true);
            draft.edit(e.target.value);
            form?.invalidate(field.account);
            callbacks.current.onEdited?.();
          }}
          onFocus={() => {
            if (field.secret && !shown) setEditing(true);
          }}
          onClick={(event) => {
            if (field.secret && !state.dirty && !shown) event.currentTarget.select();
          }}
          onBlur={(event) => {
            setEditing(false);
            if (!(
              event.relatedTarget instanceof Element &&
              event.relatedTarget.closest('[data-credential-action]')
            ))
              void draft.flush();
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter') e.currentTarget.blur();
          }}
        />
        {field.suggestions?.length ? (
          <datalist id={suggestionsId}>
            {field.suggestions.map((model) => (
              <option value={model} key={model} />
            ))}
          </datalist>
        ) : null}
      </label>
      {field.secret && (
        <span className="sm-field-actions">
          <button
            type="button"
            data-credential-action
            disabled={!state.loaded || disabled || revealing}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => void toggleReveal()}
          >
            {revealing ? '读取中…' : shown ? '隐藏' : '显示'}
          </button>
        </span>
      )}
      <small role="status">{message}</small>
      {state.status === 'readError' && (
        <button type="button" disabled={disabled} onClick={() => void draft.load()}>
          重试读取
        </button>
      )}
    </div>
  );
}
