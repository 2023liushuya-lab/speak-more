import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const packageJson = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8'));
const packageLock = JSON.parse(
  await readFile(new URL('../package-lock.json', import.meta.url), 'utf8'),
);
const lockRoot = packageLock.packages?.[''];

assert.ok(lockRoot, 'package-lock.json must contain the root package entry');
assert.deepEqual(
  lockRoot.dependencies,
  packageJson.dependencies,
  'package-lock root dependencies must match package.json',
);
assert.deepEqual(
  lockRoot.devDependencies,
  packageJson.devDependencies,
  'package-lock root devDependencies must match package.json',
);

assert.equal(
  packageLock.packages['node_modules/dompurify'],
  undefined,
  'dompurify should remain pruned from package-lock.json',
);
assert.equal(
  packageLock.packages['node_modules/@types/dompurify'],
  undefined,
  '@types/dompurify should remain pruned from package-lock.json',
);

console.log('package-lock-root-contract.test.mjs passed');
