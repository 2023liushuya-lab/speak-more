import type { DictationSession } from '../types';
import { invokeOrMock } from './shared';
/** Process memory only; Core returns the last successful result and pending copy results. */
export function listTemporaryResults(): Promise<DictationSession[]> {
  return invokeOrMock('list_temporary_results', undefined, () => []);
}
export function dismissTemporaryResult(id: string): Promise<void> {
  return invokeOrMock('dismiss_temporary_result', { id }, () => undefined);
}
