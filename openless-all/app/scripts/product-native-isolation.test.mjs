import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import ts from 'typescript';
const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');

test('acceptance bundle and permission identity belong to the fork', () => {
  const config = JSON.parse(read('src-tauri/tauri.conf.json'));
  assert.equal(config.identifier, 'com.liushuya.voiceinput.dev');
  assert.equal(config.productName, 'Speak More');
  assert.equal(config.app.windows[0].title, 'Speak More');
  assert.ok(!config.plugins?.updater, 'no upstream update feed or signing key');
  assert.doesNotMatch(read('src-tauri/Info.plist'), /OpenLess/);
  const lib = read('src-tauri/src/lib.rs');
  assert.doesNotMatch(lib, /"com\.openless\.app"/);
  const mac = JSON.parse(read('src-tauri/tauri.macos.conf.json'));
  assert.deepEqual(mac.plugins.updater.endpoints, ['https://raw.githubusercontent.com/2023liushuya-lab/speak-more-downloads/main/latest.json']);
  assert.match(Buffer.from(mac.plugins.updater.pubkey, 'base64').toString(), /untrusted comment:/);
  const update = read('src-tauri/src/speak_more_update.rs');
  assert.doesNotMatch(update, /Open-Less|fastgit/);
  assert.match(update, /webview.label\(\) != "main"/);
  assert.match(update, /claim_service_configuration\(\)/);
  assert.match(lib, /const OPENLESS_BUNDLE_ID: &str = "com\.liushuya\.voiceinput\.dev"/);
  assert.doesNotMatch(read('src-tauri/capabilities/default.json'), /updater:/);
});

