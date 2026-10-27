import { useEffect, useRef, useState } from 'react';
import { detectLocalCliProvider } from '../../lib/ipc/local-cli';
import { CredentialEditor } from './ProductServiceSettings';
export function ProductLocalCli({
  provider,
  channelId,
  frozen = false,
  onReady,
}: {
  onReady?: (ready: boolean) => void;
  frozen?: boolean;
  provider: 'local-codex' | 'local-claude-code';
  channelId: string;
}) {
  const [result, setResult] = useState<Awaited<ReturnType<typeof detectLocalCliProvider>> | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const detectionGeneration = useRef(0);
  useEffect(() => {
    detectionGeneration.current += 1;
    setResult(null);
    onReady?.(false);
    setError('');
    setBusy(false);
  }, [provider, channelId]);
  const detect = async () => {
    const generation = ++detectionGeneration.current;
    setBusy(true);
    setError('');
    try {
      const next = await detectLocalCliProvider({ providerType: provider });
      if (generation === detectionGeneration.current) {
        setResult(next);
        onReady?.(next.installed && next.loggedIn && next.supported);
      }
    } catch (e) {
      if (generation === detectionGeneration.current) setError(String(e));
    } finally {
      if (generation === detectionGeneration.current) setBusy(false);
    }
  };
  return (
    <div className="sm-cli">
      <p>
        {result
          ? `${result.installed ? '已安装' : '未安装'} · ${result.loggedIn ? '已登录' : '未登录'}${result.version ? ` · ${result.version}` : ''}`
          : '尚未检测本机客户端'}
      </p>
      {result?.path && <p className="sm-note">{result.path}</p>}
      <button type="button" disabled={busy} onClick={() => void detect()}>
        {busy ? '检测中…' : '检测连接'}
      </button>
      {result && !result.installed && (
        <p>请安装官方 {provider === 'local-codex' ? 'Codex CLI' : 'Claude Code'}，再重新检测。</p>
      )}
      {result?.installed && !result.loggedIn && (
        <p>请在官方客户端完成登录后重新检测；本应用不读取或复制登录令牌。</p>
      )}
      {result && !result.supported && (
        <p role="alert">此客户端暂不支持受约束的无工具整理，不能用于录音。</p>
      )}
      {result?.installed && (
        <CredentialEditor
          disabled={frozen}
          channelId={channelId}
          field={{
            account: 'ark.model_id',
            label: '模型（可选）',
            placeholder:
              provider === 'local-codex'
                ? '默认 gpt-6-luna（独立隔离任务）'
                : '留空使用客户端默认模型',
          }}
        />
      )}
      <p role="status">{error || result?.error}</p>
      <p className="sm-note">
        检测检查安装、版本与客户端登录，不发送模型请求；实际整理仍受网络与账号额度影响。
      </p>
    </div>
  );
}
