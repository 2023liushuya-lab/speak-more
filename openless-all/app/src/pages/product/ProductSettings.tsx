import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useHotkeySettings } from '../../state/HotkeySettingsContext';
import { listMicrophoneDevices } from '../../lib/ipc/devices';
import { clearHistory } from '../../lib/ipc/history';
import { setDictationHotkey } from '../../lib/ipc/hotkeys';
import { APP_VERSION_LABEL } from '../../lib/appVersion';
import { isTauriNow } from '../../lib/ipc/shared';
import {
  checkAccessibilityPermission,
  checkMicrophonePermission,
  openSystemSettings,
  requestAccessibilityPermission,
  triggerMicrophonePrompt,
} from '../../lib/ipc/permissions';
import type { MicrophoneDevice, PermissionStatus, ShortcutBinding } from '../../lib/types';
import { ShortcutRecorder } from '../../components/ShortcutRecorder';
import { Icon } from '../../components/Icon';
import { detectOS } from '../../components/WindowChrome';
import { ProductServiceSettings } from './ProductServiceSettings';
import './productSettings.css';

async function autostart(action: 'is_enabled' | 'enable' | 'disable') {
  if (!isTauriNow()) return false;
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<boolean>(`plugin:autostart|${action}`);
}
export interface ProductSettingsProps {
  accountSync?: ReactNode;
  onEditPrompt?: () => void;
  modelBusy?: boolean;
}
export function ProductSettings({
  accountSync,
  onEditPrompt,
  modelBusy = false,
}: ProductSettingsProps) {
  const { prefs, updatePrefs, refresh } = useHotkeySettings();
  const [devices, setDevices] = useState<MicrophoneDevice[]>([]);
  const [message, setMessage] = useState('');
  const [startup, setStartup] = useState<boolean | null>(null);
  const [mic, setMic] = useState<PermissionStatus | null>(null);
  const [accessibility, setAccessibility] = useState<PermissionStatus | null>(null);
  const [pending, setPending] = useState(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    void Promise.allSettled([
      listMicrophoneDevices(),
      autostart('is_enabled'),
      checkMicrophonePermission(),
      checkAccessibilityPermission(),
    ]).then(([ds, start, microphone, ax]) => {
      if (!mounted.current) return;
      if (ds.status === 'fulfilled') setDevices(ds.value);
      else setMessage(`麦克风列表读取失败：${String(ds.reason)}`);
      if (start.status === 'fulfilled') setStartup(start.value);
      else setMessage(`启动项读取失败：${String(start.reason)}`);
      if (microphone.status === 'fulfilled') setMic(microphone.value);
      if (ax.status === 'fulfilled') setAccessibility(ax.value);
    });
    const recheckPermissions = () => {
      void Promise.allSettled([checkMicrophonePermission(), checkAccessibilityPermission()]).then(
        ([microphone, ax]) => {
          if (!mounted.current) return;
          if (microphone.status === 'fulfilled') setMic(microphone.value);
          if (ax.status === 'fulfilled') setAccessibility(ax.value);
        },
      );
    };
    window.addEventListener('focus', recheckPermissions);
    return () => {
      mounted.current = false;
      window.removeEventListener('focus', recheckPermissions);
    };
  }, []);
  const perform = async (action: () => Promise<unknown>, success = '已保存') => {
    setPending(true);
    setMessage('正在保存…');
    try {
      await action();
      if (mounted.current) setMessage(success);
    } catch (e) {
      if (mounted.current) setMessage(`操作失败：${String(e)}`);
    } finally {
      if (mounted.current) setPending(false);
    }
  };
  const change = (
    field: 'audioCueOnRecord' | 'cursorContextEnabled' | 'microphoneDeviceName',
    value: boolean | string,
  ) => void perform(() => updatePrefs((current) => ({ ...current, [field]: value })));
  const shortcut = async (binding: ShortcutBinding) => {
    setMessage('');
    // The dedicated command validates, persists and rebinds the listener.
    // Keep this write scoped to the binding, then reload its saved value.
    await setDictationHotkey(binding);
    await refresh();
    if (mounted.current) setMessage('录音快捷键已保存');
  };
  return (
    <div className="sm-settings-page" data-product-settings="single-page">
      <header>
        <h1>设置</h1>
        <button type="button" onClick={() => window.dispatchEvent(new Event('speakmore:setup'))}>
          重新配置向导
        </button>
      </header>
      <section className="sm-settings-section" aria-labelledby="sm-asr">
        <h2 id="sm-asr">
          <Icon name="mic" size={15} />
          语音识别
        </h2>
        <div className="sm-settings-card">
          <ProductServiceSettings kind="asr" frozen={modelBusy} />
        </div>
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-polish">
        <h2 id="sm-polish">
          <Icon name="sparkle" size={15} />
          文字整理
        </h2>
        <div className="sm-settings-card">
          <ProductServiceSettings kind="llm" frozen={modelBusy} onEditPrompt={onEditPrompt} />
        </div>
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-input">
        <h2 id="sm-input">
          <Icon name="keyboard" size={15} />
          输入偏好
        </h2>
        <div className="sm-settings-card">
          <div className="sm-row" role="group" aria-labelledby="sm-recording-shortcut">
            <div className="sm-row-label">
              <span id="sm-recording-shortcut">录音快捷键</span>
              <small>点击框内改键，按 Esc 取消</small>
            </div>
            <ShortcutRecorder
              value={prefs?.dictationHotkey ?? null}
              onSave={shortcut}
              recordHint="请按下你想使用的按键或组合键…"
              disabled={pending || modelBusy || !prefs}
              sideSpecificModifiers
              allowMouseButtons={detectOS() === 'win'}
            />
          </div>
          <label className="sm-row">
            <span className="sm-row-label">输入麦克风</span>
            <select
              disabled={!prefs || pending}
              value={prefs?.microphoneDeviceName ?? ''}
              onChange={(e) => change('microphoneDeviceName', e.target.value)}
            >
              <option value="">系统默认</option>
              {devices.map((d) => (
                <option key={d.name} value={d.name}>
                  {d.name}
                </option>
              ))}
            </select>
          </label>
          <label className="sm-row">
            <span className="sm-row-label">启动时运行</span>
            <input
              type="checkbox"
              checked={startup ?? false}
              disabled={startup === null || pending || !isTauriNow()}
              onChange={(e) => {
                const value = e.target.checked;
                void perform(async () => {
                  await autostart(value ? 'enable' : 'disable');
                  setStartup(await autostart('is_enabled'));
                });
              }}
            />
          </label>
          <label className="sm-row">
            <span className="sm-row-label">提示声音</span>
            <input
              type="checkbox"
              checked={prefs?.audioCueOnRecord ?? false}
              disabled={!prefs || pending}
              onChange={(e) => change('audioCueOnRecord', e.target.checked)}
            />
          </label>
          <label className="sm-row">
            <span className="sm-row-label">
              <span>读取光标附近文字</span>
              <small>提升整理准确度</small>
            </span>
            <input
              type="checkbox"
              checked={prefs?.cursorContextEnabled ?? false}
              disabled={!prefs || pending}
              onChange={(e) => change('cursorContextEnabled', e.target.checked)}
            />
          </label>
          <label className="sm-row">
            <span className="sm-row-label">
              <span>自动学习改词</span>
              <small>记住手动修正的常用词，可在词典删除</small>
            </span>
            <input
              type="checkbox"
              checked={
                !!prefs?.vocabularyLearningEnabled && !!prefs?.vocabularyLearningSettings?.autoAdd
              }
              disabled={!prefs || pending}
              onChange={(e) => {
                const enabled = e.target.checked;
                void perform(() =>
                  updatePrefs((current) => ({
                    ...current,
                    vocabularyLearningEnabled: enabled,
                    vocabularyLearningSettings: {
                      ...current.vocabularyLearningSettings,
                      autoAdd: enabled,
                    },
                  })),
                );
              }}
            />
          </label>
          <div className="sm-row">
            <span className="sm-row-label">麦克风权限</span>
            {mic === 'granted' ? (
              <button
                type="button"
                className="sm-status-link"
                title="点击打开系统设置"
                disabled={pending}
                onClick={() =>
                  void perform(async () => {
                    await openSystemSettings('microphone');
                    setMic(await checkMicrophonePermission());
                  }, '已刷新权限状态')
                }
              >
                已授权 ✓
              </button>
            ) : (
              <button
                type="button"
                disabled={pending}
                onClick={() =>
                  void perform(async () => {
                    if (mic === 'notDetermined') await triggerMicrophonePrompt();
                    else await openSystemSettings('microphone');
                    setMic(await checkMicrophonePermission());
                  }, '已刷新权限状态')
                }
              >
                {mic === 'notDetermined' ? '授权麦克风' : mic ? '前往授权' : '检查中'}
              </button>
            )}
          </div>
          <div className="sm-row">
            <span className="sm-row-label">辅助功能权限</span>
            {accessibility === 'granted' ? (
              <button
                type="button"
                className="sm-status-link"
                title="点击打开系统设置"
                disabled={pending}
                onClick={() =>
                  void perform(async () => {
                    await openSystemSettings('accessibility');
                    setAccessibility(await checkAccessibilityPermission());
                  }, '已刷新权限状态')
                }
              >
                已授权 ✓
              </button>
            ) : (
              <button
                type="button"
                disabled={pending}
                onClick={() =>
                  void perform(async () => {
                    await requestAccessibilityPermission();
                    await openSystemSettings('accessibility');
                    setAccessibility(await checkAccessibilityPermission());
                  }, '已刷新权限状态')
                }
              >
                {accessibility ? '前往授权' : '检查中'}
              </button>
            )}
          </div>
        </div>
        {message && (
          <p className="sm-status" role="status">
            {message}
          </p>
        )}
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-privacy">
        <h2 id="sm-privacy">
          <Icon name="shield" size={15} />
          隐私与存储
        </h2>
        <div className="sm-settings-card">
          <ProductPrivacy
            prefs={prefs}
            pending={pending}
            perform={perform}
            updatePrefs={updatePrefs}
          />
        </div>
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-account">
        <h2 id="sm-account">
          <Icon name="cloud" size={15} />
          账号与同步
        </h2>
        <div className="sm-settings-card">
          {accountSync ?? <p className="sm-card-note">同步暂不可用。本机语音输入可独立使用。</p>}
        </div>
      </section>
      {isTauriNow() && document.documentElement.dataset.olPlatform === 'mac' && (
        <section className="sm-settings-section" aria-labelledby="sm-updates">
          <h2 id="sm-updates">
            <Icon name="refresh" size={15} />
            软件更新
          </h2>
          <div className="sm-settings-card">
            <label className="sm-row">
              <span className="sm-row-label">自动检查更新</span>
              <input
                type="checkbox"
                checked={prefs?.autoUpdateCheck ?? true}
                disabled={!prefs || pending}
                onChange={(event) => {
                  const checked = event.currentTarget.checked;
                  void perform(() =>
                    updatePrefs((current) => ({ ...current, autoUpdateCheck: checked })),
                  );
                }}
              />
            </label>
            <div className="sm-row">
              <span className="sm-row-label">当前版本 {APP_VERSION_LABEL}</span>
              <button onClick={() => window.dispatchEvent(new Event('speak-more:check-update'))}>
                检查更新
              </button>
            </div>
          </div>
        </section>
      )}
    </div>
  );
}
function ProductPrivacy({
  prefs,
  pending,
  perform,
  updatePrefs,
}: {
  prefs: ReturnType<typeof useHotkeySettings>['prefs'];
  pending: boolean;
  perform: (action: () => Promise<unknown>, success?: string) => Promise<void>;
  updatePrefs: ReturnType<typeof useHotkeySettings>['updatePrefs'];
}) {
  // Root owns the native persisted privacy contract; use the documented field names.
  const extended = prefs as typeof prefs & {
    saveDictationHistory?: boolean;
    diagnosticLogsEnabled?: boolean;
  };
  return (
    <>
      <label className="sm-row">
        <span className="sm-row-label">保存本地历史</span>
        <input
          type="checkbox"
          checked={extended?.saveDictationHistory ?? true}
          disabled={!prefs || pending}
          onChange={(e) => {
            const value = e.target.checked;
            void perform(() =>
              updatePrefs((current) => ({ ...current, saveDictationHistory: value })),
            );
          }}
        />
      </label>
      <label className="sm-row">
        <span className="sm-row-label">
          <span>诊断日志</span>
          <small>仅记录运行状态，不含正文或音频</small>
        </span>
        <input
          type="checkbox"
          checked={extended?.diagnosticLogsEnabled ?? false}
          disabled={!prefs || pending}
          onChange={(e) => {
            const value = e.target.checked;
            void perform(() =>
              updatePrefs((current) => ({ ...current, diagnosticLogsEnabled: value })),
            );
          }}
        />
      </label>
      <div className="sm-row">
        <span className="sm-row-label">
          <span>清空本地历史</span>
          <small>音频仅临时处理；历史与密钥保存在本机</small>
        </span>
        <button
          type="button"
          disabled={pending}
          onClick={() => {
            if (window.confirm('清空本机全部历史文字？此操作无法撤销，不影响词典和 Prompt。'))
              void perform(clearHistory, '本地历史已清空');
          }}
        >
          清空
        </button>
      </div>
    </>
  );
}
