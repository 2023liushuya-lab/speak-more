import { lazy, Suspense, useEffect, useState } from 'react';
import { Capsule } from './components/Capsule';
import { CapsuleTranscriptOverlay } from './components/LiveTranscriptPill';
import { CoreStartupScreen } from './components/CoreStartupScreen';
import { SafeModeScreen, type SafeModeStatus } from './components/SafeModeScreen';
import { GlobalDownloadProgress } from './components/GlobalDownloadProgress';
import { detectOS, type OS } from './components/WindowChrome';
import {
  checkAccessibilityPermission,
  checkMicrophonePermission,
  getPlatformCapabilities,
  getSettings,
  getStartupSnapshot,
  isTauri,
} from './lib/ipc';
import type { PlatformCapabilities } from './lib/types';
import { markStartup } from './lib/startupMetrics';
import { HotkeySettingsProvider } from './state/HotkeySettingsContext';

// Lazy-load pages per WebView by window purpose to cut resident memory. The capsule
// gives instant recording feedback — small and first-frame-latency sensitive — so it
// stays a direct import.
const AutoUpdateGate = lazy(() => import('./components/SpeakMoreUpdates'));
const FloatingShell = lazy(() =>
  import('./components/FloatingShell').then((m) => ({ default: m.FloatingShell })),
);
const ProductOnboarding = lazy(() =>
  import('./components/ProductOnboarding').then((m) => ({ default: m.ProductOnboarding })),
);

interface AppProps {
  isCapsule: boolean;
  isCapsuleRail: boolean;
  forcedOs?: OS | null;
}

type Gate = 'checking' | 'incompatible' | 'onboarding' | 'ready';

/**
 * All Tauri webviews share the same fail-closed startup boundary. The capsule also calls
 * business IPC, so it cannot skip the 2.0 handshake just for not being the main window.
 * requireBackendReady reuses one Promise internally, so later main-window reads never trigger
 * a second startup request.
 */
export function App(props: AppProps) {
  const isMainWindow = !props.isCapsule && !props.isCapsuleRail;
  const [ready, setReady] = useState(!isTauri);
  const [error, setError] = useState<string | null>(null);
  const [safeMode, setSafeMode] = useState<SafeModeStatus | null>(null);

  useEffect(() => {
    if (!isTauri) return;
    if (isMainWindow) {
      void import('@tauri-apps/api/core')
        .then(({ invoke }) => invoke<SafeModeStatus>('speak_more_safe_mode_status'))
        .then((status) => {
          if (status?.active) setSafeMode(status);
        })
        .catch(() => {});
    }
    void getStartupSnapshot()
      .then(() => {
        markStartup('backend');
        setReady(true);
      })
      .catch((reason) => {
        const detail = reason instanceof Error ? reason.message : String(reason);
        console.error('[startup] backend contract handshake failed', reason);
        setError(detail);
      });
  }, [isMainWindow]);

  if (safeMode?.active && isMainWindow) {
    return <SafeModeScreen status={safeMode} />;
  }
  if (error) {
    return <CoreStartupScreen error={error} compact={props.isCapsule} />;
  }
  if (!ready) {
    return <CoreStartupScreen compact={props.isCapsule} />;
  }
  return <ReadyApp {...props} />;
}

