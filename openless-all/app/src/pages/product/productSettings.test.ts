const assert = Object.assign(
  (condition: unknown, message?: string) => {
    if (!condition) throw new Error(message ?? 'Assertion failed');
  },
  {
    equal: (actual: unknown, expected: unknown, message?: string) => {
      if (actual !== expected) throw new Error(message ?? `${actual} !== ${expected}`);
    },
    deepEqual: (actual: unknown, expected: unknown, message?: string) => {
      if (JSON.stringify(actual) !== JSON.stringify(expected))
        throw new Error(message ?? `${JSON.stringify(actual)} !== ${JSON.stringify(expected)}`);
    },
    rejects: async (action: () => Promise<unknown>) => {
      let rejected = false;
      try {
        await action();
      } catch {
        rejected = true;
      }
      if (!rejected) throw new Error('Expected rejection');
    },
  },
);
import {
  selectService,
  credentialFields,
  localModelAction,
  createWriteQueue,
} from './productSettingsLogic';
import type { Channel } from '../../lib/ipc/channels';
const channel = (id: string, providerType: string, enabled = false): Channel => ({
  id,
  providerType,
  enabled,
  name: '',
  order: 0,
  lastTest: null,
});
let channels = [channel('saved-tencent', 'tencent-cloud'), channel('old', 'volcengine', true)];
const created: string[] = [];
const selected: string[] = [];
const api = {
  list: async () => channels.map((c) => ({ ...c })),
  create: async (_kind: string, provider: string) => {
    created.push(provider);
    channels.push(channel('new', provider));
    return 'new';
  },
  enable: async (_kind: string, id: string, enabled: boolean) => {
    channels = channels.map((c) => (c.id === id ? { ...c, enabled } : c));
  },
  activate: async (_kind: string, id: string) => {
    if (!channels.find((c) => c.id === id)?.enabled)
      throw new Error('the selected provider channel is disabled');
    selected.push(id);
  },
};
assert.equal(await selectService(api, 'asr', 'tencent-cloud'), 'saved-tencent');
assert.deepEqual(created, []);
assert.deepEqual(
  channels.filter((c) => c.enabled).map((c) => c.id),
  ['saved-tencent'],
);
await selectService(api, 'asr', 'volcengine');
assert.equal(channels.length, 2, 'switching retains saved credentials by retaining channels');
assert.equal(selected[selected.length - 1], 'old');
channels.push(channel('downloaded-sensevoice', 'experimental-sensevoice'));
assert.equal(
  await selectService(api, 'asr', 'experimental-sensevoice', 'downloaded-sensevoice'),
  'downloaded-sensevoice',
  'a downloaded disabled model must be enabled before selecting it',
);
assert.deepEqual(
  channels.filter((c) => c.enabled).map((c) => c.id),
  ['downloaded-sensevoice'],
);
await selectService(api, 'asr', 'bailian-qwen3-realtime');
assert.deepEqual(created, ['bailian-qwen3-realtime']);
assert.deepEqual(
  channels.filter((c) => c.enabled).map((c) => c.id),
  ['new'],
);
channels.push(channel('second-tencent', 'tencent-cloud'));
assert.equal(
  await selectService(api, 'asr', 'tencent-cloud', 'second-tencent'),
  'second-tencent',
  'explicitly remembered service channel wins over older saved duplicates',
);
const beforeFailure = structuredClone(channels);
await assert.rejects(() =>
  selectService(
    {
      ...api,
      activate: async () => {
        throw new Error('vault locked');
      },
    },
    'asr',
    'tencent-cloud',
  ),
);
assert.deepEqual(channels, beforeFailure, 'failed activation restores enabled state');
assert.deepEqual(
  credentialFields('asr', 'tencent_cloud')
    .filter((f) => f.secret)
    .map((f) => f.account),
  ['tencent_cloud.secret_id', 'tencent_cloud.secret_key'],
);
assert(
  credentialFields('asr', 'volcengine', 'app_id_token').some(
    (f) => f.account === 'volcengine.access_key',
  ),
);
assert(
  !credentialFields('asr', 'volcengine', 'api_key').some(
    (f) => f.account === 'volcengine.access_key',
  ),
);
assert(credentialFields('asr', 'api_key').some((f) => f.account === 'asr.api_key'));
assert.equal(localModelAction({ phase: 'downloading', channelId: null }), 'cancel');
assert.equal(localModelAction({ phase: 'preparing', channelId: null }), 'wait');
assert.equal(localModelAction({ phase: 'ready', channelId: null }), 'wait');
assert.equal(localModelAction({ phase: 'ready', channelId: 'model' }), 'use');
assert.equal(localModelAction({ phase: 'failed', channelId: null }), 'download');
const queue = createWriteQueue();
const writes: number[] = [];
await Promise.all([
  queue(async () => {
    writes.push(1);
    throw new Error('offline');
  }).catch(() => {}),
  queue(async () => {
    writes.push(2);
  }),
]);
assert.deepEqual(writes, [1, 2], 'one failed autosave does not block later edits');
console.log('product settings behavior passed');
