import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const APP_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const REPO_ROOT = resolve(APP_ROOT, '../..');
const readRepo = (rel) => readFileSync(resolve(REPO_ROOT, rel), 'utf8');

test('bump-version.sh --check passes on current 5 version files', () => {
  const output = execFileSync('bash', ['scripts/bump-version.sh', '--check'], {
    cwd: REPO_ROOT,
    encoding: 'utf8',
  });
  assert.match(output, /五处版本全部一致/);
});

test('release script enforces version, test, main-branch, and rollback-history gates without node_modules/semver', () => {
  const release = readRepo('scripts/release-speak-more-macos.sh');
  assert.match(release, /bump-version\.sh" --check/);
  assert.match(release, /npm test && cargo test --locked -p openless-core/);
  assert.match(release, /origin\/main/);
  assert.match(release, /feed\/history\//);
  assert.match(release, /macos-dmg-layout\.test\.py/);
  assert.match(release, /macos-dmg-layout\.py" build/);
  assert.doesNotMatch(release, /node_modules\/semver/);

  const rollback = readRepo('scripts/rollback-speak-more-feed.sh');
  assert.match(rollback, /--apply/);
  assert.match(rollback, /\[DRY-RUN\]/);
});

test('safe mode is wired into Rust startup panic hook, supervisor gating, and App.tsx', () => {
  const lib = readRepo('openless-all/app/src-tauri/src/lib.rs');
  assert.match(lib, /mod safe_mode;/);
  assert.match(lib, /safe_mode::install_panic_hook/);
  assert.match(lib, /safe_mode_state\.is_active\(\)/);
  assert.match(lib, /safe_mode::speak_more_safe_mode_status/);

  const appTsx = readRepo('openless-all/app/src/App.tsx');
  assert.match(appTsx, /speak_more_safe_mode_status/);
  assert.match(appTsx, /<SafeModeScreen/);
});

test('package.json drops Android/Harmony prebuild and CI covers rust-core + Speak More E2E', () => {
  const pkg = JSON.parse(readRepo('openless-all/app/package.json'));
  assert.equal(pkg.scripts.prebuild, undefined);
  assert.equal(pkg.scripts['test:quick'], 'node scripts/product-test-runner.mjs');

  const ci = readRepo('.github/workflows/speak-more-ci.yml');
  assert.match(ci, /cargo test --locked -p openless-core/);
  assert.match(ci, /e2e\/product-setup\.spec\.ts/);
  assert.match(ci, /e2e\/speak-more-update\.spec\.ts/);
  assert.match(ci, /e2e\/speak-more-safe-mode\.spec\.ts/);
});
