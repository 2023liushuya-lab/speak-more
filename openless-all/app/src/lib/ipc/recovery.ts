import { invokeOrMock } from './shared';

export type RecoveryKind = 'transcription' | 'polishing' | 'insertion';

/** Recovery eligibility only: no transcript, recorded audio or previous target. */
export interface RecoveryAvailability {
  sourceId: string;
  kind: RecoveryKind;
  expiresInSeconds: number;
  requiresConfirmation: boolean;
}

export interface RecoveryTicket {
  token: string;
  sourceId: string;
  kind: RecoveryKind;
  requiresConfirmation: boolean;
}

export function listRecoveries(): Promise<RecoveryAvailability[]> {
  return invokeOrMock('list_recoveries', undefined, () => []);
}

/** Arms the nonactivating retry capsule. This call never inserts from History. */
export function armRecovery(sourceId: string): Promise<RecoveryTicket> {
  return invokeOrMock('arm_recovery', { sourceId }, () => {
    throw new Error('浏览器预览没有可重试的录音');
  });
}

export function dismissRecovery(token: string): Promise<void> {
  return invokeOrMock('dismiss_recovery', { token }, () => undefined);
}
