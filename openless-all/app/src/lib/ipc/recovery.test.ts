// @ts-nocheck — Node IPC contract test, synthetic IDs only.
import assert from 'node:assert/strict';

const calls: Array<{ command: string; args?: Record<string, unknown> }> = [];
Object.defineProperty(globalThis, 'window', {
  configurable: true,
  value: {
    __TAURI_INTERNALS__: {
      invoke: async (command: string, args?: Record<string, unknown>) => {
        calls.push({ command, args });
        if (command === 'get_startup_snapshot')
          return {
            contractVersion: '2.0.0',
            backend: { running: true },
          };
        if (command === 'list_recoveries')
          return [
            {
              sourceId: 'synthetic-source',
              kind: 'transcription',
              expiresInSeconds: 300,
              requiresConfirmation: false,
            },
          ];
        if (command === 'arm_recovery')
          return {
            token: 'opaque-token',
            sourceId: args?.sourceId,
            kind: 'transcription',
            requiresConfirmation: false,
          };
        return undefined;
      },
    },
  },
});

try {
  const { listRecoveries, armRecovery, dismissRecovery } = await import('./recovery');
  const metadata = await listRecoveries();
  assert.deepEqual(metadata, [
    {
      sourceId: 'synthetic-source',
      kind: 'transcription',
      expiresInSeconds: 300,
      requiresConfirmation: false,
    },
  ]);
  const ticket = await armRecovery(metadata[0].sourceId);
  assert.equal(ticket.token, 'opaque-token');
  assert.equal(ticket.requiresConfirmation, false);
  await dismissRecovery(ticket.token);
  assert.deepEqual(calls, [
    { command: 'get_startup_snapshot', args: {} },
    { command: 'list_recoveries', args: {} },
    { command: 'arm_recovery', args: { sourceId: 'synthetic-source' } },
    { command: 'dismiss_recovery', args: { token: 'opaque-token' } },
  ]);
  assert.ok(
    !calls.some((call) => call.command === 'retry_recovery'),
    'History may arm recovery, never trigger insertion from the foreground app',
  );
} finally {
  Reflect.deleteProperty(globalThis, 'window');
}
console.log('recovery.test.ts passed');
