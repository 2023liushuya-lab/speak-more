import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const read = p => readFileSync(new URL(`../${p}`, import.meta.url), 'utf8');
const adapters = read('src-tauri/src/core_adapters.rs');
const startup = read('src-tauri/src/tauri_events.rs');
const host = read('src-tauri/src/lib.rs');
// A background Keychain task started here can take the same lock that Core's
// synchronous bind_sync_gate needs before the first Tauri window exists.
const dependencies = adapters.slice(adapters.indexOf('pub(crate) fn backend_dependencies('), adapters.indexOf('fn local_asr_backend_error'));
assert.doesNotMatch(dependencies, /CredentialsVault::retire_macos_local_asr/,
  'Keychain migration must not race Core construction/bind_sync_gate');
const start = startup.slice(startup.indexOf('pub fn start('), startup.indexOf('/// Publish a typed semantic event'));
const migration = start.indexOf('CredentialsVault::retire_macos_local_asr');
assert.ok(migration > start.indexOf('backend.start().await'), 'migration follows Core startup/recovery');
assert.ok(migration > start.indexOf('backend.ensure_runtime_ready()'), 'migration waits for the recovery fence');
assert.match(start, /spawn_blocking\(\|\|\s*\{[^]*?CredentialsVault::retire_macos_local_asr/,
  'Keychain calls stay off the UI and async workers');
const setup = host.slice(host.indexOf('.setup(move |app|'), host.indexOf('.invoke_handler(app_invoke_handler_desktop!())'));
assert.ok(setup.indexOf('desktop_resources::initialize_main') < setup.indexOf('crate::tauri_events::start('),
  'main window setup precedes background credential work');
console.log('product startup never races Keychain retirement against synchronous credential binding');
