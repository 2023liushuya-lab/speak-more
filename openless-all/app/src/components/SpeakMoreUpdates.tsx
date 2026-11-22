import { useCallback, useEffect, useRef, useState } from 'react';
import { Channel, invoke, Resource } from '@tauri-apps/api/core';
import { getCapsuleSnapshot } from '../lib/ipc/dictation';
import { useHotkeySettings } from '../state/HotkeySettingsContext';
import { Btn } from '../pages/_atoms';
import { Modal } from './ui/Modal';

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
  const pending = useRef(false);
  const visible = useRef(false);
  const alive = useRef(false);
  const offer = useRef<Offer | null>(null);
  const display = useCallback((next: View | null) => {
    if (!alive.current) return;
    visible.current = next !== null;
    setView(next);
  }, []);
  const dismiss = () => {
    if (pending.current) return;
    closeOffer(offer.current);
    offer.current = null;
    display(null);
  };
  const check = useCallback(
    async (manual: boolean) => {
      if (pending.current || visible.current) return;
      pending.current = true;
      try {
        if (manual) display({ kind: 'checking' });
        const next = await invoke<Offer | null>('speak_more_check_update');
        try {
          if (next && !manual && (await blockedReason())) {
            closeOffer(next);
            return;
          }
        } catch (error) {
          closeOffer(next);
          throw error;
        }
        if (!alive.current) {
          closeOffer(next);
          return;
        }
        offer.current = next;
        display(next ? { kind: 'available', offer: next } : manual ? { kind: 'current' } : null);
      } catch (error) {
        if (manual) display({ kind: 'error', message: String(error) });
      } finally {
        pending.current = false;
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
    const tick = () => void check(false);
    const startup = window.setTimeout(tick, 4000);
    const hourly = window.setInterval(tick, 3600000);
    return () => {
      clearTimeout(startup);
      clearInterval(hourly);
    };
  }, [check, prefs?.autoUpdateCheck]);

  const install = async () => {
    if (!offer.current || pending.current) return;
    pending.current = true;
    try {
      const reason = await blockedReason();
      if (reason) throw Error(reason);
      const rid = offer.current.rid;
      const progress = new Channel<number>();
      progress.onmessage = (percent) => display({ kind: 'installing', progress: percent });
      display({ kind: 'installing', progress: 0 });
      await invoke('speak_more_install_update', { rid, progress });
    } catch (error) {
      closeOffer(offer.current);
      display({ kind: 'error', message: String(error) });
    } finally {
      offer.current = null;
      pending.current = false;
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
      </div>
    </Modal>
  );
}
