import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  listChannels,
  createChannel,
  setChannelEnabled,
  recordChannelTest,
  type ChannelKind,
} from '../../lib/ipc/channels';
import { listProviderDescriptors, type ProviderDescriptor } from '../../lib/ipc/providers';
import {
  readCredential,
  setCredential,
  setActiveAsrProvider,
  setActiveLlmProvider,
  validateProviderCredentials,
} from '../../lib/ipc/asr-credentials';
import { updateSettingFields } from '../../lib/ipc/settings';
import { selectService, prepareService, credentialFields } from './productSettingsLogic';
import { ProductModelSelect } from './ProductModelSelect';
import { CredentialEditor } from './ProductCredentialEditor';
import { ProductLocalCli } from './ProductLocalCli';
import { detectLocalCliProvider } from '../../lib/ipc/local-cli';
import { ProviderFormContext, useProviderForm } from '../settings/ProviderForm';
export { CredentialEditor } from './ProductCredentialEditor';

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

const selectionApi = {
  list: listChannels,
  recordTest: recordChannelTest,
  activate: activateProductService,
};

export function ProductServiceSettings({
  kind,
  frozen = false,
  onEditPrompt,
  onReady,
  validationProbe = validateProviderCredentials,
  cliDetection = detectLocalCliProvider,
  completionApi = selectionApi,
}: {
  kind: ChannelKind;
  onReady?: (ready: boolean) => void;
  frozen?: boolean;
  onEditPrompt?: () => void;
  validationProbe?: typeof validateProviderCredentials;
  cliDetection?: typeof detectLocalCliProvider;
  completionApi?: typeof selectionApi;
}) {
  const { t } = useTranslation();
  const form = useProviderForm();
  const [provider, setProvider] = useState('');
  const [channelId, setChannelId] = useState('');
  const [descriptors, setDescriptors] = useState<ProviderDescriptor[]>([]);
  const [message, setMessage] = useState('');
  const [busy, setBusy] = useState(false);
  const [local, setLocal] = useState(false);
  const [volcMode, setVolcMode] = useState('app_id_token');
  const [volcService, setVolcService] = useState('standard');
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [verifiedChannelId, setVerifiedChannelId] = useState('');
  const generation = useRef(0);
  const remembered = useRef(new Map<string, string>());
  const invalidate = () => {
    ++generation.current;
    setVerifiedChannelId('');
    setMessage('');
    onReady?.(false);
  };
  const blocked = frozen || busy || form.leaving;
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
          if (current.lastTest?.ok) {
            setVerifiedChannelId(current.id);
            setMessage('已完成');
            onReady?.(true);
          }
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
    try {
      return await form.finish(async () => {
        setBusy(true);
        const id = await prepareService(
          serviceApi,
          kind,
          next,
          preferredId ?? remembered.current.get(next),
        );
        if (request !== generation.current) return;
        remembered.current.set(next, id);
        setProvider(next);
        setChannelId(id);
        setVerifiedChannelId('');
        setAdvancedOpen(!descriptors.find((item) => item.providerType === next)?.defaultModel);
        setMessage('');
        if (kind === 'asr')
          setLocal(['experimental-sensevoice', 'experimental-textstream'].includes(next));
      });
    } catch (e) {
      if (request === generation.current) setMessage(`保存失败：${String(e)}`);
      return false;
    } finally {
      if (request === generation.current) setBusy(false);
    }
  };
  const descriptor = descriptors.find((d) => d.providerType === provider);
  const isCli = provider === 'local-codex' || provider === 'local-claude-code';
  const presets = descriptors
    .filter(
      (item) =>
        item.defaultEndpoint &&
        item.defaultModel &&
        ['api_key', 'api_key_unless_custom_endpoint'].includes(item.authRequirement),
    )
    .sort((a, b) => Number(b.providerType === 'deepseek') - Number(a.providerType === 'deepseek'));
  const isPreset = kind === 'llm' && presets.some((item) => item.providerType === provider);
  const visibleCloud =
    kind === 'llm' || ['tencent-cloud', 'volcengine', 'bailian-qwen3-realtime'].includes(provider);
  const completeSelection = async (
    nextProvider = provider,
    id = channelId,
    request = generation.current,
  ) => {
    if (request !== generation.current) return;
    await completionApi.recordTest(kind, id, true, null, null);
    if (request !== generation.current) return;
    await completionApi.activate(kind, nextProvider, id);
    if (request !== generation.current) return;
    setProvider(nextProvider);
    setChannelId(id);
    setVerifiedChannelId(id);
    setMessage('已完成');
    onReady?.(true);
  };
  const validationError = (error: unknown) => {
    const text = String(error);
    if (/4004/.test(text))
      return '腾讯云额度不足或未开通后付费，请在腾讯云控制台检查语音识别服务（4004）。';
    if (/provider model is not configured|model.*missing/i.test(text))
      return '请在高级设置中填写模型名称。';
    if (/endpoint.*not configured|endpoint.*missing/i.test(text))
      return '请在高级设置中填写服务地址。';
    if (/providerRequestTimedOut|providerRequestTimeout/.test(text))
      return '连接超时，请检查网络后重试。';
    if (/providerConnectionFailed/.test(text)) return '无法连接服务，请检查网络或代理后重试。';
    if (/providerResponseInvalid/.test(text))
      return '服务返回了无法识别的结果，请检查服务商与模型配置。';
    if (/providerHttpStatus:401|providerHttpStatus:403/.test(text))
      return '密钥或账号权限未通过验证，请检查后重试。';
    if (/providerHttpStatus:429/.test(text)) return '服务请求受限，请检查账号额度或稍后重试。';
    return `验证失败：${text}`;
  };
  const validate = async () => {
    const request = generation.current;
    onReady?.(false);
    try {
      const finished = await form.finish(async () => {
        setBusy(true);
        setMessage('正在验证…');
        if (kind === 'llm' && provider.startsWith('custom')) {
          if (!(await readCredential('ark.model_id', channelId))?.trim())
            throw Error('provider model is not configured');
          if (!(await readCredential('ark.endpoint', channelId))?.trim())
            throw Error('provider endpoint is not configured');
        }
        if (request !== generation.current) return;
        const result = await validationProbe(kind, channelId);
        if (request !== generation.current) return;
        if (!result.ok) throw Error('服务未通过验证，请检查配置。');
        await completeSelection(provider, channelId, request);
      });
      if (!finished) setMessage('配置尚未保存，请检查输入后重试。');
    } catch (e) {
      if (request === generation.current) {
        setMessage(validationError(e));
        if (/model|endpoint/i.test(String(e))) setAdvancedOpen(true);
      }
    } finally {
      setBusy(false);
    }
  };
  const saveVolc = async (account: string, value: string) => {
    invalidate();
    setBusy(true);
    setMessage('正在保存…');
    try {
      await setCredential(account, value, channelId);
      if (account.endsWith('auth_mode')) setVolcMode(value);
      else setVolcService(value);
      setMessage('');
    } catch (e) {
      setMessage(`保存失败：${String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <ProviderFormContext.Provider value={form}>
      {kind === 'asr' && (
        <label className="sm-row">
          运行方式
          <select
            value={local ? 'local' : 'cloud'}
            disabled={blocked}
            onChange={(e) => {
              setLocal(e.target.value === 'local');
              invalidate();
            }}
          >
            <option value="cloud">云服务</option>
            <option value="local">本地模型</option>
          </select>
        </label>
      )}
      {kind === 'asr' && local ? (
        <ProductModelSelect
          frozen={blocked}
          activeChannelId={channelId}
          verifiedChannelId={verifiedChannelId}
          onSelectionChange={invalidate}
          onUse={async (id) => {
            const request = ++generation.current;
            setBusy(true);
            try {
              const finished = await form.finish(async () => {
                const channel = (await completionApi.list('asr')).find((c) => c.id === id);
                if (request !== generation.current) return;
                if (!channel) throw Error('模型通道不可用，请重试验证。');
                await completeSelection(channel.providerType, id, request);
              });
              if (!finished) throw Error('配置尚未保存，请检查输入后重试。');
            } finally {
              if (request === generation.current) setBusy(false);
            }
          }}
        />
      ) : (
        <>
          <label className="sm-row">
            {kind === 'asr' ? '服务商' : '接入方式'}
            <select
              aria-label={kind === 'asr' ? '服务商' : '文字整理接入方式'}
              value={visibleCloud ? provider : ''}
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
                  {presets.map((item) => (
                    <option value={item.providerType} key={item.providerType}>
                      {t(`settings.providers.presets.${item.labelKey}`, {
                        defaultValue: item.providerType,
                      })}
                    </option>
                  ))}
                  <option value="custom">自定义服务</option>
                  <option value="local-codex">本地 Codex</option>
                  <option value="local-claude-code">本地 Claude Code</option>
                  {provider &&
                    !isPreset &&
                    !['custom', 'local-codex', 'local-claude-code'].includes(provider) && (
                      <option value={provider}>已保存的服务（{provider}）</option>
                    )}
                </>
              )}
            </select>
          </label>
          {channelId && isCli ? (
            <ProductLocalCli
              key={channelId}
              provider={provider}
              channelId={channelId}
              frozen={frozen}
              detectProvider={cliDetection}
              onReady={(ready) => {
                if (!ready) {
                  setVerifiedChannelId('');
                  setMessage('');
                  onReady?.(false);
                }
              }}
              onVerified={() => completeSelection()}
            />
          ) : (
            channelId &&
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
                )
                  .filter((field) => kind !== 'llm' || field.secret)
                  .map((field) => (
                    <CredentialEditor
                      key={`${channelId}:${field.account}`}
                      channelId={channelId}
                      disabled={frozen || busy}
                      field={field}
                      onEdited={invalidate}
                    />
                  ))}
                {kind === 'llm' && (
                  <details
                    open={advancedOpen}
                    onToggle={(event) => setAdvancedOpen(event.currentTarget.open)}
                  >
                    <summary>高级设置</summary>
                    {credentialFields(kind, descriptor.authRequirement)
                      .filter((field) => !field.secret)
                      .map((field) => (
                        <CredentialEditor
                          key={`${channelId}:${field.account}`}
                          channelId={channelId}
                          disabled={frozen || busy}
                          field={{
                            ...field,
                            required: !isPreset,
                            placeholder: field.account.endsWith('endpoint')
                              ? (descriptor.defaultEndpoint ?? field.placeholder)
                              : (descriptor.defaultModel ?? field.placeholder),
                          }}
                          onEdited={invalidate}
                        />
                      ))}
                  </details>
                )}
                {provider === 'tencent-cloud' && (
                  <p>密钥所属账号需已开通语音识别，并有可用额度。</p>
                )}
                {kind === 'asr' && !['volcengine', 'tencent-cloud'].includes(provider) && (
                  <CredentialEditor
                    disabled={blocked}
                    key={`${channelId}:model`}
                    channelId={channelId}
                    field={{
                      account: 'asr.model',
                      label: '模型',
                      placeholder: descriptor.defaultModel ?? '',
                    }}
                    onEdited={invalidate}
                  />
                )}
                <button
                  type="button"
                  disabled={blocked || verifiedChannelId === channelId}
                  onClick={() => void validate()}
                >
                  {busy ? '验证中…' : '验证'}
                </button>
                <p className="sm-note">验证会发送一次短测试，可能使用服务商额度。</p>
              </div>
            )
          )}
        </>
      )}
      <p className="sm-status" role="status">
        {message || (channelId ? '配置完成后，验证一次即可使用。' : '请选择服务。')}
      </p>
      {kind === 'llm' && onEditPrompt && (
        <>
          <button type="button" onClick={onEditPrompt} disabled={!onEditPrompt}>
            编辑整理 Prompt
          </button>
        </>
      )}
    </ProviderFormContext.Provider>
  );
}
