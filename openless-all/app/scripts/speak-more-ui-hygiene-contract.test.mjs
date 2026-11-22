import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');

const TOKEN_FILES = [
  'src/styles/tokens.css',
  'src/styles/speakMore.css',
  'src/pages/product/productSettings.css',
  'src/components/ProductOnboarding.css',
];

const PRODUCT_UI_FILES = [
  'src/styles/speakMore.css',
  'src/pages/product/productSettings.css',
  'src/pages/product/ProductSettings.tsx',
  'src/pages/product/ProductServiceSettings.tsx',
  'src/pages/product/ProductModelSelect.tsx',
  'src/pages/product/GitHubSync.tsx',
  'src/components/ProductOnboarding.css',
  'src/components/ProductOnboarding.tsx',
  'src/components/SettingsModal.tsx',
  'src/components/SpeakMoreUpdates.tsx',
  'src/components/SafeModeScreen.tsx',
  'src/components/CoreStartupScreen.tsx',
  'src/pages/History.tsx',
  'src/pages/Vocab.tsx',
  'src/pages/PromptEditor.tsx',
];

test('Speak More product UI files only reference defined CSS custom properties', () => {
  const defined = new Set();
  for (const file of TOKEN_FILES) {
    const content = read(file);
    for (const match of content.matchAll(/(--[a-zA-Z0-9_-]+)\s*:/g)) {
      defined.add(match[1]);
    }
  }

  for (const file of PRODUCT_UI_FILES) {
    const content = read(file);
    for (const match of content.matchAll(/var\(\s*(--[a-zA-Z0-9_-]+)/g)) {
      assert.ok(defined.has(match[1]), `${file} references undefined CSS variable ${match[1]}`);
    }
  }
});

test('FloatingShell preloads PromptEditor for style and uses consistent Chinese desktop nav labels', () => {
  const shell = read('src/components/FloatingShell.tsx');
  const preloadStart = shell.indexOf('function preloadPage(');
  assert.ok(preloadStart >= 0, 'preloadPage helper must exist in FloatingShell.tsx');
  const preloadBlock = shell.slice(preloadStart, shell.indexOf('\n}', preloadStart) + 2);

  assert.match(preloadBlock, /tab === 'style'\s*\?\s*import\(['"]\.\.\/pages\/PromptEditor['"]\)/);
  assert.doesNotMatch(preloadBlock, /import\(['"]\.\.\/pages\/Style['"]\)/);

  const sidebarStart = shell.indexOf('<aside');
  const sidebarEnd = shell.indexOf('</aside>', sidebarStart);
  assert.ok(sidebarStart >= 0 && sidebarEnd > sidebarStart, 'desktop sidebar <aside> must exist');
  const sidebar = shell.slice(sidebarStart, sidebarEnd);

  assert.match(sidebar, /PRODUCT_NAV_LABELS\[node\.id\]/);
  assert.match(sidebar, /PRODUCT_NAV_HINTS\[node\.id\]/);
  assert.match(sidebar, /PRODUCT_SETTINGS_LABEL/);
  assert.match(sidebar, /PRODUCT_SETTINGS_HINT/);
  assert.doesNotMatch(sidebar, /t\(`nav\.\$\{node\.id\}`\)/);
  assert.doesNotMatch(sidebar, /t\(`shell\.navHint\.\$\{node\.id\}`\)/);
  assert.doesNotMatch(sidebar, /t\(['"]shell\.footer\.settings['"]\)/);
  assert.doesNotMatch(sidebar, /t\(['"]shell\.navHint\.settings['"]\)/);
});
