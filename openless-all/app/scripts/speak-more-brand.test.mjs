import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { PRODUCT_NAME, brandAssetFor } from '../src/lib/brand.ts';
assert.equal(PRODUCT_NAME, 'Speak More');
assert.equal(brandAssetFor(false, false), '/brand/speech-mark.svg');
assert.equal(brandAssetFor(true, false), '/brand/speech-mark.svg');
assert.equal(brandAssetFor(true, true), '/brand/speech-mark.svg');
assert.equal(brandAssetFor(false, true), '/brand/speech-mark.svg');
const read = (p) => readFileSync(new URL('../' + p, import.meta.url));
const png = read('public/brand/mouth-animated.png');
assert.equal(png.subarray(1, 4).toString(), 'PNG');
let frames = 0;
for (let i = 8; i + 12 <= png.length;) {
  const len = png.readUInt32BE(i);
  const type = png.subarray(i + 4, i + 8).toString();
  if (type === 'acTL') frames = png.readUInt32BE(i + 8);
  i += len + 12;
}
assert.equal(frames, 72, 'keep the verified 72-frame upstream animation');
for (const license of [
  'LICENSE-Microsoft-Fluent-Emoji.txt',
  'LICENSE-Microsoft-Fluent-Emoji-Animated.txt',
])
  assert.match(read('public/brand/' + license).toString(), /MIT License/);
const notice = read('public/brand/NOTICE.md').toString();
for (const asset of ['mouth.png', 'mouth-animated.png'])
  assert.ok(
    notice.includes(
      createHash('sha256')
        .update(read('public/brand/' + asset))
        .digest('hex'),
    ),
  );
assert.deepEqual(read('public/AppIcon.png'), read('public/brand/app-icon.png'));
assert.match(read('public/brand/speech-mark.svg').toString(), /<svg/);
assert.equal(read('public/brand/menu-bar.rgba').length, 32 * 32 * 4);
const template = read('public/brand/menu-bar.rgba');
assert.ok(template.some((value, i) => i % 4 === 3 && value === 0), 'menu-bar glyph has transparent space');
assert.ok(template.some((value, i) => i % 4 === 3 && value > 200), 'menu-bar glyph remains visible');
assert.match(read('src/components/MouthMark.tsx').toString(), /prefers-reduced-motion: reduce/);
assert.match(read('public/brand/LICENSE-Microsoft-Fluent-Emoji.txt').toString(), /MIT License/);
assert.match(read('src/components/MouthMark.tsx').toString(), /useReducedMotion/);
assert.match(read('index.html').toString(), /<title>Speak More<\/title>/);
assert.match(read('src/components/FloatingShell.tsx').toString(), /MouthMark/);
for (const locale of ['en', 'de', 'es', 'fr', 'ja', 'ko', 'zh-CN', 'zh-TW'])
  assert.doesNotMatch(read('src/i18n/' + locale + '.ts').toString(), /Speak More\/models/);
console.log(`Speak More monochrome brand passed; legacy ${frames}-frame attribution retained`);
