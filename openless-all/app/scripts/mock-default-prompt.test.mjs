import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { tsImport } from 'tsx/esm/api';
const { mockSettings, mockDefaultStyleSystemPrompts, mockStylePacks } = await tsImport('../src/lib/ipc/mock-data.ts', import.meta.url);
const exact = readFileSync(
  new URL('../src/assets/default-voice-prompt.md', import.meta.url),
  'utf8',
);
assert.equal(
  mockSettings.styleSystemPrompts.structured,
  exact,
  'browser stored default must match the exact PRD asset',
);
assert.equal(
  mockDefaultStyleSystemPrompts.structured,
  exact,
  'browser reset default must match the same asset',
);
assert.equal(
  mockStylePacks.find((pack) => pack.id === 'builtin.structured')?.prompt,
  exact,
  'browser active Prompt pack must use the exact asset',
);
console.log('browser mock exact default Prompt passed');
