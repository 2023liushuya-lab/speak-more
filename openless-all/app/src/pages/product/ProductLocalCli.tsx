import { useContext, useEffect, useRef, useState } from 'react';
import { detectLocalCliProvider } from '../../lib/ipc/local-cli';
import { CredentialEditor } from './ProductCredentialEditor';
import { ProviderFormContext } from '../settings/ProviderForm';
import { localCliSetupHint } from './productSettingsLogic';
export function ProductLocalCli({
  provider,
  channelId,
  frozen = false,
  onReady,
  onVerified,
  detectProvider = detectLocalCliProvider,
}: {
  onReady?: (ready: boolean) => void;
  onVerified?: () => Promise<void>;
  detectProvider?: typeof detectLocalCliProvider;
  frozen?: boolean;
  provider: 'local-codex' | 'local-claude-code';
  channelId: string;
}) {
  const form = useContext(ProviderFormContext);
  const [verified, setVerified] = useState(false);
  const [result, setResult] = useState<Awaited<ReturnType<typeof detectLocalCliProvider>> | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const detectionGeneration = useRef(0);
  useEffect(() => {
    detectionGeneration.current += 1;
    setResult(null);
    setVerified(false);
    onReady?.(false);
    setError('');
    setBusy(false);
  }, [provider, channelId]);
  useEffect(
    () => () => {
      ++detectionGeneration.current;
    },
    [],
  );
  const detect = async () => {
    const generation = ++detectionGeneration.current;
    setError('');
    setVerified(false);
    onReady?.(false);
    const check = async () => {
      setBusy(true);
      try {
        const next = await detectProvider({ providerType: provider });
        if (generation !== detectionGeneration.current) return;
        setResult(next);
        const ready = next.installed && next.loggedIn && next.supported;
        if (ready) await onVerified?.();
        if (generation === detectionGeneration.current) {
          setVerified(ready);
          onReady?.(ready);
        }
      } finally {
        if (generation === detectionGeneration.current) setBusy(false);
      }
    };
    try {
      if (form) {
        if (!(await form.finish(check))) setError('配置尚未保存，请检查输入后重试。');
      } else await check();
    } catch {
      if (generation === detectionGeneration.current) setError('连接检查失败，请重试。');
    }
  };
  return (
    <div className="sm-cli">
      <p>
        {result
          ? `${result.installed ? '已安装' : '未安装'} · ${result.loggedIn ? '已登录' : '未登录'}${result.version ? ` · ${result.version}` : ''}`
          : '检查本机客户端是否可用'}
      </p>

      <button
        type="button"
        disabled={frozen || busy || form?.leaving || verified}
        onClick={() => void detect()}
      >
        {busy ? '验证中…' : verified ? '已完成' : '验证'}
      </button>
      {result && localCliSetupHint(result) && <p role="alert">{localCliSetupHint(result)}</p>}
      {result?.installed && (
        <details>
          <summary>高级设置</summary>
          <CredentialEditor
            disabled={frozen || busy}
            onEdited={() => {
              setVerified(false);
              onReady?.(false);
            }}
            channelId={channelId}
            field={{
              account: 'ark.model_id',
              suggestions: result.models,
              label: '模型（可选）',
              placeholder:
                provider === 'local-codex'
                  ? '默认 gpt-6-luna（独立隔离任务）'
                  : '留空使用客户端默认模型',
            }}
          />
        </details>
      )}
      <p role="status">{error}</p>
      <p className="sm-note">
        检测检查安装、版本与客户端登录，不发送模型请求；实际整理仍受网络与账号额度影响。
      </p>
    </div>
  );
}
