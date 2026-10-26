import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');

test('native product, permission and helper surfaces display Speak More', () => {
  const config = JSON.parse(read('src-tauri/tauri.conf.json'));
  assert.equal(config.productName, 'Speak More');
  assert.equal(config.identifier, 'com.liushuya.voiceinput.dev');
  assert.deepEqual(
    config.app.windows.map(({ title }) => title),
    ['Speak More', 'Speak More Capsule'],
  );
  for (const path of [
    'src-tauri/Info.plist',
    'native-capsule/Info.plist',
    'native-capsule/src/main.rs',
    'src-tauri/src/product_isolation.rs',
  ]) {
    const source = read(path);
    assert.match(source, /Speak More/, path);
    assert.doesNotMatch(source, /Voice Input Dev/, path);
  }
  assert.match(read('native-capsule/Info.plist'), /com\.liushuya\.voiceinput\.dev\.capsule/);
  assert.match(read('native-capsule/Cargo.toml'), /name = "openless-native-capsule"/);
});

test('native menus, window titles and macOS permission errors use the product name', () => {
  const lib = read('src-tauri/src/lib.rs');
  const trayLabels = lib.split('impl TrayLabels {')[1].split('fn style_pack_name')[0];
  const quits = [...trayLabels.matchAll(/quit: "([^"]+)"/g)].map((match) => match[1]);
  assert.equal(quits.length, 8);
  assert.ok(
    quits.every((label) => label.includes('Speak More')),
    quits.join(', '),
  );
  for (const path of ['src-tauri/src/lib.rs', 'src-tauri/src/capsule_mirrors.rs']) {
    assert.doesNotMatch(read(path), /\.title\("OpenLess/);
  }
  assert.match(
    read('src-tauri/src/tauri_coordinator_host.rs'),
    /"Speak More Capsule"\.encode_utf16/,
  );
  assert.doesNotMatch(read('src-tauri/src/recorder.rs'), /允许 OpenLess 使用麦克风/);
  assert.doesNotMatch(read('src-tauri/src/asr/apple_speech.rs'), /中允许 OpenLess/);
  assert.doesNotMatch(read('src-tauri/src/coordinator.rs'), /restart OpenLess"/);
});
