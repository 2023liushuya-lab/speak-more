import { activateProductService } from './ProductServiceSettings';
import { listChannels } from '../../lib/ipc/channels';
import { getSettings } from '../../lib/ipc/settings';
const assert = (condition: unknown, message: string) => {
  if (!condition) throw new Error(message);
};
const before = await listChannels('asr');
const oldIds = before.map((c) => c.id);
const id = await activateProductService('asr', 'tencent-cloud');
const channels = await listChannels('asr');
assert(channels.filter((c) => c.enabled).length === 1, 'binding enables exactly one channel');
assert(channels.find((c) => c.enabled)?.id === id, 'binding uses the selected channel');
assert(
  oldIds.every((old) => channels.some((c) => c.id === old)),
  'binding retains all saved service configurations',
);
assert(
  (await getSettings()).activeAsrProvider === id,
  'binding persists active selection through typed settings IPC',
);
assert(
  (await getSettings()).pipelineMode === 'traditional',
  'product ASR selection uses the standard pipeline',
);
assert(
  (await activateProductService('asr', 'tencent-cloud')) === id,
  'switching back reuses stored service',
);
console.log('product service IPC bindings passed');
