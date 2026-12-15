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

test('WebView fallback capsule matches DESIGN.md flat charcoal 10-bar specification', () => {
  const css = read('src/components/OpenLessCapsule.css');
  const dimensions = read('src/lib/borderlessCapsule.ts');
  assert.match(dimensions, /CAPSULE_COMPACT_WIDTH = 104;/);
  assert.match(dimensions, /CAPSULE_EXPANDED_WIDTH = 164;/);
  assert.match(dimensions, /CAPSULE_HEIGHT = 46;/);
  assert.match(css, /--sm-rec-surface: #1c1b1b;/);
  assert.match(css, /background: var\(--sm-rec-surface\)/);
  assert.match(css, /#5e5d5c/, 'fallback capsule must use restrained #5e5d5c border');
  assert.match(css, /width:\s*36px;/, 'action circle width must be 36px');
  assert.match(css, /height:\s*36px;/, 'action circle height must be 36px');
  assert.doesNotMatch(css, /linear-gradient/, 'metallic smoke-silver gradient must be removed');
  assert.doesNotMatch(css, /inset\s+0\s+1px\s+0/, 'top inner highlight must be removed');

  const tsx = read('src/components/OpenLessCapsule.tsx');
  assert.match(tsx, /width: expanded \? CAPSULE_EXPANDED_WIDTH : CAPSULE_COMPACT_WIDTH/);
  assert.match(tsx, /height: CAPSULE_HEIGHT/);
  assert.match(tsx, /CAPSULE_BAR_COUNT/, 'OpenLessCapsule must render CAPSULE_BAR_COUNT (10) bars');
  assert.doesNotMatch(tsx, /length:\s*31/, 'legacy 31-bar SVG must be removed');
  assert.doesNotMatch(tsx, /silverBars/, 'legacy silverBars helper must not be used');
});

test('recording clears both old prompts before selecting a renderer', () => {
  const focus = read('src-tauri/src/coordinator/capsule_focus.rs');
  const host = read('src-tauri/src/tauri_coordinator_host.rs');
  assert.match(focus, /on_capsule_event\(&payload, prev_state\);[\s\S]*?queue_capsule_render\(inner,/);
  assert.match(host, /fn on_capsule_event[\s\S]*?if start \{[\s\S]*?learning_toast::dismiss\(&app\);\s*crate::recovery_host::dismiss_for_voice\(&app\);/);
});
