import { useCallback, useEffect, useRef, useState } from 'react';
import { Channel, invoke, Resource } from '@tauri-apps/api/core';
import { getCapsuleSnapshot } from '../lib/ipc/dictation';
import { openExternal } from '../lib/ipc/utils';
import { useHotkeySettings } from '../state/HotkeySettingsContext';
import { Btn } from '../pages/_atoms';
import { Modal } from './ui/Modal';
import { SPEAK_MORE_RELEASES_URL } from './SafeModeScreen';

type Offer = { rid: number; version: string; notes?: string };
type View =
  | { kind: 'checking' | 'current' }
  | { kind: 'available'; offer: Offer }
  | { kind: 'installing'; progress: number }
  | { kind: 'error'; message: string };

function closeOffer(offer: Offer | null) {
  if (offer) void new Resource(offer.rid).close().catch(() => {});
}

async function blockedReason() {
  if (document.querySelector('[data-update-blocked="true"]')) return '请先保存整理规则，再更新。';
  const capsule = await getCapsuleSnapshot();
  if (
    capsule &&
    (capsule.committing || ['recording', 'transcribing', 'polishing'].includes(capsule.state))
  )
    return '请在本次语音输入结束后更新。';
  return null;
}

export default function SpeakMoreUpdates() {
  const { prefs } = useHotkeySettings();
  const [view, setView] = useState<View | null>(null);
  const pending = useRef<{ manual: boolean } | 'installing' | null>(null);
  const visible = useRef<View['kind'] | null>(null);
  const retryTimer = useRef<number | undefined>(undefined);
  const alive = useRef(false);
  const offer = useRef<Offer | null>(null);
  const display = useCallback((next: View | null) => {
    if (!alive.current) return;
    visible.current = next?.kind ?? null;
    setView(next);
  }, []);
  const dismiss = () => {
    if (pending.current) return;
    closeOffer(offer.current);
    offer.current = null;
    display(null);
  };
  const check = useCallback(
    async (manual: boolean, signal?: AbortSignal) => {
      if (pending.current) {
        if (manual && pending.current !== 'installing' && !pending.current.manual) {
          pending.current.manual = true;
          display({ kind: 'checking' });
        }
        return;
      }
      if (visible.current && !(manual && visible.current === 'error')) return;
      window.clearTimeout(retryTimer.current);
      const request = { manual };
      pending.current = request;
      let next: Offer | null = null;
      try {
        if (manual) display({ kind: 'checking' });
        next = await invoke<Offer | null>('speak_more_check_update');
        const blocked = next && !request.manual && (await blockedReason());
        if (!alive.current || (!request.manual && signal?.aborted)) return;
        // A manual check can take over while the capsule status is being fetched.
        if (blocked && !request.manual) return 'blocked';
        offer.current = next;
        display(
          next ? { kind: 'available', offer: next } : request.manual ? { kind: 'current' } : null,
        );
        next = null;
      } catch (error) {
        if (request.manual) display({ kind: 'error', message: String(error) });
      } finally {
        closeOffer(next);
        pending.current = null;
      }
    },
    [display],
  );
  useEffect(() => {
    alive.current = true;
    const manual = () => void check(true);
    window.addEventListener('speak-more:check-update', manual);
    return () => {
      alive.current = false;
      window.removeEventListener('speak-more:check-update', manual);
      closeOffer(offer.current);
      offer.current = null;
    };
  }, [check]);
  useEffect(() => {
    if (!prefs?.autoUpdateCheck) return;
    const controller = new AbortController();
    const tick = async () => {
      if ((await check(false, controller.signal)) === 'blocked' && !controller.signal.aborted) {
        retryTimer.current = window.setTimeout(() => void check(false, controller.signal), 60_000);
      }
    };
    const startup = window.setTimeout(tick, 4000);
    const interval = window.setInterval(tick, 1_800_000);
    return () => {
      controller.abort();
      window.clearTimeout(retryTimer.current);
      clearTimeout(startup);
      clearInterval(interval);
    };
  }, [check, prefs?.autoUpdateCheck]);

  const install = async () => {
    if (!offer.current || pending.current) return;
    pending.current = 'installing';
    try {
      const reason = await blockedReason();
      if (reason) throw Error(reason);
      const rid = offer.current.rid;
      const progress = new Channel<number>();
      progress.onmessage = (percent) => {
        if (pending.current === 'installing') display({ kind: 'installing', progress: percent });
      };
      display({ kind: 'installing', progress: 0 });
      await invoke('speak_more_install_update', { rid, progress });
    } catch (error) {
      closeOffer(offer.current);
      display({ kind: 'error', message: String(error) });
    } finally {
      offer.current = null;
      pending.current = null;
    }
  };

  if (!view) return null;
  const titles = {
    checking: '正在检查更新',
    current: '已是最新版本',
    available: '发现新版本',
    installing: '正在更新',
    error: '更新未完成',
  };
  return (
    <Modal onClose={dismiss} width="min(420px, 100%)" labelledBy="sm-update-title">
      <h2 id="sm-update-title">{titles[view.kind]}</h2>
      {view.kind === 'available' && (
        <>
          <p>Speak More {view.offer.version}</p>
          <p style={{ whiteSpace: 'pre-wrap', maxHeight: '40vh', overflow: 'auto' }}>
            {view.offer.notes}
          </p>
        </>
      )}
      {view.kind === 'installing' && (
        <p role="status">
          {view.progress < 100 ? '正在下载更新包' : '正在校验并安装'}
          {view.progress > 0 && view.progress < 100 ? ' · ' + view.progress + '%' : ''}
          ，安装完成后会重新启动。
        </p>
      )}
      {view.kind === 'error' && <p role="alert">{view.message}</p>}
      <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
        {view.kind === 'available' && (
          <>
            <Btn onClick={dismiss}>稍后</Btn>
            <Btn variant="primary" onClick={() => void install()}>
              更新并重启
            </Btn>
          </>
        )}
        {(view.kind === 'current' || view.kind === 'error') && <Btn onClick={dismiss}>关闭</Btn>}
        {view.kind === 'error' && (
          <>
            <Btn onClick={() => void openExternal(SPEAK_MORE_RELEASES_URL)}>手动下载</Btn>
            <Btn variant="primary" onClick={() => void check(true)}>
              重试
            </Btn>
          </>
        )}
      </div>
    </Modal>
  );
}
