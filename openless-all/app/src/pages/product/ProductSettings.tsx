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
        <h2 id="sm-asr">语音识别</h2>
        <ProductServiceSettings kind="asr" frozen={modelBusy} />
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-polish">
        <h2 id="sm-polish">文字整理</h2>
        <ProductServiceSettings kind="llm" frozen={modelBusy} onEditPrompt={onEditPrompt} />
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-input">
        <h2 id="sm-input">输入偏好</h2>
        <div className="sm-row" role="group" aria-labelledby="sm-recording-shortcut">
          <span id="sm-recording-shortcut">录音快捷键</span>
          <ShortcutRecorder
            value={prefs?.dictationHotkey ?? null}
            onSave={shortcut}
            recordHint="请按下你想使用的按键或组合键…"
            disabled={pending || modelBusy || !prefs}
            sideSpecificModifiers
            allowMouseButtons={detectOS() === 'win'}
          />
        </div>
        <p className="sm-note">
          点击当前快捷键后，按下你想使用的按键或组合键，支持区分左右修饰键。按 Esc 取消。
          一次按键开始，再按结束；保存后立即生效。系统不支持或存在冲突时会提示原因。
        </p>
        <label className="sm-row">
          输入麦克风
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
          启动时运行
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
          提示声音
          <input
            type="checkbox"
            checked={prefs?.audioCueOnRecord ?? false}
            disabled={!prefs || pending}
            onChange={(e) => change('audioCueOnRecord', e.target.checked)}
          />
        </label>
        <label className="sm-row">
          读取光标附近文字
          <input
            type="checkbox"
            checked={prefs?.cursorContextEnabled ?? false}
            disabled={!prefs || pending}
            onChange={(e) => change('cursorContextEnabled', e.target.checked)}
          />
        </label>
        <p className="sm-note">
          开启后，仅将必要的局部上下文提供给文字整理服务；安全输入框始终排除。
        </p>
        <label className="sm-row">
          自动学习改词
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
        <p className="sm-note">
          成功回填后，短暂观察本次文字的修改；可确认的词语修正自动加入个人词典，可在词典中删除。整句改写、数字变化及检测到敏感标记的内容不自动学习；终端和安全输入框不观察。
        </p>
        <div className="sm-row">
          <span>麦克风权限 · {mic === 'granted' ? '已授权' : (mic ?? '检查中')}</span>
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
            {mic === 'notDetermined' ? '授权麦克风' : '打开系统设置'}
          </button>
        </div>
        <div className="sm-row">
          <span>
            辅助功能权限 · {accessibility === 'granted' ? '已授权' : (accessibility ?? '检查中')}
          </span>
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
            打开系统设置
          </button>
        </div>
        <p className="sm-status" role="status">
          {message}
        </p>
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-account">
        <h2 id="sm-account">账号与同步</h2>
        {accountSync ?? <p>同步暂不可用。本机语音输入可独立使用。</p>}
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-privacy">
        <h2 id="sm-privacy">隐私与存储</h2>
        <ProductPrivacy
          prefs={prefs}
          pending={pending}
          perform={perform}
          updatePrefs={updatePrefs}
        />
        <p className="sm-note">
          原始录音仅在会话期间临时存在，完成或取消后清理；历史、音频、服务 Key
          和模型文件不参与同步。
        </p>
      </section>
      {isTauriNow() && document.documentElement.dataset.olPlatform === 'mac' && (
        <section className="sm-settings-section" aria-labelledby="sm-updates">
          <h2 id="sm-updates">软件更新</h2>
          <div className="sm-row">
            <span>当前版本 {APP_VERSION_LABEL}</span>
            <button onClick={() => window.dispatchEvent(new Event('speak-more:check-update'))}>
              检查更新
            </button>
          </div>
          <label className="sm-row">
            自动检查更新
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
        保存本地历史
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
      <div className="sm-row">
        <span>清空本地历史</span>
        <button
          type="button"
          disabled={pending}
          onClick={() => {
            if (window.confirm('清空本机全部历史文字？此操作无法撤销，不影响词典和 Prompt。'))
              void perform(clearHistory, '本地历史已清空');
          }}
        >
          清空历史
        </button>
      </div>
      <label className="sm-row">
        诊断日志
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
      <p className="sm-note">诊断日志只记录运行状态，不包含正文或音频。</p>
    </>
  );
}
