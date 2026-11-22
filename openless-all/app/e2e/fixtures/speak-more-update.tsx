import { createRoot } from 'react-dom/client';
import { mockIPC } from '@tauri-apps/api/mocks';
import SpeakMoreUpdates from '../../src/components/SpeakMoreUpdates';
import { HotkeySettingsProvider } from '../../src/state/HotkeySettingsContext';
import { mockSettings } from '../../src/lib/ipc/mock-data';

let installations = 0;
mockIPC((cmd) => {
  switch (cmd) {
    case 'get_startup_snapshot':
      return { contractVersion: '2.0.0', backend: { running: true } };
    case 'get_settings_snapshot':
      return { revision: 1, preferences: { ...mockSettings, autoUpdateCheck: false } };
    case 'get_capsule_snapshot':
      return { state: new URLSearchParams(location.search).get('phase') || 'idle' };
    case 'speak_more_check_update':
      return { rid: 7, version: '0.1.0-beta.5', notes: '更新说明示例' };
    case 'speak_more_install_update':
      document.querySelector('output')!.textContent = String(++installations);
      return;
    default:
      return null;
  }
});
createRoot(document.getElementById('root')!).render(
  <HotkeySettingsProvider>
    <button onClick={() => window.dispatchEvent(new Event('speak-more:check-update'))}>
      检查更新
    </button>
    <output>0</output>
    <SpeakMoreUpdates />
  </HotkeySettingsProvider>,
);
