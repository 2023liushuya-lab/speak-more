import type { Channel, ChannelKind } from '../../lib/ipc/channels';
export interface ServiceApi {
  list: (kind: ChannelKind) => Promise<Channel[]>;
  create: (kind: ChannelKind, provider: string, name: string) => Promise<string>;
  enable: (kind: ChannelKind, id: string, enabled: boolean) => Promise<void>;
  activate: (kind: ChannelKind, id: string) => Promise<void>;
}
/** Select a configuration candidate without replacing the working service. */
export async function prepareService(
  api: ServiceApi,
  kind: ChannelKind,
  provider: string,
  preferredId?: string,
): Promise<string> {
  const channels = await api.list(kind);
  const saved =
    channels.find((channel) => channel.id === preferredId && channel.providerType === provider) ??
    channels
      .filter((channel) => channel.providerType === provider)
      .sort((a, b) => Number(b.enabled) - Number(a.enabled) || a.order - b.order)[0];
  if (saved) return saved.id;
  const id = await api.create(kind, provider, '');
  await api.enable(kind, id, false);
  return id;
}
/** Keep one channel per service and never delete other saved services. */
export async function selectService(
  api: ServiceApi,
  kind: ChannelKind,
  provider: string,
  preferredId?: string,
): Promise<string> {
  const channels = await api.list(kind);
  let id =
    channels.find((c) => c.id === preferredId && c.providerType === provider)?.id ??
    channels
      .filter((c) => c.providerType === provider)
      .sort((a, b) => Number(b.enabled) - Number(a.enabled) || a.order - b.order)[0]?.id;
  if (!id) id = await api.create(kind, provider, '');
  try {
    // Downloaded models and previously used services may be disabled. Core
    // deliberately rejects selecting a disabled channel; enable it first while
    // retaining the old service until activation has succeeded.
    await api.enable(kind, id, true);
    await api.activate(kind, id);
    for (const channel of channels)
      if (channel.id !== id && channel.enabled) await api.enable(kind, channel.id, false);
    return id;
  } catch (error) {
    await Promise.allSettled(channels.map((c) => api.enable(kind, c.id, c.enabled)));
    if (!channels.some((c) => c.id === id)) await api.enable(kind, id, false).catch(() => {});
    const previous = channels.filter((c) => c.enabled).sort((a, b) => a.order - b.order)[0];
    if (previous) await api.activate(kind, previous.id).catch(() => {});
    throw error;
  }
}
export interface CredentialField {
  account: string;
  label: string;
  secret?: boolean;
  placeholder?: string;
  suggestions?: string[];
  required?: boolean;
}
export function credentialFields(
  kind: ChannelKind,
  auth: string,
  volcMode = 'app_id_token',
): CredentialField[] {
  if (kind === 'llm')
    return [
      { account: 'ark.endpoint', label: '服务地址', placeholder: 'https://api.example.com/v1' },
      { account: 'ark.model_id', label: '模型', placeholder: '输入模型名称' },
      { account: 'ark.api_key', label: 'API Key', secret: true },
    ];
  if (auth === 'tencent_cloud')
    return [
      { account: 'tencent_cloud.secret_id', label: 'SecretId', secret: true },
      { account: 'tencent_cloud.secret_key', label: 'SecretKey', secret: true },
    ];
  if (auth === 'volcengine')
    return [
      ...(volcMode === 'api_key'
        ? [{ account: 'volcengine.api_key', label: 'API Key', secret: true }]
        : [
            { account: 'volcengine.app_key', label: 'App ID' },
            { account: 'volcengine.access_key', label: 'Access Token', secret: true },
          ]),
      {
        account: 'volcengine.resource_id',
        label: 'Resource ID',
        placeholder: 'volc.bigasr.sauc.duration',
      },
    ];
  return [{ account: 'asr.api_key', label: 'API Key', secret: true }];
}
export function localModelAction(status: {
  phase: string;
  channelId: string | null;
}): 'use' | 'cancel' | 'download' | 'wait' {
  if (status.phase === 'downloading') return 'cancel';
  if (status.phase === 'ready' && status.channelId) return 'use';
  if (['preparing', 'removing', 'ready'].includes(status.phase)) return 'wait';
  return 'download';
}
export function createWriteQueue() {
  let tail: Promise<unknown> = Promise.resolve();
  return <T>(write: () => Promise<T>): Promise<T> => {
    const next = tail.catch(() => undefined).then(write);
    tail = next;
    return next;
  };
}
export function localCliSetupHint(result: {
  installed: boolean;
  loggedIn: boolean;
  supported: boolean;
  errorCode?: string | null;
}): string {
  if (!result.installed || result.errorCode === 'cliNotFound')
    return '未找到本机客户端，请先安装官方 CLI 后重新检查。';
  if (result.errorCode === 'cliProbeFailed') return '客户端状态检查失败，请稍后重试。';
  if (!result.supported)
    return result.errorCode === 'cliUnsupportedVersion'
      ? '此客户端版本尚不兼容，请使用受支持的版本。'
      : '客户端缺少所需的安全隔离能力，暂不能用于文字整理。';
  if (!result.loggedIn) return '请在官方客户端完成登录，然后重新检查。';
  return '';
}
