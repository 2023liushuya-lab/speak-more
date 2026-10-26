import { spawnSync } from 'node:child_process';
import { realpathSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
const BUNDLE_ID = 'com.liushuya.voiceinput.dev';
export function signDevApp(input, { platform = process.platform, spawn = spawnSync } = {}) {
  if (platform !== 'darwin') throw Error('Development signing requires macOS');
  const app = realpathSync(resolve(input));
  if (!app.endsWith('.app') || !statSync(app).isDirectory())
    throw Error('Expected an existing .app bundle');
  const run = (command, args) => {
    const r = spawn(command, args, { encoding: 'utf8' });
    if (r.error || r.status !== 0)
      throw Error(`${command}: ${r.error?.message ?? r.stderr ?? 'failed'}`);
    return r.stdout ?? '';
  };
  const actual = run('/usr/libexec/PlistBuddy', [
    '-c',
    'Print :CFBundleIdentifier',
    join(app, 'Contents', 'Info.plist'),
  ]).trim();
  if (actual !== BUNDLE_ID)
    throw Error(`Refusing to sign bundle ${actual}; only ${BUNDLE_ID} is allowed`);
  const entitlements = fileURLToPath(new URL('../src-tauri/Entitlements.plist', import.meta.url));
  // Local ad-hoc signing seals resources; it neither uses an Apple identity nor notarizes.
  run('/usr/bin/codesign', [
    '--force',
    '--deep',
    '--sign',
    '-',
    '--identifier',
    BUNDLE_ID,
    '--timestamp=none',
    '--entitlements',
    entitlements,
    app,
  ]);
  run('/usr/bin/codesign', ['--verify', '--deep', '--strict', app]);
  return { app, bundleId: BUNDLE_ID, signing: 'ad-hoc', notarized: false };
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  if (!process.argv[2])
    throw Error('Usage: node scripts/sign-macos-dev.mjs /path/to/Voice Input Dev.app');
  console.log(JSON.stringify(signDevApp(process.argv[2]), null, 2));
}
