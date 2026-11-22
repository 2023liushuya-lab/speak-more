import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const APP_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const REPO_ROOT = resolve(APP_ROOT, '../..');
const readRepo = (rel) => readFileSync(resolve(REPO_ROOT, rel), 'utf8');

test('standalone non-macOS platform trees, installers, and upstream assets stay removed', () => {
  for (const removed of [
    'openless-all/ios',
    'openless-all/app/android',
    'openless-all/app/harmony',
    'openless-all/app/linux-egui',
    'openless-all/app/windows-ime',
    'openless-all/app/mobile-ime',
    'openless-all/app/third_party',
    'Casks/openless.rb',
    'assets/people',
    'openless-all/app/src-tauri/nsis',
    'openless-all/app/src-tauri/wix',
    'openless-all/app/src-tauri/tauri.android.conf.json',
    'openless-all/app/src-tauri/tauri.windows.conf.json',
    'openless-all/app/src-tauri/capabilities/mobile.json',
  ]) {
    assert.equal(existsSync(resolve(REPO_ROOT, removed)), false, `${removed} should stay removed`);
  }
});

test('pruned upstream frontend pages, legacy settings, and chat UI stack stay removed', () => {
  for (const removed of [
    'openless-all/app/src/components/chat',
    'openless-all/app/src/pages/Overview.tsx',
    'openless-all/app/src/pages/Marketplace.tsx',
    'openless-all/app/src/pages/QaPanel.tsx',
    'openless-all/app/src/pages/LessComputerPanel.tsx',
    'openless-all/app/src/pages/Style.tsx',
    'openless-all/app/src/pages/LocalAsr',
    'openless-all/app/src/components/Onboarding.tsx',
    'openless-all/app/src/components/HarmonyDictation.tsx',
  ]) {
    assert.equal(existsSync(resolve(REPO_ROOT, removed)), false, `${removed} should stay removed`);
  }
});

test('Cargo workspace, Tauri bundle, and npm dependencies reflect macOS-only pruning', () => {
  const cargoToml = readRepo('openless-all/app/Cargo.toml');
  assert.doesNotMatch(cargoToml, /linux-egui|harmony\/rust/);

  const tauriConf = JSON.parse(readRepo('openless-all/app/src-tauri/tauri.conf.json'));
  assert.equal(tauriConf.bundle?.android, undefined);
  assert.equal(tauriConf.bundle?.windows, undefined);
  assert.ok(tauriConf.bundle?.macOS, 'macOS bundle configuration must remain present');

  const pkg = JSON.parse(readRepo('openless-all/app/package.json'));
  for (const removedPkg of [
    '@shadcn/react',
    '@tailwindcss/vite',
    'class-variance-authority',
    'clsx',
    'dompurify',
    'marked',
    'tailwind-merge',
    'tailwindcss',
  ]) {
    assert.equal(pkg.dependencies?.[removedPkg], undefined, `${removedPkg} must stay removed`);
  }
  for (const removedDev of ['@types/dompurify', 'shadcn', 'tw-animate-css']) {
    assert.equal(pkg.devDependencies?.[removedDev], undefined, `${removedDev} must stay removed`);
  }
});

test('Stage 4C Batch 1 pure non-macOS Tauri modules, tests, and Cargo platform deps stay removed', () => {
  for (const removed of [
    'openless-all/app/src-tauri/src/android',
    'openless-all/app/src-tauri/src/mobile_runtime.rs',
    'openless-all/app/src-tauri/src/mobile_stubs',
    'openless-all/app/src-tauri/src/windows_ime_ipc.rs',
    'openless-all/app/src-tauri/src/windows_ime_profile.rs',
    'openless-all/app/src-tauri/src/windows_ime_protocol.rs',
    'openless-all/app/src-tauri/src/windows_ime_session.rs',
    'openless-all/app/src-tauri/src/windows_ime_target.rs',
    'openless-all/app/src-tauri/src/host_document/windows.rs',
    'openless-all/app/src-tauri/src/host_document/uia_text.rs',
    'openless-all/app/src-tauri/src/asr/local/native_model_receipt.rs',
    'openless-all/app/src-tauri/src/coding_agent/windows_job.rs',
    'openless-all/app/src-tauri/src/commands/selection_voice.rs',
    'openless-all/app/src-tauri/backend-tests/tests/native_model_receipt.rs',
    'openless-all/app/src-tauri/backend-tests/tests/uia_cursor_text.rs',
  ]) {
    assert.equal(existsSync(resolve(REPO_ROOT, removed)), false, `${removed} should stay removed`);
  }

  const cargoToml = readRepo('openless-all/app/src-tauri/Cargo.toml');
  assert.doesNotMatch(cargoToml, /target_os\s*=\s*"(android|ios|windows)"/);
});

test('Stage 4C-2 removed remote_server, HTTP/TLS crates, and orphan frontend files stay removed', () => {
  for (const removed of [
    'openless-all/app/src-tauri/src/remote_server',
    'openless-all/app/src-tauri/backend-tests/tests/remote_tls.rs',
    'openless-all/app/scripts/pin-persistence-security-contract.test.mjs',
    'openless-all/app/src/components/GithubLoginModal.tsx',
    'openless-all/app/src/components/Heatmap.tsx',
    'openless-all/app/src/components/QaSurface.tsx',
    'openless-all/app/src/components/ThinkingDots.tsx',
    'openless-all/app/src/components/ui/ToolWindowHeader.tsx',
    'openless-all/app/src/lib/localeFormat.ts',
    'openless-all/app/src/lib/useRafThrottle.ts',
    'openless-all/app/src/lib/vocabPresets.ts',
  ]) {
    assert.equal(existsSync(resolve(REPO_ROOT, removed)), false, `${removed} should stay removed`);
  }

  const cargoToml = readRepo('openless-all/app/src-tauri/Cargo.toml');
  assert.doesNotMatch(
    cargoToml,
    /^\s*(axum|hyper|hyper-util|tower|tokio-rustls|rcgen|x509-parser|local-ip-address)\s*=/m,
  );
});
