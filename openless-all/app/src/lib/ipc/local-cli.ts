import { invokeOrMock } from './shared';

export type LocalCliProviderType = 'local-codex' | 'local-claude-code';
export interface LocalCliDetection {
  providerType: LocalCliProviderType;
  installed: boolean;
  loggedIn: boolean;
  version: string | null;
  path: string | null;
  /** Empty means the CLI cannot enumerate models without making a model request. */
  models: string[];
  supported: boolean;
  error: string | null;
  errorCode?:
    | 'cliNotFound'
    | 'cliNotLoggedIn'
    | 'cliUnsupportedVersion'
    | 'cliIsolationUnavailable'
    | 'cliProbeFailed'
    | null;
}

/** Read-only version/login/capability inspection. Does not run an inference request. */
export function detectLocalCliProvider(args: {
  providerType: LocalCliProviderType;
}): Promise<LocalCliDetection> {
  return invokeOrMock('detect_local_cli_provider', args, () => ({
    providerType: args.providerType,
    installed: false,
    loggedIn: false,
    version: null,
    path: null,
    models: [],
    supported: false,
    error: '浏览器预览无法检测本机客户端，请使用桌面应用。',
  }));
}
