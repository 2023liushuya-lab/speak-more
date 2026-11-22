import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { PRODUCT_NAME } from '../lib/brand';
import { isTauriNow } from '../lib/ipc/shared';
import { MouthMark } from './MouthMark';
import { SPEAK_MORE_RELEASES_URL } from './SafeModeScreen';
import { useTranslation } from 'react-i18next';

/** Real startup gate: mouth motion follows pending readiness and respects reduced motion. */
export function CoreStartupScreen({
  error,
  compact = false,
}: {
  error?: string | null;
  compact?: boolean;
}) {
  const { t } = useTranslation();
  const [recoveryError, setRecoveryError] = useState('');
  const inTauri = isTauriNow();

  const runRecovery = async (fn: () => Promise<void>) => {
    setRecoveryError('');
    try {
      await fn();
    } catch (err) {
      setRecoveryError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="ol-startup" data-compact={compact || undefined}>
      <div className="ol-startup-content" role={error ? 'alert' : 'status'} aria-busy={!error}>
        {!compact && <MouthMark size={72} pending={!error} />}
        <strong>{error ? t('startup.failed') : PRODUCT_NAME}</strong>
        <p>{t(error ? 'startup.recovery' : 'startup.loading')}</p>
        {error && !compact && (
          <>
            <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'center', gap: 8 }}>
              <button
                className="ol-startup-retry"
                type="button"
                onClick={() => window.location.reload()}
              >
                {t('startup.retry')}
              </button>
              {inTauri && (
                <>
                  <button
                    type="button"
                    onClick={() => void runRecovery(() => invoke('speak_more_safe_mode_open_logs'))}
                    style={{
                      padding: '8px 12px',
                      borderRadius: 8,
                      border: '1px solid var(--ol-line)',
                      background: 'var(--ol-surface)',
                      color: 'var(--ol-ink)',
                      cursor: 'pointer',
                    }}
                  >
                    打开日志目录
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      void runRecovery(() =>
                        invoke('open_external_url', { url: SPEAK_MORE_RELEASES_URL }),
                      )
                    }
                    style={{
                      padding: '8px 12px',
                      borderRadius: 8,
                      border: '1px solid var(--ol-line)',
                      background: 'var(--ol-surface)',
                      color: 'var(--ol-ink)',
                      cursor: 'pointer',
                    }}
                  >
                    下载最新稳定版
                  </button>
                </>
              )}
            </div>
            {recoveryError && (
              <p role="alert" style={{ color: 'var(--ol-err)' }}>
                {recoveryError}
              </p>
            )}
            <details>
              <summary>{t('startup.details')}</summary>
              <pre>{error}</pre>
            </details>
          </>
        )}
      </div>
    </div>
  );
}
