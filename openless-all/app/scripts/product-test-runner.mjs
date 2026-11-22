import { spawn } from 'node:child_process';
import os from 'node:os';
import { dirname, resolve } from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';
import { discoverTestFiles } from './frontend-test-runner.mjs';

const APP_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

// Selected macOS/Speak More source contracts. Full upstream publishing/mobile
// suites remain available via npm run test:upstream.
const macContracts = new Set([
  'scripts/speak-more-brand.test.mjs',
  'scripts/speak-more-native-brand.test.mjs',
  'scripts/speak-more-ui-hygiene-contract.test.mjs',
  'scripts/stage3-governance-contract.test.mjs',
  'scripts/sign-macos-dev.test.mjs',
  'scripts/sign-macos-local.test.mjs',
  'scripts/product-native-isolation.test.mjs',
  'scripts/product-startup-credential-order.test.mjs',
  'scripts/product-host-policy-contract.test.mjs',
  'scripts/mock-default-prompt.test.mjs',
  'scripts/macos-audio-usage-description-contract.test.mjs',
  'scripts/macos-capsule-spaces-contract.test.mjs',
  'scripts/macos-local-asr-retirement-contract.test.mjs',
  'scripts/frontend-test-runner.test.mjs',
  'scripts/voice-prompt-cas-contract.test.mjs',
]);

// Disabled upstream-only src/ surfaces masked out by productNavigation / product_isolation.
const excludedUpstreamTests = new Set([
  'src/i18n/experimentalTitles.test.ts',
  'src/lib/activityMetrics.test.ts',
  'src/lib/androidOverlayTrigger.test.ts',
  'src/lib/ipc/cloud-sync-e2ee.browser.test.ts',
  'src/lib/ipc/cloud-sync-e2ee.test.ts',
  'src/lib/ipc/selection-voice-preview.test.ts',
  'src/lib/ipc/voice-edit-session.test.ts',
  'src/lib/lessComputerComposer.test.ts',
  'src/lib/lessComputerReplay.test.ts',
  'src/lib/lessComputerToolActivity.test.ts',
  'src/lib/marketplaceDownload.test.ts',
  'src/lib/marketplaceInstall.test.ts',
  'src/lib/overviewSetup.test.ts',
  'src/lib/qaMarkdown.test.ts',
  'src/lib/qaMessage.test.ts',
  'src/lib/stylePackZip.test.ts',
  'src/lib/translationTarget.test.ts',
  'src/lib/windowsKeyboardListToggle.test.ts',
  'src/pages/LessComputerPanel.test.ts',
  'src/pages/Style.test.ts',
  'src/pages/settings/CloudSyncSection.test.ts',
  'src/pages/settings/ExperimentalSectionTitle.test.ts',
  'src/pages/settings/remoteInputViewState.test.ts',
]);

async function runOneTest(testFile, tsxCli) {
  const absoluteTestFile = resolve(APP_ROOT, testFile);
  const args = testFile.endsWith('.test.ts') ? [tsxCli, absoluteTestFile] : [absoluteTestFile];

  return new Promise((resolveRun) => {
    const chunks = [];
    const child = spawn(process.execPath, args, {
      cwd: APP_ROOT,
      env: process.env,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    child.stdout.on('data', (chunk) => chunks.push(chunk));
    child.stderr.on('data', (chunk) => chunks.push(chunk));
    child.on('error', (error) => {
      resolveRun({
        testFile,
        status: 1,
        output: `failed to start ${testFile}: ${error.message}\n`,
      });
    });
    child.on('close', (code) => {
      resolveRun({
        testFile,
        status: code ?? 1,
        output: Buffer.concat(chunks).toString('utf8'),
      });
    });
  });
}

async function runParallel(testFiles) {
  const tsxCli = fileURLToPath(import.meta.resolve('tsx/cli'));
  const parallelism =
    typeof os.availableParallelism === 'function' ? os.availableParallelism() : os.cpus().length;
  const concurrency = Math.min(4, Math.max(1, parallelism || 4));
  const results = new Array(testFiles.length);
  let nextIndex = 0;

  async function worker() {
    while (true) {
      const index = nextIndex++;
      if (index >= testFiles.length) return;
      results[index] = await runOneTest(testFiles[index], tsxCli);
    }
  }

  await Promise.all(
    Array.from({ length: Math.min(concurrency, testFiles.length) }, () => worker()),
  );

  let failed = 0;
  for (const result of results) {
    console.log(`[product-tests] ${result.testFile}`);
    if (result.output) process.stdout.write(result.output);
    if (result.status !== 0) {
      failed += 1;
      console.error(`[product-tests] FAIL (${result.status}): ${result.testFile}`);
    }
  }
  return failed === 0 ? 0 : 1;
}

const discovered = discoverTestFiles();
const selected = discovered.filter(
  (file) => (file.startsWith('src/') && !excludedUpstreamTests.has(file)) || macContracts.has(file),
);
console.log(
  `[product-tests] ${selected.length} Speak More frontend/macOS test files (excluded ${excludedUpstreamTests.size} disabled upstream tests); full upstream scope retained in test:upstream`,
);
process.exitCode = await runParallel(selected);
