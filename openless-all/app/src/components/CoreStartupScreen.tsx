import { PRODUCT_NAME } from '../lib/brand';
import { MouthMark } from './MouthMark';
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
  return (
    <div className="ol-startup" data-compact={compact || undefined}>
      <div className="ol-startup-content" role={error ? 'alert' : 'status'} aria-busy={!error}>
        {!compact && <MouthMark size={72} pending={!error} />}
        <strong>{error ? t('startup.failed') : PRODUCT_NAME}</strong>
        <p>{t(error ? 'startup.recovery' : 'startup.loading')}</p>
        {error && !compact && (
          <>
            <button
              className="ol-startup-retry"
              type="button"
              onClick={() => window.location.reload()}
            >
              {t('startup.retry')}
            </button>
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
