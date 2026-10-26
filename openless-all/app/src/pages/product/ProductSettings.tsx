import { useEffect, useRef, useState, type ReactNode, type KeyboardEvent } from 'react';
import { useHotkeySettings } from '../../state/HotkeySettingsContext';
import { listMicrophoneDevices } from '../../lib/ipc/devices';
import { clearHistory } from '../../lib/ipc/history';
import { setDictationHotkey, validateShortcutBinding } from '../../lib/ipc/hotkeys';
import { isTauriNow } from '../../lib/ipc/shared';
import {
  checkAccessibilityPermission,
  checkMicrophonePermission,
  openSystemSettings,
  requestAccessibilityPermission,
  triggerMicrophonePrompt,
} from '../../lib/ipc/permissions';
import { useExperimentalAsr } from '../../lib/useExperimentalAsr';
import type { MicrophoneDevice, PermissionStatus, ShortcutBinding } from '../../lib/types';
import { ProductServiceSettings } from './ProductServiceSettings';
import { ProductLocalCli } from './ProductLocalCli';
import './productSettings.css';

async function autostart(action: 'is_enabled' | 'enable' | 'disable') {
  if (!isTauriNow()) return false;
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<boolean>(`plugin:autostart|${action}`);
}
function captureShortcut(event: KeyboardEvent<HTMLInputElement>): ShortcutBinding | null {
  if (['Meta', 'Alt', 'Control', 'Shift'].includes(event.key)) return null;
  return {
    primary:
      event.code === 'Space'
        ? 'Space'
        : event.key.length === 1
          ? event.key.toUpperCase()
          : event.key,
    modifiers: [
      ...(event.metaKey ? ['cmd'] : []),
      ...(event.ctrlKey ? ['ctrl'] : []),
      ...(event.altKey ? ['alt'] : []),
      ...(event.shiftKey ? ['shift'] : []),
    ],
  };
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
  const { prefs, updatePrefs, refresh, capability } = useHotkeySettings();
  const [devices, setDevices] = useState<MicrophoneDevice[]>([]);
  const [message, setMessage] = useState('');
  const [startup, setStartup] = useState<boolean | null>(null);
  const [mic, setMic] = useState<PermissionStatus | null>(null);
  const [accessibility, setAccessibility] = useState<PermissionStatus | null>(null);
  const [capturing, setCapturing] = useState(false);
  const [pending, setPending] = useState(false);
  const model = useExperimentalAsr(true);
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
    await validateShortcutBinding(binding);
    await setDictationHotkey(binding);
    await updatePrefs((current) => ({ ...current, hotkey: { ...current.hotkey, mode: 'toggle' } }));
    await refresh();
    setCapturing(false);
  };
  const sense = model.models.find((s) => s.model === 'sense-voice');
  return (
    <div className="sm-settings-page" data-product-settings="single-page">
      <header>
        <h1>设置</h1>
        <p>按你的习惯，配置语音输入。</p>
      </header>
      <section className="sm-settings-section" aria-labelledby="sm-asr">
        <h2 id="sm-asr">语音识别</h2>
        <ProductServiceSettings kind="asr" frozen={modelBusy} />
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-polish">
        <h2 id="sm-polish">文字整理</h2>
        <ProductServiceSettings
          kind="llm"
          frozen={modelBusy}
          onEditPrompt={onEditPrompt}
          cliSlot={(provider, channelId) => (
            <ProductLocalCli frozen={modelBusy} key={channelId} provider={provider} channelId={channelId} />
          )}
        />
      </section>
      <section className="sm-settings-section" aria-labelledby="sm-input">
        <h2 id="sm-input">输入偏好</h2>
        <label className="sm-row">
          录音快捷键
          <span className="sm-input-controls">
            <select
              aria-label="录音快捷键"
              disabled={pending || !prefs}
              value={
                prefs?.dictationHotkey.primary === 'Fn'
                  ? 'Fn'
                  : prefs?.dictationHotkey.primary === 'RightOption'
                    ? 'RightOption'
                    : 'custom'
              }
              onChange={(e) => {
                if (e.target.value === 'custom') setCapturing(true);
                else void perform(() => shortcut({ primary: e.target.value, modifiers: [] }));
              }}
            >
              <option
                value="Fn"
                disabled={capability ? !capability.availableTriggers.includes('fn') : false}
              >
                Fn
              </option>
              <option value="RightOption">右 Option</option>
              <option value="custom">自定义组合键</option>
            </select>
            <button type="button" disabled={pending} onClick={() => setCapturing(!capturing)}>
              更改
            </button>
          </span>
        </label>
        <p className="sm-note">
          一次按键开始，再按结束。系统或应用冲突时请选择其他组合；快捷键不会覆盖系统设置。
        </p>
        {capturing && (
          <input
            className="sm-shortcut-capture"
            aria-label="按下新的快捷键"
            autoFocus
            readOnly
            placeholder="请按下组合键；Esc 取消"
            onKeyDown={(e) => {
              e.preventDefault();
              if (e.key === 'Escape') {
                setCapturing(false);
                return;
              }
              const binding = captureShortcut(e);
              if (binding) void perform(() => shortcut(binding));
            }}
          />
        )}
        <p className="sm-note">
          当前：{prefs?.dictationHotkey.modifiers.join(' + ')}
          {prefs?.dictationHotkey.modifiers.length ? ' + ' : ''}
          {prefs?.dictationHotkey.primary || '未设置'}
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
        <div className="sm-row">
          <span>
            本地模型 · SenseVoice Small
            <br />
            <small>
              {sense ? `${(sense.downloadedBytes / 1024 / 1024).toFixed(1)} MB` : '正在读取占用'}
              {sense?.channelId === prefs?.activeAsrProvider ? ' · 正在使用' : ''}
            </small>
          </span>
          <button
            type="button"
            disabled={
              !sense ||
              sense.channelId === prefs?.activeAsrProvider ||
              modelBusy ||
              pending ||
              model.pending.includes('sense-voice') ||
              ['downloading', 'preparing', 'removing'].includes(sense.phase)
            }
            onClick={() => {
              if (sense && window.confirm('删除 SenseVoice Small 模型文件？下次使用需要重新下载。'))
                void perform(async () => {
                  if (sense.enabled) await model.toggle('sense-voice', false);
                  await model.remove('sense-voice');
                }, '模型已删除');
            }}
          >
            删除模型
          </button>
        </div>
        <p className="sm-note">
          原始录音仅在会话期间临时存在，完成或取消后清理；历史、音频、服务 Key
          和模型文件不参与同步。
        </p>
      </section>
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
