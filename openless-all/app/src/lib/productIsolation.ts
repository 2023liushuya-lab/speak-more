// Acceptance builds cannot use upstream update/account/sync services.
// Native IPC enforces the same restriction independently of these UI guards.
export const ISOLATED_ACCEPTANCE_BUILD = true;
export const UPDATES_UNAVAILABLE = 'Voice Input Dev：更新暂不可用，尚未配置独立更新源。';
export const CLOUD_SYNC_UNAVAILABLE = 'Voice Input Dev：云同步暂不可用，尚未接入三文档同步结构。';