test('macOS data, custom model root and every vault account stay in fork storage', () => {
  const persistence = read('src-tauri/src/persistence/mod.rs');
  const macPath = persistence.split('#[cfg(target_os = "windows")]')[0];
  assert.match(macPath, /\.join\("Voice Input Dev"\)/);
  assert.match(
    read('src-tauri/src/persistence/paths.rs'),
    /Some\(base\) => PathBuf::from\(base\)\.join\("Voice Input Dev"\)/,
  );
  const creds = read('src-tauri/src/persistence/credentials.rs');
  assert.match(creds, /SERVICE_NAME: &'static str = "com\.liushuya\.voiceinput\.dev"/);
  const legacyPath = creds.match(/fn credentials_path\(\)[^]*?(?=\n#\[cfg)/)[0];
  assert.match(legacyPath, /super::data_dir\(\)\?\.join\(LEGACY_CREDS_FILE\)/);
  assert.doesNotMatch(legacyPath, /\.join\(LEGACY_CREDS_DIR\)/);
  const keychain = read('src-tauri/src/persistence/credentials/macos_keychain.rs');
  assert.match(keychain, /CredentialsVault::SERVICE_NAME/);
  assert.doesNotMatch(keychain, /com\.openless/);
});

test('native update and sync IPC fail closed before touching services', () => {
  const settings = read('src-tauri/src/commands/settings.rs');
  assert.match(
    settings,
    /pub async fn app_check_update_with_channel<R:[^]*?\{\s*crate::product_isolation::require_updater\(\)\?;/,
  );
  assert.match(
    read('src-tauri/src/commands/cloud_sync_e2ee.rs'),
    /fn require_settings_window[^]*?\{\s*crate::product_isolation::require_cloud_sync\(\)\?;/,
  );
  const legacy = read('src-tauri/src/commands/cloud_sync.rs');
  assert.equal(
    (legacy.match(/crate::product_isolation::require_cloud_sync\(\)\?;/g) ?? []).length,
    4,
  );
  const coordinator = read('src-tauri/src/coordinator.rs');
  assert.match(
    coordinator,
    /if !crate::product_isolation::ISOLATED_ACCEPTANCE_BUILD \{\s*dependencies.marketplace_config = Some\(/,
  );
  const policy = read('src-tauri/src/product_isolation.rs');
  assert.match(policy, /ISOLATED_ACCEPTANCE_BUILD: bool = true/);
  assert.match(policy, /BackendErrorCode::Unsupported/);
});

test('startup and settings show unavailable cloud and update capabilities', () => {
  assert.match(
    read('src/components/AutoUpdateGate.tsx'),
    /if \(ISOLATED_ACCEPTANCE_BUILD\) return;/,
  );
  assert.match(
    read('src/components/AutoUpdate.tsx'),
    /if \(ISOLATED_ACCEPTANCE_BUILD\) \{[^]*?setStatus\('error'\)/,
  );
  assert.match(
    read('src/components/CloudSyncSetupPrompt.tsx'),
    /if \(ISOLATED_ACCEPTANCE_BUILD \|\| !isTauri \|\| blocked\) return;/,
  );
  assert.match(read('src/pages/settings/CloudSyncSection.tsx'), /云同步暂不可用/);
  assert.match(read('src/pages/settings/CheckUpdateButton.tsx'), /更新暂不可用/);
});

test('startup logs and account sessions never touch installed upstream state', () => {
  const lib = read('src-tauri/src/lib.rs');
  const logs = lib.match(/pub fn log_dir_path\(\)[^]*?(?=\npub\(crate\) fn)/)[0];
  assert.match(logs.split('#[cfg(target_os = "windows")]')[0], /\.join\("Voice Input Dev"\)/);
  assert.doesNotMatch(logs, /temp_dir\(\)\.join\("OpenLess"\)/);
  assert.doesNotMatch(read('src-tauri/src/persistence/siwc.rs'), /"com\.openless\.app\.siwc"/);
});

test('manual beta metadata lookup cannot reach upstream releases', () => {
  assert.match(
    read('src-tauri/src/commands/settings.rs'),
    /pub async fn fetch_latest_beta_release\(\)[^]*?\{\s*crate::product_isolation::require_updater\(\)\?;/,
  );
});

test('desktop onboarding mount and focus only inspect permissions without requesting them', async () => {
  // Run the actual onboarding function and its effects with inert React/IPC
  // boundaries. These spies never touch TCC, an audio device, or native IPC.
  const source = read('src/components/Onboarding.tsx');
  const parsed = ts.createSourceFile(
    'Onboarding.tsx',
    source,
    ts.ScriptTarget.ES2020,
    true,
    ts.ScriptKind.TSX,
  );
  const component = parsed.statements.find(
    (node) => ts.isFunctionDeclaration(node) && node.name?.text === 'DesktopOnboarding',
  );
  assert.ok(component, 'desktop onboarding must remain inspectable');
  const compiled = ts.transpileModule(component.getFullText(parsed), {
    compilerOptions: {
      target: ts.ScriptTarget.ES2020,
      module: ts.ModuleKind.CommonJS,
      jsx: ts.JsxEmit.ReactJSX,
    },
  }).outputText;
  const calls = [];
  const effects = [];
  const listeners = new Map();
  const surface = (name) => ({
    addEventListener: (event, callback) => listeners.set(`${name}:${event}`, callback),
    removeEventListener: (event) => listeners.delete(`${name}:${event}`),
    visibilityState: 'visible',
  });
  const dependencies = {
    exports: {},
    useTranslation: () => ({ t: (key) => key }),
    useState: (initial) => [initial, () => {}],
    useRef: (initial) => ({ current: initial }),
    useEffect: (effect) => effects.push(effect),
    useHotkeySettings: () => ({
      capability: { requiresAccessibilityPermission: true, availableTriggers: ['Fn'] },
    }),
    checkAccessibilityPermission: async () => {
      calls.push('check-accessibility');
      return 'notDetermined';
    },
    checkMicrophonePermission: async () => {
      calls.push('check-microphone');
      return 'notDetermined';
    },
    requestAccessibilityPermission: async () => {
      calls.push('request-accessibility');
      return 'granted';
    },
    requestMicrophonePermission: async () => {
      calls.push('request-microphone');
      return 'granted';
    },
    openSystemSettings: async () => calls.push('open-settings'),
    resetAccessibilityPermissionAndRestartApp: async () => calls.push('reset-permissions'),
    getHotkeyTriggerLabel: () => 'Fn',
    OnboardingSurface: 'surface',
    BrandHeader: 'brand',
    PermissionStep: 'permission',
    footerHintStyle: {},
    window: surface('window'),
    document: surface('document'),
    require: () => ({
      jsx: (type, props) => ({ type, props }),
      jsxs: (type, props) => ({ type, props }),
    }),
  };
  const desktop = new Function(
    ...Object.keys(dependencies),
    `${compiled}; return DesktopOnboarding;`,
  )(...Object.values(dependencies));
  desktop({ onComplete: () => calls.push('complete'), platformCaps: { platform: 'macos' } });
  const cleanup = effects.map((effect) => effect());
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(calls, ['check-accessibility', 'check-microphone']);
  listeners.get('window:focus')();
  listeners.get('document:visibilitychange')();
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(calls, Array(3).fill(['check-accessibility', 'check-microphone']).flat());
  cleanup.forEach((dispose) => dispose?.());
  assert.equal(listeners.size, 0);
});

test('fresh Core preferences keep ambient microphone features disabled', () => {
  const defaults = read('crates/openless-core/src/shared_types.rs')
    .split('impl Default for UserPreferences {')[1]
    ?.split('\nimpl ')[0];
  assert.ok(defaults, 'Core must define fresh-install preferences');
  assert.match(defaults, /low_latency_dictation_enabled:\s*false/);
  assert.match(defaults, /voice_activation_enabled:\s*false/);
});

test('macOS adapter construction leaves warm capture idle', () => {
  const recorder = read('src-tauri/src/recorder.rs');
  const constructor = recorder
    .split('impl WarmCaptureHub {')[1]
    ?.split('\n    fn stop_recorder')[0];
  assert.ok(constructor);
  assert.match(constructor, /recorder:\s*Mutex::new\(None\)/);
  assert.match(constructor, /enabled:\s*AtomicBool::new\(false\)/);
  assert.match(constructor, /preview_active:\s*AtomicBool::new\(false\)/);
  assert.match(constructor, /cold_capture_active:\s*AtomicBool::new\(false\)/);
  assert.doesNotMatch(constructor, /ensure_started|Recorder::new|\.start\(/);
  const adapter = read('src-tauri/src/core_adapters.rs')
    .split('pub(crate) fn backend_dependencies(')[1]
    ?.split('let local_asr_runtime')[0];
  assert.ok(adapter);
  assert.match(
    adapter,
    /#\[cfg\(target_os = "windows"\)\]\s*\{\s*let prefs = preferences.get\(\);\s*warm_hub.configure\(/,
  );
  assert.equal(
    (adapter.match(/warm_hub\.configure\(/g) ?? []).length,
    1,
    'only the Windows-gated initializer may configure warm capture',
  );
  assert.doesNotMatch(adapter, /\.arm_without_preroll\(|\.start_preview\(|\.ensure_started\(/);
});

test('ordinary GUI startup dispatches no dictation without an explicit CLI intent', () => {
  const cli = read('crates/openless-core/src/cli.rs');
  const parser = cli.match(/pub fn parse_cli_intent[^]*?(?=\n#\[cfg\(test\)\])/)[0];
  assert.match(parser, /for arg in args\.iter\(\)\.skip\(1\)/);
  assert.match(parser, /"--toggle-dictation" => return Some\(CliIntent::ToggleDictation\)/);
  assert.match(parser, /\n    None\n\}/, 'no recognized explicit argument means no intent');
  const setup = read('src-tauri/src/lib.rs')
    .split('.setup(move |app| {')[1]
    ?.split('.invoke_handler(app_invoke_handler_desktop!())')[0];
  assert.ok(setup);
  assert.match(
    setup,
    /if let Some\(intent\) = cli::parse_cli_intent\(&first_run_args\) \{\s*log::info!\([^\n]*\);\s*dispatch_cli_intent\(app.handle\(\), intent\);/,
  );
  assert.equal((setup.match(/dispatch_cli_intent\(/g) ?? []).length, 1);
  assert.doesNotMatch(
    setup,
    /\.start_dictation\(|\.toggle_dictation\(|warm_capture_hub\(\)\.configure\(/,
  );
});

test('unavailable data directory uses an isolated fallback filename without opening upstream files', () => {
  const fallback = read('src-tauri/src/persistence/mod.rs').match(
    /fn fallback_store_path\(file_name: &str\)[^]*?(?=\nfn ensure_dir)/,
  )?.[0];
  assert.ok(fallback);
  assert.match(fallback, /temp_dir\(\)\.join\(format!\("voice-input-dev-\{file_name\}"\)\)/);
  assert.doesNotMatch(fallback, /\.join\(file_name\)|create_dir|fs::read|fs::copy|fs::rename/);
});

test('optional native capsule uses a separate helper identity', () => {
  assert.match(read('native-capsule/Info.plist'), /com\.liushuya\.voiceinput\.dev\.capsule/);
  assert.doesNotMatch(read('native-capsule/Info.plist'), /com\.openless\.native-capsule/);
  assert.doesNotMatch(read('native-capsule/src/main.rs'), /"OpenLess Capsule"/);
});