function ReadyApp({ isCapsule, isCapsuleRail, forcedOs }: AppProps) {
  if (isCapsuleRail) {
    return <CapsuleTranscriptOverlay />;
  }
  if (isCapsule) {
    return <Capsule os={forcedOs} />;
  }

  const os = forcedOs ?? detectOS();
  const [gate, setGate] = useState<Gate>(isTauri ? 'checking' : 'ready');
  const [startupError, setStartupError] = useState<string | null>(null);
  const [initialSettingsNeeded, setInitialSettingsNeeded] = useState(false);
  const [platformCaps, setPlatformCaps] = useState<PlatformCapabilities | null>(null);
  const completeOnboarding = () => {
    setGate('ready');
  };
  useEffect(() => {
    if (!isTauri) return;
    void getStartupSnapshot()
      .then(() => getPlatformCapabilities())
      .then(setPlatformCaps)
      .catch((error) => {
        const detail = error instanceof Error ? error.message : String(error);
        console.error('[startup] backend contract handshake failed', error);
        setStartupError(detail);
        setGate('incompatible');
      });
  }, []);

  useEffect(() => {
    if (!isTauri || !platformCaps) return;
    let cancelled = false;
    requestAnimationFrame(() => {
      if (cancelled) return;
      (async () => {
        // Respect prefs.startMinimized: with silent start, don't force-show the main
        // window from the frontend. Otherwise this useEffect pulls the window that
        // Rust setup() suppressed back out via IPC after webview load — the last
        // remaining #468 repro path on Win11 after the Rust fix (invisible in Rust
        // logs because it goes through plugin-window IPC).
        try {
          const prefs = await getSettings();
          if (prefs.startMinimized) return;
        } catch (err) {
          // Safe default = stay hidden. Rust's get_settings returns UserPreferences
          // (not a Result), so this catch only fires on Tauri IPC infra flakiness
          // (__TAURI_INTERNALS__ not ready early in autostart). The old fall-through
          // to show would still pop the main window with silent start on — the #468
          // repro path.
          //
          // By now the tray is registered by Rust setup() before webview load and is a
          // stable fallback; better to have the user raise the window from the tray
          // than force-show a white/transparent main window mid-flake. First-install
          // "no prefs" doesn't reach here — Rust returns default UserPreferences.
          const detail = err instanceof Error ? err.message : String(err);
          console.warn(
            '[startup] read startMinimized failed; staying hidden to avoid #468:',
            detail,
            err,
          );
          return;
        }
        const { getCurrentWindow } = await import('@tauri-apps/api/window');
        if (cancelled) return;
        const currentWindow = getCurrentWindow();
        if (!(await currentWindow.isVisible())) {
          await currentWindow.show();
        }
      })().catch((error) => console.warn('[startup] show main window failed', error));
    });
    return () => {
      cancelled = true;
    };
  }, [os, platformCaps]);

  useEffect(() => {
    if (!isTauri || !platformCaps) return;
    let cancelled = false;

    void (async () => {
      const [a, m] = await Promise.all([
        checkAccessibilityPermission(),
        checkMicrophonePermission(),
      ]);
      if (cancelled) return;
      const aOk = a === 'granted' || a === 'notApplicable';
      // noDevice (no mic present) isn't a permission issue: don't trap the user on
      // onboarding; let them in and show the clear "no microphone detected" notice on
      // the permissions page. See issue #779.
      const mOk = m === 'granted' || m === 'notApplicable' || m === 'noDevice';
      if (os === 'mac') {
        setInitialSettingsNeeded(!aOk || !mOk);
        setGate(localStorage.getItem('speakMore.setup.v1') ? 'ready' : 'onboarding');
      } else setGate(aOk && mOk ? 'ready' : 'onboarding');
    })().catch((error) => {
      console.warn('[startup] permission gate failed', error);
      if (!cancelled) {
        setGate('ready');
      }
    });

    return () => {
      cancelled = true;
    };
  }, [os, platformCaps]);

  useEffect(() => {
    const reopen = () => setGate('onboarding');
    window.addEventListener('speakmore:setup', reopen);
    return () => window.removeEventListener('speakmore:setup', reopen);
  }, []);

  if (gate === 'checking') {
    return <CoreStartupScreen />;
  }
  if (gate === 'incompatible') {
    return <CoreStartupScreen error={startupError ?? 'Core startup failed'} />;
  }

  return (
    <Suspense fallback={<CoreStartupScreen />}>
      <HotkeySettingsProvider>
        {/* Global download progress overlay: always mounted across main-window pages
            (listens to events itself, decoupled from pages). */}
        <GlobalDownloadProgress />
        {gate === 'onboarding' ? (
          <ProductOnboarding onComplete={completeOnboarding} />
        ) : (
          <FloatingShell os={os} initialSettings={initialSettingsNeeded} />
        )}
        {gate === 'ready' &&
          isTauri &&
          os === 'mac' &&
          platformCaps?.supportsAutoUpdate === true && <AutoUpdateGate />}
      </HotkeySettingsProvider>
    </Suspense>
  );
}
