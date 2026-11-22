import { useEffect, useRef, useState } from 'react';
import {
  getPrivateSyncSnapshot,
  privateSyncConnect,
  privateSyncDeleteCloud,
  privateSyncDisconnect,
  privateSyncLock,
  privateSyncRun,
  privateSyncSetAuto,
  privateSyncStatus,
  privateSyncUnlock,
  type PrivateSyncStatus,
  type PrivateSyncSnapshot,
  type SyncResolution,
} from '../../lib/ipc/github-private-sync';
import { isTauriNow } from '../../lib/ipc/shared';
import { formatComboLabel } from '../../lib/hotkey';
const stateLabel: Record<string, string> = {
  disconnected: '未连接',
  locked: '已连接 · 待解锁',
  ready: '已解锁 · 自动同步关闭',
  pending: '有待同步修改',
  synced: '同步正常',
  conflict: '有冲突，自动同步已暂停',
  restore_pending: '云端偏好尚未应用到本机',
  error: '同步失败，本机内容保留',
  outcome_unknown: '云端写入结果未知，将先读取核对',
  deleted: '云端当前同步文件已删除，自动上传已停止',
};
const fieldLabel: Record<string, string> = {
  prompt: '整理 Prompt',
  dictationHotkey: '录音快捷键',
  audioCueOnRecord: '提示声音',
  cursorContextEnabled: '局部上下文',
};
function valueOf(snapshot: PrivateSyncSnapshot, field: string): string {
  switch (field) {
    case 'prompt':
      return snapshot.prompt;
    case 'dictationHotkey':
      return formatComboLabel(snapshot.inputPreferences.dictationHotkey) || '未设置';
    case 'audioCueOnRecord':
      return snapshot.inputPreferences.audioCueOnRecord ? '开启' : '关闭';
    case 'cursorContextEnabled':
      return snapshot.inputPreferences.cursorContextEnabled ? '开启' : '关闭';
    default:
      return '';
  }
}
export function GitHubSync() {
  const [status, setStatus] = useState<PrivateSyncStatus | null>(null);
  const [repo, setRepo] = useState('');
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [message, setMessage] = useState('');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [local, setLocal] = useState<PrivateSyncSnapshot | null>(null);
  const [choices, setChoices] = useState<Record<string, 'local' | 'cloud'>>({});
  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    void privateSyncStatus()
      .then((value) => {
        if (!disposed) setStatus(value);
      })
      .catch((error) => {
        if (!disposed) setMessage(String(error));
      });
    void getPrivateSyncSnapshot()
      .then((value) => {
        if (!disposed) setLocal(value);
      })
      .catch(() => {});
    if (isTauriNow())
      void import('@tauri-apps/api/event')
        .then(async ({ listen }) => {
          const stop = await listen<PrivateSyncStatus>('private-sync:status', ({ payload }) => {
            if (!disposed) {
              setStatus(payload);
              setMessage('');
            }
          });
          if (disposed) stop();
          else off = stop;
        })
        .catch(() => {});
    return () => {
      disposed = true;
      off?.();
    };
  }, []);
  useEffect(() => setChoices({}), [status?.conflict?.remoteSha, status?.conflict?.local.prompt]);
  const action = async (work: () => Promise<PrivateSyncStatus>, success = '') => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setMessage('');
    try {
      setStatus(await work());
      setMessage(success);
    } catch (error) {
      setMessage(String(error));
      try {
        setStatus(await privateSyncStatus());
      } catch {
        /* A busy worker will publish its settled status. */
      }
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };
  const sync = async (resolution?: SyncResolution) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setMessage('');
    try {
      const snapshot = await getPrivateSyncSnapshot();
      setLocal(snapshot);
      const result = await privateSyncRun(snapshot, resolution);
      setStatus(result.status);
      if (result.status.state === 'synced')
        setMessage(result.applied ? '已合并并应用云端偏好。' : '本次同步成功。');
    } catch (error) {
      setMessage(String(error));
      try {
        setStatus(await privateSyncStatus());
      } catch {}
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };
  const conflict = status?.conflict;
  return (
    <div className="sm-github-sync">
      <p>
        仅加密同步个人词典、整理 Prompt 和输入偏好。历史、音频、API Key、模型和设备权限不会上传。
      </p>
      <p className="sm-note">
        使用已登录的官方 GitHub
        CLI（gh），连接本人名下的专用私有仓库。加密密码只在本次应用会话内保留，锁定或退出后需要重新解锁。
      </p>
      <label className="sm-row">
        私有仓库
        <input
          value={status?.repo ?? repo}
          disabled={busy || !!status?.repo}
          placeholder="你的用户名/speak-more-sync"
          onChange={(event) => setRepo(event.target.value)}
        />
      </label>
      {!status?.repo && (
        <button
          type="button"
          disabled={busy || !repo.trim()}
          onClick={() => void action(() => privateSyncConnect(repo.trim()))}
        >
          连接私有仓库
        </button>
      )}
      <p role="status">
        {busy
          ? '正在处理…'
          : status
            ? (stateLabel[status.state] ?? status.state)
            : '尚未读取同步状态'}
        {status?.login ? ` · ${status.unlocked ? '账号' : '上次连接'} ${status.login}` : ''}
      </p>
      {status?.repo && !status.unlocked && (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            const secret = password;
            setPassword('');
            void action(() => privateSyncUnlock(secret));
          }}
        >
          <label className="sm-row">
            加密密码
            <input
              type="password"
              autoComplete="off"
              value={password}
              disabled={busy}
              onChange={(event) => setPassword(event.target.value)}
            />
          </label>
          <p className="sm-note">
            首次设置使用12–128个字符，并含大小写字母和数字。忘记密码时可继续本地使用；云端旧数据不会被覆盖。
          </p>
          <button type="submit" disabled={busy || !password}>
            解锁 / 首次设置密码
          </button>
        </form>
      )}
      {status?.repo && (
        <>
          <label className="sm-row">
            自动同步
            <input
              type="checkbox"
              checked={status.autoEnabled}
              disabled={busy || !status.unlocked || !status.remoteSha || status.state === 'deleted'}
              onChange={(event) => void action(() => privateSyncSetAuto(event.target.checked))}
            />
          </label>
          <p className="sm-note">
            默认关闭。先比较并完成一次手动同步，再主动开启；之后本机修改会自动同步，云端变更也会定期检查。冲突不会自动覆盖。
          </p>
          {status.lastSuccessAt && (
            <p className="sm-note">
              上次成功：{new Date(status.lastSuccessAt * 1000).toLocaleString()}
            </p>
          )}
          {status.nextRetryAt && (
            <p className="sm-note">
              第 {status.retryCount} 次失败，将于{' '}
              {new Date(status.nextRetryAt * 1000).toLocaleTimeString()} 重试。
            </p>
          )}
          {status.retryCount > 5 && !status.nextRetryAt && (
            <p role="alert">自动重试已暂停。网络恢复后可手动重试，本机修改仍保留。</p>
          )}
        </>
      )}
      {status?.unlocked && (
        <>
          {local && (
            <p className="sm-note">
              本机有 {local.vocabulary.length} 个词条，Prompt 共 {Array.from(local.prompt).length}{' '}
              字。首次同步请先确认这个范围；不会上传其他资料。
            </p>
          )}
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            <button
              type="button"
              disabled={busy || status.state === 'deleted'}
              onClick={() => void sync()}
            >
              比较并同步 / 重试
            </button>
            <button type="button" disabled={busy} onClick={() => void action(privateSyncLock)}>
              锁定
            </button>
          </div>
          {conflict && (
            <section
              aria-label="同步冲突"
              style={{
                marginTop: 16,
                padding: 16,
                border: '1px solid var(--ol-line)',
                borderRadius: 8,
              }}
            >
              <h3 style={{ margin: '0 0 8px' }}>逐项选择冲突版本</h3>
              <p>两边原文都保留。词典的新增与删除会自动合并，已删除词条不会被旧设备重新加入。</p>
              <p className="sm-note">
                本机 {conflict.local.vocabulary.length} 个词条 · 云端{' '}
                {conflict.cloud.vocabulary.length} 个词条
              </p>
              {conflict.fields.map((field) => (
                <fieldset
                  key={field}
                  style={{ margin: '12px 0', border: '1px solid var(--ol-line)', borderRadius: 8 }}
                >
                  <legend>{fieldLabel[field] ?? field}</legend>
                  <div
                    style={{
                      display: 'grid',
                      gridTemplateColumns: 'repeat(auto-fit,minmax(220px,1fr))',
                      gap: 12,
                    }}
                  >
                    {(['local', 'cloud'] as const).map((side) => (
                      <label key={side}>
                        <span>
                          <input
                            type="radio"
                            name={`sync-choice-${field}`}
                            checked={choices[field] === side}
                            onChange={() =>
                              setChoices((previous) => ({ ...previous, [field]: side }))
                            }
                            disabled={busy}
                          />
                          使用{side === 'local' ? '本机' : '云端'}
                        </span>
                        <pre
                          style={{
                            whiteSpace: 'pre-wrap',
                            overflowWrap: 'anywhere',
                            maxHeight: 240,
                            overflow: 'auto',
                            font: 'inherit',
                            fontSize: 13,
                            padding: 10,
                            background: 'var(--ol-surface-2)',
                          }}
                        >
                          {valueOf(side === 'local' ? conflict.local : conflict.cloud, field)}
                        </pre>
                      </label>
                    ))}
                  </div>
                </fieldset>
              ))}
              <button
                type="button"
                disabled={busy || conflict.fields.some((field) => !choices[field])}
                onClick={() =>
                  void sync({ remoteSha: conflict.remoteSha, local: conflict.local, choices })
                }
              >
                应用所选版本并同步
              </button>
              <p className="sm-note">
                也可稍后处理，继续在本机使用。若选择期间任何一边再次修改，会重新比较，不会沿用旧选择覆盖新内容。
              </p>
            </section>
          )}
          <button
            type="button"
            disabled={busy}
            onClick={() => setConfirmDelete(true)}
            style={{ marginTop: 12 }}
          >
            删除云端同步文件
          </button>
          {confirmDelete && (
            <div role="alert">
              <p>
                先停止自动上传，再删除当前云端同步文件；本机词典、Prompt 和输入偏好保留。Git
                提交历史可能保留旧密文，清除历史需到 GitHub 管理仓库。
              </p>
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  setConfirmDelete(false);
                  void action(privateSyncDeleteCloud, '已删除当前云端同步文件，自动上传已停止。');
                }}
              >
                确认删除当前文件
              </button>
              <button type="button" disabled={busy} onClick={() => setConfirmDelete(false)}>
                取消
              </button>
            </div>
          )}
        </>
      )}
      {(status?.repo || (!status && message)) && (
        <button
          type="button"
          disabled={busy}
          onClick={() => {
            setPassword('');
            void action(
              privateSyncDisconnect,
              '已退出应用同步；本机工作内容保留，GitHub CLI 登录由官方客户端管理。',
            );
          }}
        >
          退出同步 / 重置连接
        </button>
      )}
      {status?.warning && <p role="alert">{status.warning}</p>}
      <p role="status">{message || status?.error}</p>
    </div>
  );
}
