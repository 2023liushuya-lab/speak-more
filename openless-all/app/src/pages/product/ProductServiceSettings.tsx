import { useEffect, useRef, useState } from 'react';
import {
  listChannels,
  createChannel,
  setChannelEnabled,
  type ChannelKind,
} from '../../lib/ipc/channels';
import { listProviderDescriptors, type ProviderDescriptor } from '../../lib/ipc/providers';
import {
  readCredential,
  setCredential,
  getCredentialPresence,
  setActiveAsrProvider,
  setActiveLlmProvider,
  validateProviderCredentials,
} from '../../lib/ipc/asr-credentials';
import { updateSettingFields } from '../../lib/ipc/settings';
import {
  selectService,
  credentialFields,
  createWriteQueue,
  type CredentialField,
} from './productSettingsLogic';
import { ProductModelSelect } from './ProductModelSelect';

const serviceApi = {
  list: listChannels,
  create: createChannel,
  enable: setChannelEnabled,
  activate: async (kind: ChannelKind, id: string) => {
    if (kind === 'asr') await setActiveAsrProvider(id);
    else await setActiveLlmProvider(id);
    await updateSettingFields({
      [kind === 'asr' ? '/activeAsrProvider' : '/activeLlmProvider']: id,
      '/pipelineMode': 'traditional',
    });
  },
};
export const activateProductService = (kind: ChannelKind, provider: string, preferredId?: string) =>
  selectService(serviceApi, kind, provider, preferredId);

