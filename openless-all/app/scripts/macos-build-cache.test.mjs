import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

if (process.platform !== 'darwin') {
  console.log('macOS build cache tests skipped on other platforms');
  process.exit(0);
}

const scripts = dirname(fileURLToPath(import.meta.url));
const root = mkdtempSync(join(tmpdir(), 'openless-macos-build-'));
const app = join(root, 'src-tauri/target/release/bundle/macos/Speak More.app');
const dmg = join(root, 'src-tauri/target/release/bundle/dmg/Speak More_1.2.3_x64.dmg');
const builds = join(root, 'src-tauri/target/release/build');
const calls = join(root, 'calls.log');
const identity = 'Developer ID Application: Build Fixture (FIXTURE123)';
const distributionEnv = {
  APPLE_SIGNING_IDENTITY: identity,
  APPLE_ID: 'fixture@example.invalid',
  APPLE_PASSWORD: 'fixture-notary-password',
  APPLE_TEAM_ID: 'FIXTURE123',
};

function put(path, content) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, content);
}

function executable(name, content) {
  const path = join(root, 'bin', name);
  put(path, `#!/usr/bin/env bash\nset -euo pipefail\n${content}\n`);
  chmodSync(path, 0o755);
}

function run(mode = 'success', { buildMode = 'development', extraEnv = {} } = {}) {
  const env = { ...process.env };
  for (const name of Object.keys(env)) {
    if (/^(APPLE_|TAURI_SIGNING_|CARGO_PROFILE_RELEASE_|GITHUB_ENV$|MACOS_BUILD_MODE$)/.test(name))
      delete env[name];
  }
  writeFileSync(calls, '');
  return spawnSync('bash', ['scripts/build-mac.sh'], {
    cwd: root,
    encoding: 'utf8',
    env: {
      ...env,
      INSTALL: '0',
      MACOS_BUILD_MODE: buildMode,
      BUILD_FIXTURE_MODE: mode,
      ...extraEnv,
      PATH: `${root}/bin:${env.PATH}`,
    },
  });
}

