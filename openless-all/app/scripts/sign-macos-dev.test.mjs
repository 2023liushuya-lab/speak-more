import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, symlinkSync, realpathSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { signDevApp } from './sign-macos-dev.mjs';
const root = mkdtempSync(join(tmpdir(), 'voice-input-sign-'));
const app = join(root, 'Voice Input Dev.app');
mkdirSync(join(app, 'Contents'), { recursive: true });
const helper = join(realpathSync(app), 'Contents/MacOS/openless-native-capsule');
mkdirSync(join(app, 'Contents/MacOS'), { recursive: true });
writeFileSync(helper, 'isolated helper fixture');
try {
  const calls = [];
  const spawn = (command, args) => {
    calls.push({ command, args });
    return {
      status: 0,
      stdout: command.endsWith('PlistBuddy') ? 'com.liushuya.voiceinput.dev\n' : '',
      stderr: '',
    };
  };
  const result = signDevApp(app, { platform: 'darwin', spawn });
  assert.equal(result.bundleId, 'com.liushuya.voiceinput.dev');
  const helperSign = calls.find(c => c.command.endsWith('/codesign') && c.args.includes('--sign') && c.args.at(-1) === helper);
  assert.ok(helperSign, 'the native helper must be signed before sealing the app');
  assert.equal(helperSign.args[helperSign.args.indexOf('--identifier') + 1], 'com.liushuya.voiceinput.dev.capsule');
  const parentSign = calls.find(c => c.command.endsWith('/codesign') && c.args.includes('--sign') && c.args.at(-1) === result.app);
  assert.ok(!parentSign.args.includes('--identifier'), 'deep signing must not replace nested helper identity with the parent identity');
  assert.ok(
    calls.some(
      (c) => c.command === '/usr/bin/codesign' && c.args.includes('--sign') && c.args.includes('-'),
    ),
  );
  assert.ok(
    calls.some(
      (c) =>
        c.command === '/usr/bin/codesign' &&
        c.args.includes('--verify') &&
        c.args.includes('--strict'),
    ),
  );
  let signed = false;
  assert.throws(
    () =>
      signDevApp(app, {
        platform: 'darwin',
        spawn: (command) => {
          if (command === '/usr/bin/codesign') signed = true;
          return { status: 0, stdout: 'com.openless.app', stderr: '' };
        },
      }),
    /Refusing/,
  );
  assert.equal(signed, false);
  assert.throws(() => signDevApp(app, { platform: 'linux', spawn }), /macOS/);
  assert.throws(
    () =>
      signDevApp(app, {
        platform: 'darwin',
        spawn: (command, args) =>
          command.endsWith('PlistBuddy')
            ? spawn(command, args)
            : { status: 1, stdout: '', stderr: 'verification failed' },
      }),
    /verification failed/,
  );
  let verifyReached = false;
  assert.throws(
    () =>
      signDevApp(app, {
        platform: 'darwin',
        spawn: (command, args) => {
          if (args.includes('--verify')) {
            verifyReached = true;
            return { status: 1, stdout: '', stderr: 'strict verify failed' };
          }
          return spawn(command, args);
        },
      }),
    /strict verify failed/,
  );
  assert.equal(verifyReached, true);
  rmSync(helper);
  const outside = join(root, 'outside-helper');
  writeFileSync(outside, 'must not sign outside bundle');
  symlinkSync(outside, helper);
  let signedOutside = false;
  assert.throws(() => signDevApp(app, { platform:'darwin', spawn:(command,args) => {
    if (command.endsWith('/codesign')) signedOutside = true;
    return spawn(command,args);
  }}), /symlink/);
  assert.equal(signedOutside, false);
  console.log('macOS dev signing tests passed');
} finally {
  rmSync(root, { recursive: true, force: true });
}
