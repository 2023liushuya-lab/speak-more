import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, mkdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { runCli, signLocalApp, verifyCompatibleApps } from './sign-macos-local.mjs';

const APP_ID = 'com.liushuya.voiceinput.dev';
const HELPER_ID = `${APP_ID}.capsule`;
const CERTIFICATE = Buffer.from('a public certificate fixture, never a private key');
const IDENTITY = createHash('sha1').update(CERTIFICATE).digest('hex').toUpperCase();

function fixture(t, name = 'Speak More.app') {
  const root = mkdtempSync(join(tmpdir(), 'speak-more-local-sign-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const app = join(root, name);
  mkdirSync(join(app, 'Contents/MacOS'), { recursive: true });
  writeFileSync(join(app, 'Contents/Info.plist'), 'fixture info');
  writeFileSync(join(app, 'Contents/MacOS/openless'), 'fixture main executable');
  writeFileSync(join(app, 'Contents/MacOS/openless-native-capsule'), 'fixture helper');
  return realpathSync(app);
}

function signingSystem() {
  const calls = [];
  const signed = new Set();
  const requirements = new Map();
  const codeHashes = new Map();
  const spawn = (command, args) => {
    calls.push({ command, args });
    if (command === '/usr/libexec/PlistBuddy')
      return { status: 0, stdout: `${APP_ID}\n`, stderr: '' };
    assert.equal(
      command,
      '/usr/bin/codesign',
      'only signature commands and bundle identity reads are allowed',
    );
    const target = args.at(-1);
    const id = target.endsWith('/openless-native-capsule') ? HELPER_ID : APP_ID;
    if (args.includes('--sign')) signed.add(target);
    const extraction = args.find((value) => value.startsWith('--extract-certificates='));
    if (extraction) {
      writeFileSync(`${extraction.slice('--extract-certificates='.length)}0`, CERTIFICATE);
    }
    if (args.includes('--verbose=4')) {
      return {
        status: 0,
        stdout: '',
        stderr: `Identifier=${id}\nSignature=${signed.has(target) ? 'CMS' : 'adhoc'}\nCDHash=${codeHashes.get(target) ?? 'B'.repeat(40)}\n`,
      };
    }
    if (args.includes('-r-')) {
      return {
        status: 0,
        stdout: '',
        stderr: `Executable=${target}\ndesignated => ${requirements.get(target) ?? `identifier "${id}" and anchor = H"${IDENTITY}"`}\n`,
      };
    }
    return { status: 0, stdout: '', stderr: '' };
  };
  return { calls, signed, requirements, codeHashes, spawn };
}

test('signing requires an explicit certificate fingerprint before any command', () => {
  for (const identity of [
    undefined,
    '',
    '-',
    'Developer ID Application: someone',
    'A'.repeat(39),
    'G'.repeat(40),
  ]) {
    assert.throws(
      () =>
        signLocalApp('/unused.app', {
          identity,
          platform: 'darwin',
          spawn: () => assert.fail('must reject before consulting the system'),
        }),
      /40 hexadecimal/,
    );
  }
});

test('checks both DR directions for both signed code items without writing signatures', (t) => {
  const older = fixture(t, 'Older.app');
  const newer = fixture(t, 'Newer.app');
  const system = signingSystem();
  system.codeHashes.set(older, '1'.repeat(40));
  system.codeHashes.set(newer, '2'.repeat(40));
  for (const app of [older, newer]) {
    system.signed.add(app);
    system.signed.add(join(app, 'Contents/MacOS/openless-native-capsule'));
  }
  for (const [app, suffix] of [
    [older, ''],
    [newer, ' /* equivalent newer formatting */'],
  ]) {
    system.requirements.set(app, `identifier "${APP_ID}" and anchor = H"${IDENTITY}"${suffix}`);
    system.requirements.set(
      join(app, 'Contents/MacOS/openless-native-capsule'),
      `identifier "${HELPER_ID}" and anchor = H"${IDENTITY}"${suffix}`,
    );
  }
  const result = verifyCompatibleApps(older, newer, {
    identity: IDENTITY,
    platform: 'darwin',
    spawn: system.spawn,
  });
  assert.equal(result.compatible, true);
  assert.equal(result.older, older);
  assert.equal(result.newer, newer);
  assert.equal(system.calls.filter(({ args }) => args.includes('--sign')).length, 0);
  for (const app of [older, newer]) {
    for (const target of [app, join(app, 'Contents/MacOS/openless-native-capsule')]) {
      assert.equal(
        system.calls.filter(({ args }) => args.includes('-R') && args.at(-1) === target).length,
        2,
        'checks own DR plus the other build’s DR',
      );
    }
  }
  for (const field of ['', '/Contents/MacOS/openless-native-capsule']) {
    for (const [source, target] of [
      [older, newer],
      [newer, older],
    ]) {
      assert.ok(
        system.calls.some(
          ({ args }) =>
            args.includes('-R') &&
            args[args.indexOf('-R') + 1] === `=${system.requirements.get(`${source}${field}`)}` &&
            args.at(-1) === `${target}${field}`,
        ),
      );
    }
  }
});

test('rejects wrong bundle or helper identity before any signature write', (t) => {
  const app = fixture(t);
  for (const wrong of ['bundle', 'helper']) {
    const system = signingSystem();
    const spawn = (command, args, options) => {
      if (wrong === 'bundle' && command.endsWith('/PlistBuddy'))
        return { status: 0, stdout: 'com.someone.else', stderr: '' };
      if (
        wrong === 'helper' &&
        args.includes('--verbose=4') &&
        args.at(-1).endsWith('/openless-native-capsule')
      )
        return { status: 0, stdout: '', stderr: 'Identifier=com.someone.else\n' };
      return system.spawn(command, args, options);
    };
    assert.throws(
      () => signLocalApp(app, { identity: IDENTITY, platform: 'darwin', spawn }),
      /Refusing/,
    );
    assert.equal(system.calls.filter(({ args }) => args.includes('--sign')).length, 0);
  }
});

test('rejects platform and symlink escape before any signature write', (t) => {
  const app = fixture(t);
  assert.throws(
    () =>
      signLocalApp(app, {
        identity: IDENTITY,
        platform: 'linux',
        spawn: () => assert.fail('no system calls'),
      }),
    /macOS/,
  );
  const helper = join(app, 'Contents/MacOS/openless-native-capsule');
  rmSync(helper);
  symlinkSync('/some/outside/target', helper);
  const system = signingSystem();
  assert.throws(
    () => signLocalApp(app, { identity: IDENTITY, platform: 'darwin', spawn: system.spawn }),
    /symlink/,
  );
  assert.equal(system.calls.length, 0);
});

test('identity lookup or signing failure never falls back to ad-hoc signing', (t) => {
  const app = fixture(t);
  const system = signingSystem();
  const spawn = (command, args, options) => {
    if (args.includes('--sign')) {
      system.calls.push({ command, args });
      return { status: 1, stdout: '', stderr: 'identity not found' };
    }
    return system.spawn(command, args, options);
  };
  assert.throws(
    () => signLocalApp(app, { identity: IDENTITY, platform: 'darwin', spawn }),
    /identity not found/,
  );
  assert.equal(system.calls.filter(({ args }) => args.includes('--sign')).length, 1);
  assert.ok(
    system.calls.every(
      ({ args }) => !args.includes('--sign') || args[args.indexOf('--sign') + 1] !== '-',
    ),
  );
});

test('rejects a signed certificate that differs from the requested fingerprint', (t) => {
  const app = fixture(t);
  const system = signingSystem();
  assert.throws(
    () => signLocalApp(app, { identity: 'A'.repeat(40), platform: 'darwin', spawn: system.spawn }),
    /certificate does not match/,
  );
  assert.ok(
    !system.signed.has(app),
    'stop before signing the parent if the helper identity is wrong',
  );
});

test('missing or hash-only DR prevents a successful signing result', (t) => {
  for (const requirement of ['', 'cdhash H"1234"', `identifier "${HELPER_ID}"`]) {
    const app = fixture(t);
    const system = signingSystem();
    system.requirements.set(join(app, 'Contents/MacOS/openless-native-capsule'), requirement);
    assert.throws(
      () => signLocalApp(app, { identity: IDENTITY, platform: 'darwin', spawn: system.spawn }),
      /designated requirement/,
    );
    assert.ok(!system.signed.has(app));
  }
});

test('signature and DR verification errors propagate instead of reporting success', (t) => {
  for (const failure of ['initial', 'post-sign', 'requirement', 'final']) {
    const app = fixture(t);
    const system = signingSystem();
    const spawn = (command, args, options) => {
      if (
        args.includes('--verify') &&
        ((failure === 'initial' && !system.signed.size) ||
          (failure === 'post-sign' &&
            system.signed.size &&
            !args.includes('--deep') &&
            !args.includes('-R')) ||
          (failure === 'requirement' && args.includes('-R')) ||
          (failure === 'final' && args.includes('--deep') && system.signed.has(app)))
      )
        return { status: 1, stdout: '', stderr: `${failure} verification failed` };
      return system.spawn(command, args, options);
    };
    assert.throws(
      () => signLocalApp(app, { identity: IDENTITY, platform: 'darwin', spawn }),
      /verification failed/,
    );
  }
});

test('compatibility check rejects ad-hoc builds and failed cross-DR checks', (t) => {
  for (const failure of ['adhoc', 'cross']) {
    const older = fixture(t, 'Older.app');
    const newer = fixture(t, 'Newer.app');
    const system = signingSystem();
    system.codeHashes.set(older, '1'.repeat(40));
    system.codeHashes.set(newer, '2'.repeat(40));
    if (failure !== 'adhoc') {
      for (const app of [older, newer]) {
        system.signed.add(app);
        system.signed.add(join(app, 'Contents/MacOS/openless-native-capsule'));
      }
    }
    const checks = new Map();
    const spawn = (command, args, options) => {
      if (args.includes('-R')) {
        const target = args.at(-1);
        checks.set(target, (checks.get(target) ?? 0) + 1);
        if (failure === 'cross' && checks.get(target) === 2)
          return { status: 1, stdout: '', stderr: 'other build DR rejected' };
      }
      return system.spawn(command, args, options);
    };
    assert.throws(
      () => verifyCompatibleApps(older, newer, { identity: IDENTITY, platform: 'darwin', spawn }),
      failure === 'adhoc' ? /ad-hoc/ : /DR rejected/,
    );
    assert.equal(system.calls.filter(({ args }) => args.includes('--sign')).length, 0);
  }
});

test('refuses signing installed app locations before any command', () => {
  for (const app of [
    '/Applications/Speak More.app',
    '/System/Applications/Speak More.app',
    join(homedir(), 'Applications/Speak More.app'),
  ]) {
    assert.throws(
      () =>
        signLocalApp(app, {
          identity: IDENTITY,
          platform: 'darwin',
          spawn: () => assert.fail('must reject before querying the system'),
        }),
      /staging/,
    );
  }
});

test('does not treat the same signed payload in different directories as cross-build validation', (t) => {
  const older = fixture(t, 'Older.app');
  const newer = fixture(t, 'Newer.app');
  const system = signingSystem();
  for (const app of [older, newer]) {
    system.signed.add(app);
    system.signed.add(join(app, 'Contents/MacOS/openless-native-capsule'));
  }
  assert.throws(
    () =>
      verifyCompatibleApps(older, newer, {
        identity: IDENTITY,
        platform: 'darwin',
        spawn: system.spawn,
      }),
    /different.*CDHash/,
  );
  assert.equal(system.calls.filter(({ args }) => args.includes('--sign')).length, 0);
});

test('CLI rejects absent or ambiguous identity arguments without consulting the system', () => {
  const spawn = () => assert.fail('invalid CLI must not execute anything');
  assert.throws(() => runCli(['sign', '/unused.app'], { platform: 'darwin', spawn }), /Usage/);
  assert.throws(
    () =>
      runCli(['sign', '--identity', IDENTITY, '--identity', IDENTITY, '/unused.app'], {
        platform: 'darwin',
        spawn,
      }),
    /Usage/,
  );
  assert.match(runCli(['--help'], { platform: 'darwin', spawn }), /verify-compatible/);
});

test('refuses linker-signed input because codesign cannot preserve its metadata', (t) => {
  const app = fixture(t);
  const system = signingSystem();
  const spawn = (command, args, options) => {
    const result = system.spawn(command, args, options);
    return args.includes('--verbose=4')
      ? { ...result, stderr: `${result.stderr}CodeDirectory flags=0x20002(adhoc,linker-signed)\n` }
      : result;
  };
  assert.throws(
    () => signLocalApp(app, { identity: IDENTITY, platform: 'darwin', spawn }),
    /linker-signed/,
  );
  assert.equal(system.calls.filter(({ args }) => args.includes('--sign')).length, 0);
});

test('signs only the fixed helper then app with the supplied identity and preserved entitlements', (t) => {
  const app = fixture(t);
  const system = signingSystem();
  const result = signLocalApp(app, {
    platform: 'darwin',
    identity: IDENTITY.toLowerCase(),
    spawn: system.spawn,
  });
  assert.equal(result.app, app);
  assert.equal(result.identity, IDENTITY);
  assert.equal(result.notarized, false);
  const writes = system.calls.filter(({ args }) => args.includes('--sign'));
  assert.deepEqual(
    writes.map(({ args }) => args.at(-1)),
    [join(app, 'Contents/MacOS/openless-native-capsule'), app],
  );
  for (const { args } of writes) {
    assert.equal(args[args.indexOf('--sign') + 1], IDENTITY);
    assert.ok(
      args.includes(
        '--preserve-metadata=entitlements,flags,runtime,launch-constraints,library-constraints',
      ),
    );
    assert.ok(!args.includes('--deep'), 'do not re-sign unknown nested code');
    assert.ok(
      !args.includes('-r') && !args.includes('--requirements'),
      'let codesign generate its default DR',
    );
    assert.ok(!args.includes('--preserve-metadata=requirements'));
  }
  assert.deepEqual(
    writes.map(({ args }) => args[args.indexOf('--identifier') + 1]),
    [HELPER_ID, APP_ID],
  );
});
