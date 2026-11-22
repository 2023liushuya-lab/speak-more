import { discoverTestFiles, runTestFiles } from './frontend-test-runner.mjs';
// This first milestone verifies every TypeScript frontend behavior test plus
// selected macOS source contracts. Full upstream publishing/mobile tests remain
// available via npm run test:upstream and are not claimed as product verification.
const macContracts = new Set([
  'scripts/speak-more-brand.test.mjs',
  'scripts/speak-more-native-brand.test.mjs',
  'scripts/speak-more-ui-hygiene-contract.test.mjs',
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
const discovered = discoverTestFiles();
const selected = discovered.filter((file) => file.startsWith('src/') || macContracts.has(file));
console.log(
  `[product-tests] ${selected.length} frontend/macOS test files; full upstream scope retained in test:upstream`,
);
process.exitCode = runTestFiles(selected);
