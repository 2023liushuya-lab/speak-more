import { createRoot } from 'react-dom/client';
import { mockIPC } from '@tauri-apps/api/mocks';
import SpeakMoreUpdates from '../../src/components/SpeakMoreUpdates';
import { HotkeySettingsProvider, useHotkeySettings } from '../../src/state/HotkeySettingsContext';
import { mockSettings } from '../../src/lib/ipc/mock-data';

let installations = 0;
let checks = 0;
const params = new URLSearchParams(location.search);
mockIPC((cmd, args) => {
  switch (cmd) {
    case 'get_startup_snapshot':
      return { contractVersion: '2.0.0', backend: { running: true } };
    case 'get_settings_snapshot':
      return { revision: 1, preferences: { ...mockSettings, autoUpdateCheck: params.has('auto') } };
    case 'get_capsule_snapshot':
      return { state: params.get('phase') || 'idle' };
    case 'speak_more_check_update': {
      document.querySelector('output')!.dataset.checks = String(++checks);
      const offer = { rid: checks, version: '0.1.0-beta.5', notes: '更新说明示例' };
      if (checks === 1 && params.has('deferred')) {
        return new Promise((resolve) => {
          const result = params.get('deferred') === 'current' ? null : offer;
          window.addEventListener('fixture:finish-check', () => resolve(result), { once: true });
        });
      }
      return offer;
    }
    case 'plugin:resources|close':
      document.querySelector('output')!.dataset.closed = String((args as { rid: number }).rid);
      return;
    case 'speak_more_install_update':
      if (params.has('downloadFailure') && checks === 1) {
        throw new Error('下载更新包时网络连接中断，请重试。');
      }
      document.querySelector('output')!.textContent = String(++installations);
      return;
    default:
      return null;
  }
});
function CheckButton() {
  const { prefs } = useHotkeySettings();
  return (
    <button
      disabled={!prefs}
      onClick={() => window.dispatchEvent(new Event('speak-more:check-update'))}
    >
      检查更新
    </button>
  );
}
createRoot(document.getElementById('root')!).render(
  <HotkeySettingsProvider>
    <CheckButton />
    <output>0</output>
    <SpeakMoreUpdates />
  </HotkeySettingsProvider>,
);
