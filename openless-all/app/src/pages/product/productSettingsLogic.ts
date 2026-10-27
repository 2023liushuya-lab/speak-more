import type { Channel, ChannelKind } from '../../lib/ipc/channels';
export interface ServiceApi {
  list: (kind: ChannelKind) => Promise<Channel[]>;
  create: (kind: ChannelKind, provider: string, name: string) => Promise<string>;
  enable: (kind: ChannelKind, id: string, enabled: boolean) => Promise<void>;
  activate: (kind: ChannelKind, id: string) => Promise<void>;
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
      { account: 'tencent_cloud.app_id', label: 'AppID' },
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
