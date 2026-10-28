import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { lstatSync, mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const APP_ID = 'com.liushuya.voiceinput.dev';
const HELPER_ID = `${APP_ID}.capsule`;

function validateIdentity(identity) {
  if (typeof identity !== 'string' || !/^[a-fA-F0-9]{40}$/.test(identity)) {
    throw Error(
      'An existing signing identity must be specified as 40 hexadecimal SHA-1 characters',
    );
  }
  return identity.toUpperCase();
}

function commandRunner(spawn) {
  return (command, args) => {
    const result = spawn(command, args, { encoding: 'utf8' });
    if (result.error || result.status !== 0) {
      throw Error(`${command}: ${result.error?.message ?? result.stderr ?? 'failed'}`);
    }
    return { stdout: result.stdout ?? '', stderr: result.stderr ?? '' };
  };
}

function metadata(target, run) {
  const result = run('/usr/bin/codesign', ['--display', '--verbose=4', target]);
  return `${result.stdout}\n${result.stderr}`;
}

function expectedIdentifier(target, expected, run) {
  const details = metadata(target, run);
  const actual = details.match(/^Identifier=(.+)$/m)?.[1]?.trim();
  if (actual !== expected)
    throw Error(`Refusing code identifier ${actual ?? '(missing)'}; expected ${expected}`);
  return details;
}

function requireStagingPath(input) {
  const candidate = resolve(input).toLowerCase();
  for (const location of [
    '/Applications',
    '/System/Applications',
    '/System/Volumes/Data/Applications',
    join(homedir(), 'Applications'),
  ]) {
    const root = location.toLowerCase();
    if (candidate === root || candidate.startsWith(`${root}/`)) {
      throw Error(
        'Refusing installed application location; sign a staging copy outside Applications',
      );
    }
  }
}

function bundle(input, run, forSigning = false) {
  const requested = resolve(input);
  if (forSigning) requireStagingPath(requested);
  if (lstatSync(requested).isSymbolicLink()) throw Error('Refusing an app symlink');
  const app = realpathSync(requested);
  if (forSigning) requireStagingPath(app);
  if (!app.endsWith('.app') || !lstatSync(app).isDirectory())
    throw Error('Expected an existing .app bundle');
  for (const relative of [
    'Contents',
    'Contents/Info.plist',
    'Contents/MacOS',
    'Contents/MacOS/openless',
    'Contents/MacOS/openless-native-capsule',
  ]) {
    const path = join(app, relative);
    if (lstatSync(path).isSymbolicLink())
      throw Error(`Refusing bundle component symlink: ${relative}`);
  }
  const actual = run('/usr/libexec/PlistBuddy', [
    '-c',
    'Print :CFBundleIdentifier',
    join(app, 'Contents/Info.plist'),
  ]).stdout.trim();
  if (actual !== APP_ID) throw Error(`Refusing bundle ${actual}; expected ${APP_ID}`);
  const helper = join(app, 'Contents/MacOS/openless-native-capsule');
  const details = [
    expectedIdentifier(app, APP_ID, run),
    expectedIdentifier(helper, HELPER_ID, run),
  ];
  if (forSigning && details.some((value) => /linker-signed/.test(value)))
    throw Error('Refusing linker-signed input: metadata preservation would be ignored');
  run('/usr/bin/codesign', ['--verify', '--deep', '--strict', app]);
  return {
    app,
    helper,
    cdhash: details[0].match(/^CDHash=([a-fA-F0-9]{40}(?:[a-fA-F0-9]{24})?)$/m)?.[1]?.toLowerCase(),
  };
}

function certificateFingerprint(target, run) {
  const directory = mkdtempSync(join(tmpdir(), 'speak-more-public-cert-'));
  try {
    const prefix = join(directory, 'certificate');
    run('/usr/bin/codesign', ['--display', `--extract-certificates=${prefix}`, target]);
    // Extracted certificates are public signature metadata, never private keys.
    return createHash('sha1')
      .update(readFileSync(`${prefix}0`))
      .digest('hex')
      .toUpperCase();
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

function signedRequirement(target, identifier, identity, run) {
  const details = expectedIdentifier(target, identifier, run);
  if (/^Signature=adhoc$/m.test(details))
    throw Error('Refusing ad-hoc signing as a stable identity');
  if (certificateFingerprint(target, run) !== identity)
    throw Error('Signed leaf certificate does not match the requested identity');
  const display = run('/usr/bin/codesign', ['--display', '-r-', target]);
  const requirement = `${display.stdout}\n${display.stderr}`
    .match(/(?:^|\n)(?:# )?designated => (.+)/)?.[1]
    ?.trim();
  if (
    !requirement ||
    !requirement.includes(`identifier "${identifier}"`) ||
    !/\b(?:anchor|certificate)\b/.test(requirement) ||
    /\bcdhash\b/.test(requirement)
  ) {
    throw Error('Expected a certificate-based default designated requirement');
  }
  run('/usr/bin/codesign', ['--verify', '--strict', '-R', `=${requirement}`, target]);
  return requirement;
}

export function signLocalApp(
  input,
  { identity, platform = process.platform, spawn = spawnSync } = {},
) {
  const fingerprint = validateIdentity(identity);
  if (platform !== 'darwin') throw Error('Local signing requires macOS');
  const run = commandRunner(spawn);
  const { app, helper } = bundle(input, run, true);
  for (const [target, identifier] of [
    [helper, HELPER_ID],
    [app, APP_ID],
  ]) {
    run('/usr/bin/codesign', [
      '--force',
      '--sign',
      fingerprint,
      '--identifier',
      identifier,
      '--preserve-metadata=entitlements,flags,runtime,launch-constraints,library-constraints',
      '--timestamp=none',
      target,
    ]);
    run('/usr/bin/codesign', ['--verify', '--strict', target]);
    signedRequirement(target, identifier, fingerprint, run);
  }
  run('/usr/bin/codesign', ['--verify', '--deep', '--strict', app]);
  return {
    app,
    bundleId: APP_ID,
    identity: fingerprint,
    signing: 'local-certificate',
    notarized: false,
  };
}

export function verifyCompatibleApps(
  olderInput,
  newerInput,
  { identity, platform = process.platform, spawn = spawnSync } = {},
) {
  const fingerprint = validateIdentity(identity);
  if (platform !== 'darwin') throw Error('Compatibility verification requires macOS');
  const run = commandRunner(spawn);
  const older = bundle(olderInput, run);
  const newer = bundle(newerInput, run);
  if (older.app === newer.app) throw Error('Compare two distinct signed app bundles');
  if (!older.cdhash || !newer.cdhash || older.cdhash === newer.cdhash)
    throw Error('Cross-build validation requires valid, different main app CDHash values');
  for (const [field, identifier] of [
    ['app', APP_ID],
    ['helper', HELPER_ID],
  ]) {
    const previousRequirement = signedRequirement(older[field], identifier, fingerprint, run);
    const nextRequirement = signedRequirement(newer[field], identifier, fingerprint, run);
    run('/usr/bin/codesign', [
      '--verify',
      '--strict',
      '-R',
      `=${previousRequirement}`,
      newer[field],
    ]);
    run('/usr/bin/codesign', ['--verify', '--strict', '-R', `=${nextRequirement}`, older[field]]);
  }
  return {
    older: older.app,
    newer: newer.app,
    identity: fingerprint,
    compatible: true,
    runtimePermissionsVerified: false,
  };
}

const USAGE = `Usage:
  node scripts/sign-macos-local.mjs sign --identity <existing-40-hex-SHA1> <staging.app>
  node scripts/sign-macos-local.mjs verify-compatible --identity <same-40-hex-SHA1> <older.app> <newer.app>

sign writes signatures to the supplied bundle only. verify-compatible never signs code.
Neither command creates certificates, changes trust/TCC/quarantine, installs, or notarizes.`;

export function runCli(argv, options = {}) {
  if (argv.length === 1 && argv[0] === '--help') return USAGE;
  const args = [...argv];
  const position = args.indexOf('--identity');
  if (
    position < 1 ||
    args.filter((value) => value === '--identity').length !== 1 ||
    !args[position + 1]
  )
    throw Error(USAGE);
  const identity = args[position + 1];
  args.splice(position, 2);
  if (args.some((value) => value.startsWith('--'))) throw Error(USAGE);
  if (args[0] === 'sign' && args.length === 2)
    return signLocalApp(args[1], { ...options, identity });
  if (args[0] === 'verify-compatible' && args.length === 3)
    return verifyCompatibleApps(args[1], args[2], { ...options, identity });
  throw Error(USAGE);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    const result = runCli(process.argv.slice(2));
    console.log(typeof result === 'string' ? result : JSON.stringify(result, null, 2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
