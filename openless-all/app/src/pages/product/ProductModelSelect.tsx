import { useEffect, useState } from 'react';
import { useExperimentalAsr } from '../../lib/useExperimentalAsr';
import { downloadPercent, type ExperimentalAsrModel } from '../../lib/experimentalAsr';
import { localModelAction } from './productSettingsLogic';

const models: { id: ExperimentalAsrModel; name: string; description: string }[] = [
  {
    id: 'sense-voice',
    name: 'SenseVoice Small',
    description: '推荐 · 中文日常听写与中英混说，模型较小。',
  },
  {
    id: 'text-stream',
    name: 'Qwen3-ASR 0.6B',
    description: '多语言备选 · Apple 芯片 Mac；首次准备还需下载运行环境。',
  },
];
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
  const [selected, setSelected] = useState<ExperimentalAsrModel>(
    () => controller.models.find((m) => m.channelId === activeChannelId)?.model ?? 'sense-voice',
  );
  const activeModel = controller.models.find((m) => m.channelId === activeChannelId)?.model;
  useEffect(() => {
    if (activeModel) setSelected(activeModel);
  }, [activeChannelId, activeModel]);
  const status = controller.models.find((m) => m.model === selected);
  const entry = models.find((m) => m.id === selected)!;
  const action = status ? localModelAction(status) : 'wait';
  const inUse = !!status?.channelId && status.channelId === activeChannelId;
  const [error, setError] = useState('');
  const [using, setUsing] = useState(false);
  const run = async () => {
    if (!status) return;
    setUsing(true);
    setError('');
    try {
      if (action === 'use' && status.channelId) {
        await onUse(status.channelId);
        await controller.acknowledge([status]);
      } else if (action === 'cancel') await controller.toggle(selected, false);
      else if (action === 'download') await controller.toggle(selected, true);
    } catch (e) {
      setError(String(e));
    } finally {
      setUsing(false);
    }
  };
  return (
    <div className="sm-model-select">
      <label className="sm-row">
        识别模型
        <select
          aria-label="本地识别模型"
          value={selected}
          disabled={using}
          onChange={(e) => {
            setSelected(e.target.value as ExperimentalAsrModel);
            setError('');
          }}
        >
          {models.map((model) => {
            const state = controller.models.find((s) => s.model === model.id);
            return (
              <option value={model.id} key={model.id}>
                {model.name}
                {state?.channelId === activeChannelId
                  ? ' · 使用中'
                  : state?.phase === 'ready'
                    ? ' · 已下载'
                    : ' ↓ 可下载'}
              </option>
            );
          })}
        </select>
      </label>
      <p className="sm-note">{entry.description}</p>
      <div className="sm-model-option">
        <span>
          {status?.phase === 'ready'
            ? inUse
              ? '当前识别模型'
              : '已下载，可以使用'
            : status?.phase === 'downloading'
              ? `下载中 · ${downloadPercent(status)}%`
              : status?.phase === 'preparing'
                ? '正在准备运行环境…'
                : status?.phase === 'removing'
                  ? '正在取消…'
                  : status
                    ? `${(status.totalBytes / 1024 / 1024).toFixed(0)} MB · 下载后在本机识别`
                    : '正在读取模型状态…'}
        </span>
        <button
          type="button"
          disabled={
            frozen ||
            using ||
            !status ||
            action === 'wait' ||
            controller.pending.includes(selected) ||
            (!status.available && action === 'download')
          }
          onClick={() => void run()}
        >
          {inUse
            ? '确认使用'
            : action === 'use'
              ? '使用此模型'
              : action === 'cancel'
                ? '取消下载'
                : action === 'download'
                  ? '下载模型 ↓'
                  : '请稍候'}
        </button>
        {status?.phase === 'ready' && !inUse && (
          <button
            type="button"
            disabled={frozen || using}
            onClick={async () => {
              if (!window.confirm(`删除 ${entry.name} 的本地文件？`)) return;
              setUsing(true);
              try {
                await controller.remove(selected);
              } catch (e) {
                setError(String(e));
              } finally {
                setUsing(false);
              }
            }}
          >
            删除
          </button>
        )}
      </div>
      {status?.phase === 'downloading' && (
        <progress aria-label="模型下载进度" max={100} value={downloadPercent(status)} />
      )}
      <p className="sm-note">下载完成后点击“使用此模型”，从下一次录音生效。</p>
      {(error || controller.error || status?.error || status?.unavailableReason) && (
        <p role="alert">
          {error || controller.error || status?.error || status?.unavailableReason}
        </p>
      )}
    </div>
  );
}