export function CredentialEditor({
  channelId,
  field,
  onSaved,
  onPending,
  disabled = false,
}: {
  channelId: string;
  disabled?: boolean;
  field: CredentialField;
  onSaved?: () => void;
  onPending?: (pending: boolean) => void;
}) {
  const [value, setValue] = useState('');
  const [message, setMessage] = useState('');
  const [shown, setShown] = useState(false);
  const [loading, setLoading] = useState(true);
  const [configured, setConfigured] = useState<boolean | null>(null);
  const draftRevision = useRef(0);
  const queue = useRef(createWriteQueue());
  const edited = useRef(false);
  useEffect(() => {
    let active = true;
    if (field.secret) {
      void getCredentialPresence([field.account], channelId)
        .then((presence) => {
          if (active) setConfigured(presence[field.account] === true);
        })
        .catch((e) => {
          if (active) setMessage(`读取配置状态失败：${String(e)}`);
        })
        .finally(() => {
          if (active) setLoading(false);
        });
      return () => {
        active = false;
      };
    } // Never fetch a saved secret into the webview.
    void readCredential(field.account, channelId)
      .then((v) => {
        if (active && !edited.current) setValue(v ?? '');
      })
      .catch((e) => {
        if (active) setMessage(`读取失败：${String(e)}`);
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [channelId, field.account, field.secret]);
  const persist = (next: string) => {
    if (disabled) {
      setMessage('正在录音或处理，请结束后再保存配置。');
      return;
    }
    const savedRevision = draftRevision.current;
    onPending?.(true);
    setMessage('正在保存…');
    void queue
      .current(async () => {
        await setCredential(field.account, next.trim(), channelId);
        onSaved?.();
      })
      .then(() => {
        setConfigured(!!next.trim());
        if (savedRevision === draftRevision.current) {
          setMessage(next.trim() ? '已保存' : '已清除');
          if (field.secret) setValue('');
        }
      })
      .catch((e) => setMessage(`保存失败：${String(e)}；请重试`))
      .finally(() => onPending?.(false));
  };
  return (
    <div className="sm-field">
      <label>
        {field.label}
        <input
          disabled={loading || disabled}
          type={field.secret && !shown ? 'password' : 'text'}
          autoComplete="off"
          value={value}
          placeholder={
            field.secret
              ? configured === true
                ? '已配置 · 输入以替换'
                : configured === false
                  ? '尚未配置'
                  : '读取配置状态…'
              : field.placeholder
          }
          onChange={(e) => {
            ++draftRevision.current;
            edited.current = true;
            setValue(e.target.value);
          }}
          onBlur={() => {
            if (edited.current) {
              edited.current = false;
              persist(value);
            }
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter') e.currentTarget.blur();
          }}
        />
      </label>
      {field.secret && (
        <span className="sm-field-actions">
          <button type="button" onClick={() => setShown(!shown)}>
            {shown ? '隐藏' : '显示'}
          </button>
          <button
            type="button"
            onClick={() => {
              setValue('');
              persist('');
            }}
          >
            清除
          </button>
        </span>
      )}
      <small role="status">{message}</small>
    </div>
  );
}

export function ProductServiceSettings({
  kind,
  frozen = false,
  onEditPrompt,
  cliSlot,
  onReady,
}: {
  kind: ChannelKind;
  onReady?: (ready: boolean) => void;
  frozen?: boolean;
  onEditPrompt?: () => void;
  cliSlot?: (provider: 'local-codex' | 'local-claude-code', channelId: string) => React.ReactNode;
}) {
  const [provider, setProvider] = useState('');
  const [channelId, setChannelId] = useState('');
  const [descriptors, setDescriptors] = useState<ProviderDescriptor[]>([]);
  const [message, setMessage] = useState('');
  const [busy, setBusy] = useState(false);
  const [local, setLocal] = useState(false);
  const [volcMode, setVolcMode] = useState('app_id_token');
  const [volcService, setVolcService] = useState('standard');
  const generation = useRef(0);
  const remembered = useRef(new Map<string, string>());
  const [pendingWrites, setPendingWrites] = useState(0);
  const credentialPending = (pending: boolean) => {
    if (pending) onReady?.(false);
    setPendingWrites((count) => Math.max(0, count + (pending ? 1 : -1)));
  };
  const blocked = frozen || busy || pendingWrites > 0;
  useEffect(() => {
    let active = true;
    onReady?.(false);
    void Promise.all([listProviderDescriptors(kind), listChannels(kind)])
      .then(([ds, cs]) => {
        if (!active) return;
        setDescriptors(ds);
        const current = cs.filter((c) => c.enabled).sort((a, b) => a.order - b.order)[0];
        if (current) {
          remembered.current.set(current.providerType, current.id);
          setProvider(current.providerType);
          setChannelId(current.id);
          setLocal(
            kind === 'asr' &&
              ['experimental-sensevoice', 'experimental-textstream'].includes(current.providerType),
          );
        }
      })
      .catch((e) => {
        if (active) setMessage(`读取失败：${String(e)}`);
      });
    return () => {
      active = false;
      ++generation.current;
    };
  }, [kind]);
  useEffect(() => {
    if (provider !== 'volcengine' || !channelId) return;
    let active = true;
    void Promise.all([
      readCredential('volcengine.auth_mode', channelId),
      readCredential('volcengine.service', channelId),
    ])
      .then(([mode, service]) => {
        if (active) {
          setVolcMode(mode === 'api_key' ? 'api_key' : 'app_id_token');
          setVolcService(service === 'agent_plan' ? 'agent_plan' : 'standard');
        }
      })
      .catch((e) => {
        if (active) setMessage(`读取失败：${String(e)}`);
      });
    return () => {
      active = false;
    };
  }, [channelId, provider]);
  const choose = async (next: string, preferredId?: string) => {
    onReady?.(false);
    const request = ++generation.current;
    setBusy(true);
    setMessage('正在保存…');
    try {
      const id = await activateProductService(
        kind,
        next,
        preferredId ?? remembered.current.get(next),
      );
      if (request !== generation.current) return;
      remembered.current.set(next, id);
      setProvider(next);
      setChannelId(id);
      setMessage('已保存 · 待验证');
      if (kind === 'asr')
        setLocal(['experimental-sensevoice', 'experimental-textstream'].includes(next));
      return true;
    } catch (e) {
      if (request === generation.current) setMessage(`保存失败：${String(e)}`);
      return false;
    } finally {
      if (request === generation.current) setBusy(false);
    }
  };
  const descriptor = descriptors.find((d) => d.providerType === provider);
  const isCli = provider === 'local-codex' || provider === 'local-claude-code';
  const visibleCloud =
    kind === 'llm' || ['tencent-cloud', 'volcengine', 'bailian-qwen3-realtime'].includes(provider);
  const validate = async () => {
    setBusy(true);
    setMessage('正在验证…');
    onReady?.(false);
    try {
      const result = await validateProviderCredentials(kind, channelId);
      setMessage(result.ok ? '连接可用；仍需实际语音测试' : '验证失败，请检查配置');
      onReady?.(result.ok);
    } catch (e) {
      setMessage(`验证失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  const saveVolc = async (account: string, value: string) => {
    setBusy(true);
    setMessage('正在保存…');
    try {
      await setCredential(account, value, channelId);
      if (account.endsWith('auth_mode')) setVolcMode(value);
      else setVolcService(value);
      setMessage('已保存 · 待验证');
    } catch (e) {
      setMessage(`保存失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      {kind === 'asr' && (
        <label className="sm-row">
          运行方式
          <select
            value={local ? 'local' : 'cloud'}
            disabled={blocked}
            onChange={(e) => {
              setLocal(e.target.value === 'local');
              onReady?.(false);
            }}
          >
            <option value="cloud">云服务</option>
            <option value="local">本地模型</option>
          </select>
        </label>
      )}
      {kind === 'asr' && local ? (
        <ProductModelSelect
          frozen={frozen}
          activeChannelId={channelId}
          onUse={async (id) => {
            const channel = (await listChannels('asr')).find((c) => c.id === id);
            if (!channel || !(await choose(channel.providerType, id)))
              throw Error('模型启用失败，请重试');
            onReady?.(true);
          }}
        />
      ) : (
        <>
          <label className="sm-row">
            {kind === 'asr' ? '服务商' : '接入方式'}
            <select
              aria-label={kind === 'asr' ? '服务商' : '文字整理接入方式'}
              value={kind === 'llm' && provider && !isCli ? 'custom' : visibleCloud ? provider : ''}
              disabled={blocked}
              onChange={(e) => void choose(e.target.value)}
            >
              <option value="" disabled>
                请选择
              </option>
              {kind === 'asr' ? (
                <>
                  <option value="tencent-cloud">腾讯云</option>
                  <option value="volcengine">火山引擎</option>
                  <option value="bailian-qwen3-realtime">阿里云</option>
                </>
              ) : (
                <>
                  <option value="custom">LLM API</option>
                  <option value="local-codex">本地 Codex</option>
                  <option value="local-claude-code">本地 Claude Code</option>
                </>
              )}
            </select>
          </label>
          {channelId && isCli
            ? (cliSlot?.(provider, channelId) ?? <p>本机客户端检测正在初始化。</p>)
            : channelId &&
              descriptor &&
              visibleCloud && (
                <div className="sm-service-fields">
                  {provider === 'volcengine' && (
                    <>
                      <label className="sm-row">
                        服务
                        <select
                          disabled={blocked}
                          value={volcService}
                          onChange={(e) => void saveVolc('volcengine.service', e.target.value)}
                        >
                          <option value="standard">标准语音服务</option>
                          <option value="agent_plan">语音 Agent 套餐</option>
                        </select>
                      </label>
                      {volcService === 'standard' && (
                        <label className="sm-row">
                          鉴权方式
                          <select
                            disabled={blocked}
                            value={volcMode}
                            onChange={(e) => void saveVolc('volcengine.auth_mode', e.target.value)}
                          >
                            <option value="app_id_token">App ID + Access Token</option>
                            <option value="api_key">API Key</option>
                          </select>
                        </label>
                      )}
                    </>
                  )}
                  {credentialFields(
                    kind,
                    descriptor.authRequirement,
                    volcService === 'agent_plan' ? 'api_key' : volcMode,
                  ).map((field) => (
                    <CredentialEditor
                      key={`${channelId}:${field.account}`}
                      channelId={channelId}
                      disabled={frozen || busy}
                      field={field}
                      onPending={credentialPending}
                      onSaved={() => setMessage('配置已保存 · 待验证')}
                    />
                  ))}
                  {provider === 'tencent-cloud' && (
                    <p>
                      填写 SecretId 和 SecretKey 后，应用会自动查询所属账号，无需填写 AppID。
                      密钥需有 cam:GetUserAppId 权限，对应账号还需开通语音识别服务。
                    </p>
                  )}
                  {kind === 'asr' && !['volcengine', 'tencent-cloud'].includes(provider) && (
                    <CredentialEditor
                      disabled={frozen}
                      key={`${channelId}:model`}
                      channelId={channelId}
                      field={{
                        account: 'asr.model',
                        label: '模型',
                        placeholder: descriptor.defaultModel ?? '',
                      }}
                      onPending={credentialPending}
                      onSaved={() => setMessage('配置已保存 · 待验证')}
                    />
                  )}
                  <button type="button" disabled={blocked} onClick={() => void validate()}>
                    验证连接
                  </button>
                </div>
              )}
        </>
      )}
      {kind === 'asr' && channelId && (
        <p className="sm-note">
          当前使用：
          {provider === 'experimental-sensevoice'
            ? 'SenseVoice Small'
            : provider === 'experimental-textstream'
              ? 'Qwen3-ASR 0.6B'
              : provider === 'tencent-cloud'
                ? '腾讯云'
                : provider === 'volcengine'
                  ? '火山引擎'
                  : '阿里云'}
        </p>
      )}
      <p className="sm-status" role="status">
        {message || (channelId ? '待验证' : '未配置')}
      </p>
      {kind === 'llm' && onEditPrompt && (
        <>
          <button type="button" onClick={onEditPrompt} disabled={!onEditPrompt}>
            编辑整理 Prompt
          </button>
        </>
      )}
    </>
  );
}