try {
  mkdirSync(join(root, 'scripts'), { recursive: true });
  for (const name of [
    'build-mac.sh',
    'macos-build-env.sh',
    'check-macos-audio-usage-description.sh',
  ]) {
    copyFileSync(join(scripts, name), join(root, 'scripts', name));
  }
  // Tauri owns the bundle version; an unrelated package version must not rename outputs.
  put(join(root, 'package.json'), '{"version":"9.9.9"}');
  put(
    join(root, 'src-tauri/tauri.conf.json'),
    JSON.stringify({
      productName: 'Speak More',
      version: '1.2.3',
      identifier: 'com.example.fixture',
    }),
  );
  put(
    join(root, 'fixture.plist'),
    `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>NSMicrophoneUsageDescription</key><string>Microphone</string>
</dict></plist>`,
  );

  executable('uname', 'echo x86_64');
  executable(
    'security',
    `
echo security >> calls.log
if [ "\${BUILD_FIXTURE_IDENTITY:-valid}" = absent ]; then
  echo '0 valid identities found'
elif [ "\${BUILD_FIXTURE_IDENTITY:-valid}" = development ]; then
  echo '1) 1111111111111111111111111111111111111111 "Apple Development: Fixture (FIXTURE123)"'
else
  echo '1) 1111111111111111111111111111111111111111 "${identity}"'
fi
`,
  );
  executable(
    'codesign',
    `
echo codesign >> calls.log
if [[ "$*" == *--entitlements* ]]; then
  echo com.apple.security.device.audio-input
elif [[ "$*" == *-dvv* ]]; then
  if [ "\${BUILD_FIXTURE_SIGNATURE:-developer-id}" = adhoc ]; then
    echo 'Signature=adhoc' >&2
    echo 'TeamIdentifier=not set' >&2
  elif [ "\${BUILD_FIXTURE_SIGNED_TEAM:-expected}" = expected ]; then
    echo 'Authority=${identity}' >&2
    echo 'TeamIdentifier=FIXTURE123' >&2
  else
    echo 'Authority=${identity}' >&2
    echo 'TeamIdentifier=WRONGTEAM1' >&2
  fi
fi
`,
  );
  executable(
    'xcrun',
    `
if [ "$1" = notarytool ] && [ "$2" = history ]; then
  echo 'notary-auth' >> calls.log
  [ "\${BUILD_FIXTURE_NOTARY_AUTH:-valid}" = valid ] || exit 77
elif [ "$1" = stapler ] && [ "$2" = validate ]; then
  echo 'stapler-validate' >> calls.log
  [ "\${BUILD_FIXTURE_STAPLER:-valid}" = valid ] || exit 78
else
  exit 99
fi
`,
  );
  executable(
    'spctl',
    `
echo spctl >> calls.log
[ "\${BUILD_FIXTURE_GATEKEEPER:-valid}" = valid ] || exit 79
`,
  );
  executable('xattr', 'echo xattr >> calls.log; exit 1');
  executable('tccutil', 'echo tccutil >> calls.log; exit 99');
  executable(
    'npm',
    `
[[ "$*" == *"-- --locked --timings"* ]]
echo npm >> calls.log
[[ "$CARGO_PROFILE_RELEASE_CODEGEN_UNITS" == 16 ]]
[[ "$CARGO_PROFILE_RELEASE_STRIP" == debuginfo ]]
if [ "$MACOS_BUILD_MODE" = development ]; then
  [[ "$APPLE_SIGNING_IDENTITY" == - ]]
  [[ -z "\${APPLE_CERTIFICATE:-}\${APPLE_ID:-}\${APPLE_PASSWORD:-}\${APPLE_TEAM_ID:-}\${APPLE_API_KEY:-}\${APPLE_API_KEY_PATH:-}\${APPLE_API_ISSUER:-}" ]]
fi
app='src-tauri/target/release/bundle/macos/Speak More.app'
dmg='src-tauri/target/release/bundle/dmg/Speak More_1.2.3_x64.dmg'
# Old bundles must be gone before compilation starts, while Cargo stays warm.
[[ ! -e "$app" && ! -e "$dmg" && ! -e "$app.tar.gz" && ! -e "$app.tar.gz.sig" ]]
[[ -f src-tauri/target/release/build/native-helper/build-script-build ]]
if [ "$BUILD_FIXTURE_MODE" = missing ]; then exit 0; fi
mkdir -p "$app/Contents/MacOS" "$(dirname "$dmg")"
cp fixture.plist "$app/Contents/Info.plist"
echo binary > "$app/Contents/MacOS/openless"
# Cargo may reuse a binary compiled before this packaging invocation.
touch -t 200001010000 "$app/Contents/MacOS/openless"
echo dmg > "$dmg"
if [ "$BUILD_FIXTURE_MODE" = failure ]; then exit 23; fi
`,
  );

  put(join(builds, 'native-helper/build-script-build'), 'cached executable');
  put(join(app, 'Contents/MacOS/openless'), 'stale binary');
  put(dmg, 'stale dmg');
  put(`${app}.tar.gz`, 'stale updater');
  put(`${app}.tar.gz.sig`, 'stale signature');

  const unsignedDistribution = run('success', { buildMode: 'distribution' });
  assert.notEqual(unsignedDistribution.status, 0, 'distribution requires a Developer ID');
  assert.equal(
    readFileSync(calls, 'utf8').includes('npm'),
    false,
    'missing release signing identity must fail before compilation',
  );
  assert.equal(
    readFileSync(dmg, 'utf8'),
    'stale dmg',
    'failed preflight must preserve previous deliverables',
  );

  function rejectBeforeBuild(extraEnv, message) {
    const result = run('success', { buildMode: 'distribution', extraEnv });
    assert.notEqual(result.status, 0, message);
    assert.equal(readFileSync(calls, 'utf8').includes('npm'), false, message);
    assert.equal(readFileSync(dmg, 'utf8'), 'stale dmg', message);
    assert.equal(
      readFileSync(join(app, 'Contents/MacOS/openless'), 'utf8'),
      'stale binary',
      message,
    );
    assert.equal(
      (result.stdout + result.stderr).includes(distributionEnv.APPLE_PASSWORD),
      false,
      'preflight must not disclose authentication values',
    );
  }
  rejectBeforeBuild(
    { ...distributionEnv, BUILD_FIXTURE_IDENTITY: 'absent' },
    'an unavailable Developer ID must fail before touching outputs',
  );
  rejectBeforeBuild(
    { ...distributionEnv, BUILD_FIXTURE_IDENTITY: 'development' },
    'an Apple Development identity is not a distribution identity',
  );
  rejectBeforeBuild(
    { ...distributionEnv, APPLE_PASSWORD: '' },
    'partial Apple ID notarization credentials must fail early',
  );
  rejectBeforeBuild(
    {
      APPLE_SIGNING_IDENTITY: identity,
      APPLE_API_KEY: 'fixture-id',
      APPLE_API_ISSUER: 'fixture-issuer',
    },
    'App Store Connect credentials require the private-key path too',
  );
  rejectBeforeBuild(
    { ...distributionEnv, APPLE_TEAM_ID: 'WRONGTEAM1' },
    'the signing and notarization team must agree',
  );
  rejectBeforeBuild(
    { ...distributionEnv, APPLE_CERTIFICATE: 'fixture-must-not-be-imported' },
    'the build must not automatically import a certificate',
  );
  rejectBeforeBuild(
    { ...distributionEnv, BUILD_FIXTURE_NOTARY_AUTH: 'denied' },
    'failed notarization authentication must preserve old outputs',
  );

  const invalidMode = run('success', { buildMode: 'unknown' });
  assert.notEqual(invalidMode.status, 0);
  assert.equal(readFileSync(calls, 'utf8').includes('npm'), false);
  const defaultMode = run('success', { buildMode: '' });
  assert.notEqual(defaultMode.status, 0, 'default mode requires distribution credentials');
  assert.equal(readFileSync(calls, 'utf8').includes('npm'), false);

  for (let repeat = 0; repeat < 2; repeat += 1) {
    const result = run('success', { extraEnv: distributionEnv });
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.equal(readFileSync(dmg, 'utf8').trim(), 'dmg');
    assert.equal(
      readFileSync(calls, 'utf8').includes('xattr'),
      false,
      'development packaging must leave quarantine under system control',
    );
    assert.equal(
      readFileSync(calls, 'utf8').includes('tccutil'),
      false,
      'build-only mode must never reset privacy grants',
    );
    assert.equal(
      readFileSync(join(builds, 'native-helper/build-script-build'), 'utf8'),
      'cached executable',
    );
  }
  const failure = run('failure');
  assert.equal(failure.status, 23, failure.stdout + failure.stderr);
  const missing = run('missing');
  assert.notEqual(missing.status, 0, missing.stdout + missing.stderr);
  assert.equal(existsSync(app), false);
  assert.equal(existsSync(dmg), false);

  const distribution = run('success', { buildMode: 'distribution', extraEnv: distributionEnv });
  assert.equal(distribution.status, 0, distribution.stdout + distribution.stderr);
  assert.equal(readFileSync(calls, 'utf8').match(/notary-auth/g)?.length, 1);
  assert.equal(readFileSync(calls, 'utf8').match(/stapler-validate/g)?.length, 2);
  assert.equal(readFileSync(calls, 'utf8').includes('spctl'), true);
  assert.equal(readFileSync(calls, 'utf8').includes('xattr'), false);
  assert.equal(readFileSync(calls, 'utf8').includes('tccutil'), false);
  assert.equal(
    (distribution.stdout + distribution.stderr).includes(distributionEnv.APPLE_PASSWORD),
    false,
  );
  const keyPath = join(root, 'fixture api key.p8');
  put(keyPath, 'isolated fixture, not an actual private key');
  const apiDistribution = run('success', {
    buildMode: 'distribution',
    extraEnv: {
      APPLE_SIGNING_IDENTITY: '1111111111111111111111111111111111111111',
      APPLE_API_KEY: 'fixture-key-id',
      APPLE_API_ISSUER: 'fixture-issuer',
      APPLE_API_KEY_PATH: keyPath,
    },
  });
  assert.equal(apiDistribution.status, 0, apiDistribution.stdout + apiDistribution.stderr);
  assert.equal(readFileSync(calls, 'utf8').match(/notary-auth/g)?.length, 1);
  const adhocDistribution = run('success', {
    buildMode: 'distribution',
    extraEnv: { ...distributionEnv, BUILD_FIXTURE_SIGNATURE: 'adhoc' },
  });
  assert.notEqual(adhocDistribution.status, 0, 'an ad-hoc output must not pass distribution');
  const wrongSignedTeam = run('success', {
    buildMode: 'distribution',
    extraEnv: { ...distributionEnv, BUILD_FIXTURE_SIGNED_TEAM: 'wrong' },
  });
  assert.notEqual(wrongSignedTeam.status, 0, 'post-build signing-team mismatch must fail');
  const missingTicket = run('success', {
    buildMode: 'distribution',
    extraEnv: { ...distributionEnv, BUILD_FIXTURE_STAPLER: 'missing' },
  });
  assert.notEqual(missingTicket.status, 0, 'a release without notarization tickets must fail');
  const rejectedByGatekeeper = run('success', {
    buildMode: 'distribution',
    extraEnv: { ...distributionEnv, BUILD_FIXTURE_GATEKEEPER: 'rejected' },
  });
  assert.notEqual(rejectedByGatekeeper.status, 0, 'Gatekeeper rejection must fail distribution');
} finally {
  rmSync(root, { recursive: true, force: true });
}

console.log(
  'macOS build mode, signing preflight, warm packaging and failure behavior tests passed',
);
