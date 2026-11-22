import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

export const SPEAK_MORE_RELEASES_URL =
  'https://github.com/2023liushuya-lab/speak-more-downloads/releases';

export interface SafeModeStatus {
  active: boolean;
  reason: string | null;
  consecutiveFailures: number;
  lastCrashSummary: string | null;
  appVersion: string;
  logDir: string;
  dataDir: string | null;
  releasesUrl: string;
}

export interface SafeModeActions {
  openDownloadPage: (url: string) => Promise<void>;
  resetPreferences: () => Promise<string>;
  openLogs: () => Promise<void>;
  exitAndRelaunch: () => Promise<void>;
}

const defaultActions: SafeModeActions = {
  openDownloadPage: (url) => invoke('open_external_url', { url }),
  resetPreferences: () => invoke<string>('speak_more_safe_mode_reset_preferences'),
  openLogs: () => invoke('speak_more_safe_mode_open_logs'),
  exitAndRelaunch: () => invoke('speak_more_safe_mode_exit_and_relaunch'),
};

const reasonTitle: Record<string, string> = {
  crash_loop: '检测到连续启动异常，已进入安全模式',
  manual: '已手动开启安全模式',
  env: '已通过环境变量开启安全模式',
};

export function SafeModeScreen({
  status,
  actions = defaultActions,
}: {
  status: SafeModeStatus;
  actions?: SafeModeActions;
}) {
  const [confirmReset, setConfirmReset] = useState(false);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState('');
  const [error, setError] = useState('');

  const run = async (fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      await fn();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const title = (status.reason && reasonTitle[status.reason]) || '已进入安全模式';
  const releasesUrl = status.releasesUrl || SPEAK_MORE_RELEASES_URL;

  return (
    <main
      data-safe-mode-screen="true"
      style={{
        minHeight: '100%',
        display: 'grid',
        placeItems: 'center',
        padding: 28,
        background: 'var(--ol-surface)',
        color: 'var(--ol-ink)',
        fontFamily: 'var(--ol-font-sans)',
      }}
    >
      <section
        aria-labelledby="sm-safe-mode-title"
        style={{
          width: '100%',
          maxWidth: 540,
          display: 'flex',
          flexDirection: 'column',
          gap: 16,
          padding: 24,
          borderRadius: 12,
          border: '1px solid var(--ol-line)',
          background: 'var(--ol-canvas)',
        }}
      >
        <header style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <span style={{ fontSize: 12, color: 'var(--ol-ink-3)' }}>
            Speak More {status.appVersion} · 安全模式
            {status.consecutiveFailures > 0 ? ` · 连续异常 ${status.consecutiveFailures} 次` : ''}
          </span>
          <h1 id="sm-safe-mode-title" style={{ margin: 0, fontSize: 22, fontWeight: 650 }}>
            {title}
          </h1>
          <p style={{ margin: 0, fontSize: 13, lineHeight: 1.7, color: 'var(--ol-ink-2)' }}>
            当前已停用全局热键、录音胶囊与后台同步，只保留最小恢复入口。你的个人词典、整理 Prompt
            与历史记录不会被重置删除。
          </p>
        </header>

        {status.lastCrashSummary && (
          <details
            style={{
              padding: '10px 12px',
              borderRadius: 8,
              border: '1px solid var(--ol-line)',
              background: 'var(--ol-surface)',
              fontSize: 12,
            }}
          >
            <summary style={{ cursor: 'pointer', color: 'var(--ol-ink-2)' }}>
              查看最近异常摘要
            </summary>
            <pre
              style={{
                margin: '10px 0 0',
                whiteSpace: 'pre-wrap',
                overflowWrap: 'anywhere',
                fontFamily: 'var(--ol-font-mono)',
                fontSize: 11,
                color: 'var(--ol-ink-3)',
              }}
            >
              {status.lastCrashSummary}
            </pre>
          </details>
        )}

        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
          <button
            type="button"
            disabled={busy}
            onClick={() => void run(() => actions.openDownloadPage(releasesUrl))}
            style={{
              padding: '8px 14px',
              borderRadius: 7,
              border: '1px solid var(--ol-blue)',
              background: 'var(--ol-blue)',
              color: 'var(--ol-on-accent)',
              font: 'inherit',
              fontSize: 13,
              cursor: 'pointer',
            }}
          >
            下载最新稳定版
          </button>

          {!confirmReset ? (
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setConfirmReset(true);
                setNotice('');
                setError('');
              }}
              style={{
                padding: '8px 14px',
                borderRadius: 7,
                border: '1px solid var(--ol-line)',
                background: 'var(--ol-surface)',
                color: 'var(--ol-ink)',
                font: 'inherit',
                fontSize: 13,
                cursor: 'pointer',
              }}
            >
              重置应用偏好（保留词典与 Prompt）
            </button>
          ) : (
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    const message = await actions.resetPreferences();
                    setConfirmReset(false);
                    setNotice(message);
                  })
                }
                style={{
                  padding: '8px 14px',
                  borderRadius: 7,
                  border: '1px solid var(--ol-err)',
                  background: 'var(--ol-err)',
                  color: 'var(--ol-on-accent)',
                  font: 'inherit',
                  fontSize: 13,
                  cursor: 'pointer',
                }}
              >
                确认重置偏好（先自动备份）
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => setConfirmReset(false)}
                style={{
                  padding: '8px 12px',
                  borderRadius: 7,
                  border: '1px solid var(--ol-line)',
                  background: 'var(--ol-surface)',
                  color: 'var(--ol-ink-2)',
                  font: 'inherit',
                  fontSize: 13,
                  cursor: 'pointer',
                }}
              >
                取消
              </button>
            </div>
          )}

          <button
            type="button"
            disabled={busy}
            onClick={() => void run(() => actions.openLogs())}
            style={{
              padding: '8px 14px',
              borderRadius: 7,
              border: '1px solid var(--ol-line)',
              background: 'var(--ol-surface)',
              color: 'var(--ol-ink)',
              font: 'inherit',
              fontSize: 13,
              cursor: 'pointer',
            }}
          >
            打开日志目录
          </button>

          <button
            type="button"
            disabled={busy}
            onClick={() => void run(() => actions.exitAndRelaunch())}
            style={{
              padding: '8px 14px',
              borderRadius: 7,
              border: '1px solid var(--ol-line)',
              background: 'var(--ol-surface-2)',
              color: 'var(--ol-ink)',
              font: 'inherit',
              fontSize: 13,
              cursor: 'pointer',
            }}
          >
            尝试正常重启
          </button>
        </div>

        {notice && (
          <p role="status" style={{ margin: 0, fontSize: 12, color: 'var(--ol-ok)' }}>
            {notice}
          </p>
        )}
        {error && (
          <p role="alert" style={{ margin: 0, fontSize: 12, color: 'var(--ol-err)' }}>
            {error}
          </p>
        )}
      </section>
    </main>
  );
}
