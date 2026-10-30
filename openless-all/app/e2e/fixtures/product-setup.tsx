import React, { useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { ProductOnboarding } from '../../src/components/ProductOnboarding';
import { HotkeySettingsProvider } from '../../src/state/HotkeySettingsContext';
import { i18nReady } from '../../src/i18n';
import {
  CredentialEditor,
  ProductServiceSettings,
  activateProductService,
} from '../../src/pages/product/ProductServiceSettings';
import {
  readCredential,
  setCredential,
  getCredentialPresence,
} from '../../src/lib/ipc/asr-credentials';
import { createChannel, listChannels, recordChannelTest } from '../../src/lib/ipc/channels';
import { getSettings } from '../../src/lib/ipc/settings';
import '../../src/styles/tokens.css';
import '../../src/styles/global.css';

const account = 'tencent_cloud.secret_key';
const channelId = 'synthetic-credential-test';
function CredentialFixture() {
  const [reads, setReads] = useState(0);
  const [writes, setWrites] = useState(0);
  const releaseRead = useRef<(() => void) | null>(null);
  const [readPending, setReadPending] = useState(false);
  const [api] = useState(() => ({
    read: async (account: string, provider: string) => {
      setReads((count) => count + 1);
      const saved = await readCredential(account, provider);
      if (new URLSearchParams(location.search).has('deferred')) {
        setReadPending(true);
        await new Promise<void>((resolve) => {
          releaseRead.current = resolve;
        });
        setReadPending(false);
      }
      return saved;
    },
    presence: getCredentialPresence,
    write: async (account: string, value: string, provider: string) => {
      setWrites((count) => count + 1);
      return setCredential(account, value, provider);
    },
  }));
  return (
    <main className="sm-settings-page">
      <CredentialEditor
        channelId={channelId}
        field={{ account, label: 'SecretKey', secret: true }}
        api={api}
      />
      <button type="button">离开输入框</button>
      <button type="button" disabled={!readPending} onClick={() => releaseRead.current?.()}>
        完成旧读取
      </button>
      <output data-testid="reads">{reads}</output>
      <output data-testid="writes">{writes}</output>
    </main>
  );
}
function ServiceFixture({ kind = 'llm' }: { kind?: 'asr' | 'llm' }) {
  const [ready, setReady] = useState(false);
  const [checks, setChecks] = useState(0);
  const [checkedSavedDraft, setCheckedSavedDraft] = useState(false);
  const [active, setActive] = useState('');
  const [mounted, setMounted] = useState(true);
  const [selectionPending, setSelectionPending] = useState('');
  const [activations, setActivations] = useState(0);
  const releaseSelection = useRef<(() => void) | null>(null);
  const [completionApi] = useState(() => {
    const defer = async (stage: string) => {
      if (new URLSearchParams(location.search).get('defer-selection') !== stage) return;
      setSelectionPending(stage);
      await new Promise<void>((resolve) => {
        releaseSelection.current = resolve;
      });
      setSelectionPending('');
    };
    return {
      list: async (...args: Parameters<typeof listChannels>) => {
        await defer('list');
        return listChannels(...args);
      },
      recordTest: async (...args: Parameters<typeof recordChannelTest>) => {
        await defer('record');
        return recordChannelTest(...args);
      },
      activate: async (...args: Parameters<typeof activateProductService>) => {
        setActivations((count) => count + 1);
        return activateProductService(...args);
      },
    };
  });
  return (
    <main className="sm-settings-page">
      {mounted && (
        <ProductServiceSettings
          completionApi={completionApi}
          kind={kind}
          onReady={setReady}
          cliDetection={async (args) => ({
            providerType: args.providerType,
            installed: true,
            loggedIn: true,
            supported: true,
            version: 'synthetic-version',
            path: '/synthetic/cli',
            models: ['synthetic-model'],
            error: null,
          })}
          validationProbe={async (_kind, channel) => {
            setChecks((count) => count + 1);
            setCheckedSavedDraft(
              (await readCredential('ark.api_key', channel)) === 'synthetic-replacement',
            );
            if ((await readCredential('ark.model_id', channel)) === 'rejected-model')
              throw Error('providerRequestTimedOut');
            return { ok: true };
          }}
        />
      )}
      <button type="button" onClick={() => setMounted(false)}>
        卸载配置表单
      </button>
      <button
        type="button"
        disabled={!selectionPending}
        onClick={() => releaseSelection.current?.()}
      >
        完成待定选择
      </button>
      <output data-testid="selection-pending">{selectionPending}</output>
      <output data-testid="activations">{activations}</output>
      <button
        type="button"
        onClick={async () => {
          const settings = await getSettings();
          setActive(
            (await listChannels(kind)).find(
              (channel) =>
                channel.id ===
                (kind === 'llm' ? settings.activeLlmProvider : settings.activeAsrProvider),
            )?.providerType ?? '',
          );
        }}
      >
        查看当前服务
      </button>
      <output data-testid="ready">{String(ready)}</output>
      <output data-testid="checks">{checks}</output>
      <output data-testid="saved-draft">{String(checkedSavedDraft)}</output>
      <output data-testid="active">{active}</output>
    </main>
  );
}
void i18nReady.then(async () => {
  await setCredential(account, 'synthetic-saved-secret', channelId);
  const view = new URLSearchParams(location.search).get('view');
  if (view === 'service') {
    const working = await createChannel('llm', 'deepseek', 'Synthetic working service');
    await activateProductService('llm', 'deepseek', working);
    await setCredential('ark.api_key', 'synthetic-original', working);
    await setCredential('ark.endpoint', 'https://configured.example.test/v1', working);
    await setCredential('ark.model_id', 'saved-custom-model', working);
  }
  createRoot(document.getElementById('root')!).render(
    view === 'model' ? (
      <ServiceFixture kind="asr" />
    ) : view === 'service' ? (
      <ServiceFixture />
    ) : view === 'credential' ? (
      <CredentialFixture />
    ) : (
      <HotkeySettingsProvider>
        <ProductOnboarding onComplete={() => {}} />
      </HotkeySettingsProvider>
    ),
  );
});
