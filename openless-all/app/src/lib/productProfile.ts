import type { OS } from '../components/WindowChrome';
import type { ProviderDescriptor } from './ipc/providers';

const MAC_CLOUD_ASR_PROVIDERS = new Set(['volcengine', 'bailian', 'tencent-cloud']);

/** Limit new macOS channels without migrating saved channels or changing Core protocol rules.
 * SenseVoice (`experimental-sensevoice`) stays managed by Advanced → Local models:
 * that flow downloads/verifies the model and creates its channel after runtime preparation.
 * Codex OAuth is a historical provider, not a Codex CLI integration.
 */
export function productProviderDescriptors(
  kind: 'asr' | 'llm',
  os: OS,
  descriptors: readonly ProviderDescriptor[],
  currentProviderId?: string,
): ProviderDescriptor[] {
  if (os !== 'mac') return [...descriptors];
  return descriptors.filter(
    (descriptor) =>
      descriptor.kind === kind &&
      (descriptor.providerType === currentProviderId ||
        (kind === 'asr'
          ? MAC_CLOUD_ASR_PROVIDERS.has(descriptor.providerType)
          : descriptor.providerType === 'custom')),
  );
}
