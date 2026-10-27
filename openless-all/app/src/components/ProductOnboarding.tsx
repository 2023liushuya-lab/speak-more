import { useEffect, useState } from 'react';
import { ProductServiceSettings } from '../pages/product/ProductServiceSettings';
import { ProductLocalCli } from '../pages/product/ProductLocalCli';
import {
  checkAccessibilityPermission,
  checkMicrophonePermission,
  openSystemSettings,
  requestAccessibilityPermission,
  triggerMicrophonePrompt,
} from '../lib/ipc/permissions';
import { setDictationHotkey } from '../lib/ipc/hotkeys';
import { useHotkeySettings } from '../state/HotkeySettingsContext';
import { isTauriNow } from '../lib/ipc/shared';
import { WindowChrome } from './WindowChrome';
import { MouthMark } from './MouthMark';
import '../pages/product/productSettings.css';
import './ProductOnboarding.css';
export const SETUP_COMPLETE_KEY = 'speakMore.setup.v1';
const steps = ['允许语音输入', '选择语音识别', '连接文字整理', '开始使用'];
export function ProductOnboarding({ onComplete }: { onComplete: () => void }) {
  const [step, setStep] = useState(0);
  const [mic, setMic] = useState(false),
    [ax, setAx] = useState(false);
  const [asrReady, setAsrReady] = useState(false),
    [llmReady, setLlmReady] = useState(false);
  const [message, setMessage] = useState(''),
    [busy, setBusy] = useState(false);
  const { prefs, updatePrefs, refresh, capability } = useHotkeySettings();
  useEffect(() => {
    let active = true;
    const check = async () => {
      try {
        const [m, a] = await Promise.all([
          checkMicrophonePermission(),
          checkAccessibilityPermission(),
        ]);
        if (active) {
          setMic(m === 'granted');
          setAx(a === 'granted');
        }
      } catch {
        if (active) setMessage('权限检查失败，请重试。');
      }
    };
    void check();
    window.addEventListener('focus', check);
    return () => {
      active = false;
      window.removeEventListener('focus', check);
    };
  }, []);
  const permit = async (kind: 'microphone' | 'accessibility') => {
    setBusy(true);
    setMessage('');
    try {
      if (kind === 'microphone') {
        if ((await checkMicrophonePermission()) === 'notDetermined')
          await triggerMicrophonePrompt();
        else await openSystemSettings(kind);
        setMic((await checkMicrophonePermission()) === 'granted');
      } else {
        await requestAccessibilityPermission();
        await openSystemSettings(kind);
        setAx((await checkAccessibilityPermission()) === 'granted');
      }
    } catch (e) {
      setMessage(String(e));
    } finally {
      setBusy(false);
    }
  };
  const finish = (deferred = false) => {
    try {
      localStorage.setItem(SETUP_COMPLETE_KEY, deferred ? 'deferred' : 'complete');
    } catch {
      setMessage('无法保存配置进度，请重试。');
      return;
    }
    onComplete();
  };
  const enabled = step === 0 ? mic && ax : step === 1 ? asrReady : step === 2 ? llmReady : !!prefs;
  return (
    <WindowChrome os="mac" title="Speak More" height="100%">
      <div className="sm-setup">
        <aside className="sm-setup-rail">
          <div className="sm-setup-brand">
            <MouthMark size={30} />
            <strong>Speak More</strong>
          </div>
          <ol>
            {steps.map((title, i) => (
              <li key={title} aria-current={step === i ? 'step' : undefined}>
                <button disabled={i > step} onClick={() => setStep(i)}>
                  <span>{i + 1}</span>
                  {title}
                </button>
              </li>
            ))}
          </ol>
          <button className="sm-setup-later" onClick={() => finish(true)}>
            稍后配置
          </button>
        </aside>
        <main className="sm-setup-main sm-settings-page">
          {!isTauriNow() && (
            <p className="sm-note" role="note">
              浏览器预览：服务与权限为模拟数据。
            </p>
          )}
          <div className="sm-setup-heading">
            <span>开始设置 · {step + 1} / 4</span>
            <h1>{steps[step]}</h1>
            <p>
              {
                [
                  '让声音变成文字，填到你正在使用的输入框。',
                  '选择云服务，或下载一个本地识别模型。',
                  '整理重复与改口，保留你原本的意思。',
                  '按一下开始说，再按一下完成。',
                ][step]
              }
            </p>
          </div>
          <div className="sm-setup-task">
            {step === 0 && (
              <>
                <div className="sm-setup-permission">
                  <div>
                    <strong>麦克风</strong>
                    <p>用来听到你的声音。</p>
                  </div>
                  <button disabled={mic || busy} onClick={() => void permit('microphone')}>
                    {mic ? '已允许 ✓' : '允许麦克风'}
                  </button>
                </div>
                <div className="sm-setup-permission">
                  <div>
                    <strong>辅助功能</strong>
                    <p>用来响应全局快捷键，将文字填入当前应用。</p>
                  </div>
                  <button disabled={ax || busy} onClick={() => void permit('accessibility')}>
                    {ax ? '已允许 ✓' : '前往授权'}
                  </button>
                </div>
              </>
            )}
            {step === 1 && <ProductServiceSettings kind="asr" onReady={setAsrReady} />}
            {step === 2 && (
              <>
                <ProductServiceSettings
                  kind="llm"
                  onReady={setLlmReady}
                  cliSlot={(provider, channelId) => (
                    <ProductLocalCli
                      key={channelId}
                      provider={provider}
                      channelId={channelId}
                      onReady={setLlmReady}
                    />
                  )}
                />
              </>
            )}
            {step === 3 && (
              <>
                <label className="sm-row">
                  录音快捷键
                  <select
                    aria-label="首次配置快捷键"
                    disabled={busy || !prefs}
                    value={prefs?.dictationHotkey.primary ?? 'Fn'}
                    onChange={async (e) => {
                      setBusy(true);
                      try {
                        await setDictationHotkey({ primary: e.target.value, modifiers: [] });
                        await updatePrefs((p) => ({
                          ...p,
                          hotkey: { ...p.hotkey, mode: 'toggle' },
                        }));
                        await refresh();
                      } catch (e) {
                        setMessage(String(e));
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    <option
                      value="Fn"
                      disabled={capability ? !capability.availableTriggers.includes('fn') : false}
                    >
                      Fn
                    </option>
                    <option value="RightOption">右 Option</option>
                    {prefs && !['Fn', 'RightOption'].includes(prefs.dictationHotkey.primary) && (
                      <option value={prefs.dictationHotkey.primary}>
                        {prefs.dictationHotkey.primary}
                      </option>
                    )}
                  </select>
                </label>
                <div className="sm-setup-try">
                  <strong>现在可以试一句</strong>
                  <p>打开文本编辑，点空白输入框，再按快捷键说：</p>
                  <blockquote>先跑完单元测试，然后再合并到 main。</blockquote>
                  <p>再按一次快捷键，等待文字出现。</p>
                </div>
              </>
            )}
          </div>
          {message && <p role="alert">{message}</p>}
          <footer className="sm-setup-footer">
            <button disabled={step === 0 || busy} onClick={() => setStep(step - 1)}>
              上一步
            </button>
            <button
              className="sm-setup-next"
              disabled={!enabled || busy}
              onClick={() => (step === 3 ? finish() : setStep(step + 1))}
            >
              {step === 3 ? '进入 Speak More' : '继续'}
            </button>
          </footer>
        </main>
      </div>
    </WindowChrome>
  );
}
