import { invokeOrMock } from './shared';
import type { ShortcutBinding } from '../types';
export interface PrivateSyncSnapshot {
  vocabulary: string[];
  prompt: string;
  inputPreferences: {
    dictationHotkey: ShortcutBinding;
    audioCueOnRecord: boolean;
    cursorContextEnabled: boolean;
  };
}
export interface SyncConflict {
  remoteSha: string;
  local: PrivateSyncSnapshot;
  cloud: PrivateSyncSnapshot;
  fields: string[];
}
export interface SyncResolution {
  remoteSha: string;
  local: PrivateSyncSnapshot;
  choices: Record<string, 'local' | 'cloud'>;
}
export interface PrivateSyncStatus {
  repo: string | null;
  login: string | null;
  unlocked: boolean;
  state: string;
  remoteSha: string | null;
  error: string | null;
  autoEnabled: boolean;
  pending: boolean;
  lastSuccessAt: number | null;
  retryCount: number;
  nextRetryAt: number | null;
  conflict: SyncConflict | null;
  warning: string | null;
}
export interface PrivateSyncResult {
  status: PrivateSyncStatus;
  cloudSnapshot: PrivateSyncSnapshot | null;
  cloudVocabularyCount: number | null;
  applied: boolean;
}
function unavailable(): never {
  throw new Error('请在桌面应用中使用 GitHub 私有仓库同步。');
}
const call = <T>(command: string, args?: Record<string, unknown>) =>
  invokeOrMock<T>(command, args, unavailable);
export const privateSyncStatus = () => call<PrivateSyncStatus>('github_private_sync_status');
export const privateSyncConnect = (repo: string) =>
  call<PrivateSyncStatus>('github_private_sync_connect', { repo });
export const privateSyncUnlock = (password: string) =>
  call<PrivateSyncStatus>('github_private_sync_unlock', { password });
export const privateSyncLock = () => call<PrivateSyncStatus>('github_private_sync_lock');
export const privateSyncDisconnect = () =>
  call<PrivateSyncStatus>('github_private_sync_disconnect');
export const privateSyncDeleteCloud = () =>
  call<PrivateSyncStatus>('github_private_sync_delete_cloud');
export const privateSyncRun = (snapshot: PrivateSyncSnapshot, resolution?: SyncResolution) =>
  call<PrivateSyncResult>('github_private_sync_run', {
    snapshot,
    choice: null,
    resolution: resolution ?? null,
  });
export const privateSyncSetAuto = (enabled: boolean) =>
  call<PrivateSyncStatus>('github_private_sync_set_auto', { enabled });
export const privateSyncAcknowledgeRestore = () =>
  call<PrivateSyncStatus>('github_private_sync_acknowledge_restore');
export const getPrivateSyncSnapshot = () => call<PrivateSyncSnapshot>('get_private_sync_snapshot');
export const applyPrivateSyncSnapshot = (
  snapshot: PrivateSyncSnapshot,
  expected: PrivateSyncSnapshot,
) => call<void>('apply_private_sync_snapshot', { snapshot, expected });
