import { useState } from 'react';
import { useExperimentalAsr } from '../../lib/useExperimentalAsr';
import { downloadPercent } from '../../lib/experimentalAsr';
import { localModelAction } from './productSettingsLogic';
import senseVoicePackage from '../../assets/sensevoice-model.json';
export function ProductModelSelect({
  activeChannelId,
  frozen = false,
  onUse,
}: {
  activeChannelId: string;
  frozen?: boolean;
  onUse: (id: string) => Promise<void>;
}) {
  const controller = useExperimentalAsr(true);
  const status = controller.models.find((model) => model.model === 'sense-voice');
  const [error, setError] = useState('');
  const [using, setUsing] = useState(false);
  const action = status ? localModelAction(status) : 'wait';
  const selected = !!status?.channelId && status.channelId === activeChannelId;
  const run = async () => {
    if (!status) return;
    setError('');
    try {
      if (action === 'use' && status.channelId) {
        setUsing(true);
        await onUse(status.channelId);
        await controller.acknowledge([status]);
      } else if (action === 'cancel') await controller.toggle('sense-voice', false);
      else if (action === 'download') await controller.toggle('sense-voice', true);
    } catch (e) {
      setError(String(e));
    } finally {
      setUsing(false);
    }
  };
  return (
    <details className="sm-model-select" open>
      <summary>模型 · SenseVoice Small {selected ? '✓' : ''}</summary>
      <div className="sm-model-option">
        <div>
          <strong>SenseVoice Small</strong>
          <p>
            {status?.phase === 'ready'
              ? '本地 · 校验完成'
              : status?.phase === 'downloading'
                ? `正在下载 · ${downloadPercent(status)}%`
                : status?.phase === 'preparing'
                  ? '正在校验，请稍候'
                  : status?.phase === 'removing'
                    ? '正在取消…'
                    : `${status ? (status.totalBytes / 1024 / 1024).toFixed(1) + ' MB' : '正在读取大小'} · 下载后在本机识别`}
          </p>
        </div>
        <button
          type="button"
          disabled={
            (frozen && action !== 'download') ||
            !status ||
            action === 'wait' ||
            using ||
            controller.pending.includes('sense-voice') ||
            (!status.available && action === 'download')
          }
          onClick={() => void run()}
        >
          {selected
            ? '使用中'
            : action === 'use'
              ? '使用'
              : action === 'cancel'
                ? '取消'
                : action === 'download'
                  ? status?.phase === 'failed'
                    ? '重新下载 ↓'
                    : '下载 ↓'
                  : '请稍候'}
        </button>
      </div>
      {status?.phase === 'downloading' && (
        <progress aria-label="SenseVoice 下载进度" max={100} value={downloadPercent(status)} />
      )}
      <p className="sm-note">
        来源：{senseVoicePackage.source}
        <br />
        版本：{senseVoicePackage.version}
      </p>
      <p className="sm-note">下载完成后需主动选择使用，从下一次录音生效。</p>
      {(error || controller.error || status?.error || status?.unavailableReason) && (
        <p role="alert">
          {error || controller.error || status?.error || status?.unavailableReason}
        </p>
      )}
    </details>
  );
}
