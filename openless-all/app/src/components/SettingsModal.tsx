import type { ReactNode } from 'react';
import type { OS } from './WindowChrome';
import type { SettingsSectionId } from '../pages/settings/navigation';
import { ProductSettings } from '../pages/product/ProductSettings';
export type { SettingsSectionId } from '../pages/settings/navigation';
interface SettingsModalProps {
  os: OS;
  onClose: () => void;
  initialSettingsSection?: SettingsSectionId;
  closing?: boolean;
  accountSync?: ReactNode;
  onEditPrompt?: () => void;
  modelBusy?: boolean;
}
/** Settings is a single scrolling destination. The shell owns main navigation. */
export function SettingsModal({
  accountSync,
  onEditPrompt,
  closing = false,
  modelBusy = false,
}: SettingsModalProps) {
  return (
    <div
      data-settings-surface="product"
      aria-hidden={closing || undefined}
      style={{
        height: '100%',
        overflowY: 'auto',
        background: 'var(--ol-surface)',
        opacity: closing ? 0 : 1,
        transition: 'opacity 150ms',
      }}
    >
      <ProductSettings
        accountSync={accountSync}
        onEditPrompt={onEditPrompt}
        modelBusy={modelBusy}
      />
    </div>
  );
}
