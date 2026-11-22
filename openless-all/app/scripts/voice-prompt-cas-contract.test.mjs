import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const store = read('crates/openless-core/src/style_pack_store.rs');
const method = store.match(
  /pub fn update_voice_prompt\([^]*?(?=\n    pub fn |\n    \/\/\/ Save a PNG)/,
)?.[0];
assert.ok(method, 'Core must expose a field-only compare-and-save operation');
assert.match(method, /with_optional_mutation/, 'CAS must enter the registered mutation gate');
assert.match(method, /lock_for_mutation\(\)/, 'CAS must lock and refresh current persisted state');
assert.match(method, /slot\.prompt != expected_prompt/);
assert.match(method, /slot\.updated_at\.as_deref\(\) != expected_updated_at/);
assert.match(method, /self\.persist_locked\(&packs\)\?/);
assert.doesNotMatch(
  method,
  /slot\.(?:name|enabled|active|selection_prompt|voice_edit_prompt|tags|examples|icon_path)\s*=/,
);
const api = read('crates/openless-core/src/api.rs');
const facade = api.match(/pub fn save_voice_prompt\([^]*?(?=\n    pub fn )/)?.[0];
assert.ok(facade);
assert.match(facade, /update_voice_prompt/);
assert.doesNotMatch(
  facade,
  /preferences\.set|activate_style_pack|sync_preferences_after_style_pack_change/,
);
const command = read('src-tauri/src/commands/style_packs.rs');
assert.match(command, /pub fn save_voice_prompt\(/);
assert.match(command, /Result<StylePack, openless_core::BackendError>/);
const registration = read('src-tauri/src/lib.rs');
assert.equal(
  (registration.match(/commands::save_voice_prompt,/g) ?? []).length,
  1,
  'native desktop handler list registers the command',
);
assert.doesNotMatch(registration, /app_invoke_handler_mobile!/);
assert.match(read('src/lib/ipc/style-packs.ts'), /invokeOrMock\([^]*?'save_voice_prompt'/);
assert.match(read('src/lib/ipc/index.ts'), /saveVoicePrompt,/);
console.log('Voice prompt CAS native/wrapper contract passed');
