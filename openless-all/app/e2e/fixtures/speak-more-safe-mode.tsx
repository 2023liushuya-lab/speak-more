import { createRoot } from 'react-dom/client';
import { mockIPC } from '@tauri-apps/api/mocks';
import '../../src/styles/tokens.css';
import {
  SafeModeScreen,
  SPEAK_MORE_RELEASES_URL,
  type SafeModeStatus,
} from '../../src/components/SafeModeScreen';

const state = {
  openedUrl: '',
  openedLogs: 0,
  resets: 0,
  relaunches: 0,
};

function syncLog() {
  const out = document.querySelector('[data-testid="safe-mode-state"]');
  if (out) out.textContent = JSON.stringify(state);
}

mockIPC((cmd, args) => {
  switch (cmd) {
    case 'open_external_url':
      state.openedUrl = String((args as { url?: string })?.url ?? '');
      syncLog();
      return null;
    case 'speak_more_safe_mode_open_logs':
      state.openedLogs += 1;
      syncLog();
      return null;
    case 'speak_more_safe_mode_reset_preferences':
      state.resets += 1;
      syncLog();
      return '已重置应用偏好并清除崩溃计数（词典与 Prompt 已保留）。';
    case 'speak_more_safe_mode_exit_and_relaunch':
      state.relaunches += 1;
      syncLog();
      return null;
    default:
      return null;
  }
});

const status: SafeModeStatus = {
  active: true,
  reason: 'crash_loop',
  consecutiveFailures: 2,
  lastCrashSummary: 'src-tauri/src/lib.rs:1133:10: simulated startup panic',
  appVersion: '0.1.0-beta.4',
  logDir: '/tmp/speak-more-logs',
  dataDir: '/tmp/speak-more-data',
  releasesUrl: SPEAK_MORE_RELEASES_URL,
};

createRoot(document.getElementById('root')!).render(
  <>
    <SafeModeScreen status={status} />
    <pre data-testid="safe-mode-state">{JSON.stringify(state)}</pre>
  </>,
);
