import { PRODUCT_NAME } from '../../lib/brand';
import { MouthMark } from '../../components/MouthMark';
// About → version info / check updates / font size / doc links.
// "Personalization" was once its own tab but was left with only font size, so it merged into "About".
// "Join the Beta channel" moved to the bottom of the Advanced page (see BetaChannelSection); here the
// icon area keeps only the stable-channel "check updates" button.

import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Row } from '../../components/ui/Row';
import { getPlatformCapabilities, openExternal } from '../../lib/ipc';
import type { PlatformCapabilities } from '../../lib/types';
import { APP_VERSION_LABEL } from '../../lib/appVersion';
import { Card } from '../_atoms';
import { useConservativeLayout, useLayoutStack } from '../../lib/useMobileLayout';
import { btnGhostStyle, SectionTitle } from './shared';
import { CheckUpdateButton } from './CheckUpdateButton';

const HELP_URL = 'https://github.com/2023liushuya-lab/voice-input-mac#readme';
const RELEASE_NOTES_URL = 'https://github.com/2023liushuya-lab/voice-input-mac/releases';

export function AboutSection() {
  const { t } = useTranslation();
  const baseLayoutStack = useLayoutStack();
  const conservativeLayout = useConservativeLayout();
  const compactLayout = baseLayoutStack || conservativeLayout;
  const appIconSize = compactLayout ? 36 : 56;
  const [platformCaps, setPlatformCaps] = useState<PlatformCapabilities | null>(null);

  useEffect(() => {
    void getPlatformCapabilities().then(setPlatformCaps);
  }, []);

  return (
    <>
      {/* ─── Version info + check updates (stable) ─────────────────────── */}
      <Card>
        <div
          className="ol-inline-composite"
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: compactLayout ? 4 : 14,
            minWidth: 0,
            flexWrap: 'nowrap',
          }}
        >
          <MouthMark size={appIconSize} />
          <div style={{ flex: 1, minWidth: 0 }}>
            <div
              style={{
                fontSize: 17,
                fontWeight: 'var(--ol-font-weight-semibold)',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
              }}
            >
              {PRODUCT_NAME}
            </div>
            <div
              style={{
                fontSize: 12,
                color: 'var(--ol-ink-3)',
                marginTop: 2,
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
              }}
            >
              {t('modal.about.tagline')} · {APP_VERSION_LABEL} · Based on OpenLess
            </div>
          </div>
          {/* Top right of the icon: stable-channel check-updates button. Beta channel lives on the Advanced page. */}
          {platformCaps?.supportsAutoUpdate === true && (
            <CheckUpdateButton channel="stable" compact={compactLayout} />
          )}
        </div>
      </Card>

      {/* Personalization (font size) removed as requested (page slimming). */}

      {/* ─── Documentation links ─────────────────────────────────────── */}
      <Card>
        <SectionTitle>{t('settings.about.linksTitle')}</SectionTitle>
        <Row label={t('modal.about.source')}>
          <button
            style={btnGhostStyle}
            onClick={() => openExternal('https://github.com/2023liushuya-lab/voice-input-mac')}
          >
            GitHub
          </button>
        </Row>
        <Row label={t('modal.about.docs')}>
          <button style={btnGhostStyle} onClick={() => openExternal(HELP_URL)}>
            README
          </button>
        </Row>
        <Row label={t('modal.sections.helpCenter')}>
          <button style={btnGhostStyle} onClick={() => openExternal(HELP_URL)}>
            {t('modal.sections.helpCenter')}
          </button>
        </Row>
        <Row label={t('modal.sections.releaseNotes')}>
          <button style={btnGhostStyle} onClick={() => openExternal(RELEASE_NOTES_URL)}>
            {t('modal.sections.releaseNotes')}
          </button>
        </Row>
        <Row label={t('modal.about.feedback')}>
          <button
            style={btnGhostStyle}
            onClick={() =>
              openExternal('https://github.com/2023liushuya-lab/voice-input-mac/issues')
            }
          >
            {t('modal.about.feedbackBtn')}
          </button>
        </Row>
        <Row label="OpenLess 开源来源">
          <button
            style={btnGhostStyle}
            onClick={() => openExternal('https://github.com/Open-Less/openless')}
          >
            OpenLess · AGPL-3.0
          </button>
        </Row>
      </Card>
    </>
  );
}
