//! Release check for the signed bytes and macOS bundle replacement. Never targets /Applications.
#[cfg(target_os = "macos")]
fn main() {
    use std::{env, fs};
    use tauri_plugin_updater::UpdaterExt;

    let mut args = env::args().skip(1);
    let endpoint = args.next().expect("loopback manifest URL");
    let old = args.next().expect("previous version");
    let expected = args.next().expect("staged version");
    let base = tempfile::tempdir().unwrap();
    let target = base.path().join("Speak More.app");
    let executable = target.join("Contents/MacOS/openless");
    if let Some(previous) = env::var_os("SPEAK_MORE_SMOKE_PREVIOUS_APP") {
        assert!(std::process::Command::new("ditto")
            .arg(previous)
            .arg(&target)
            .status()
            .unwrap()
            .success());
    } else {
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(&executable, b"previous executable").unwrap();
    }
    let previous_bytes = fs::read(&executable).unwrap();
    let url: url::Url = endpoint.parse().unwrap();
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    context.config_mut().plugins.0.get_mut("updater").unwrap()
        ["dangerousInsecureTransportProtocol"] = true.into();
    context.package_info_mut().version = old.parse().unwrap();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    tauri::async_runtime::block_on(async {
        let builder = || {
            app.updater_builder()
                .executable_path(&executable)
                .endpoints(vec![url.clone()])
                .unwrap()
        };
        let next = builder().build().unwrap().check().await.unwrap().unwrap();
        assert_eq!(next.version, expected);
        let mut corrupt = next.clone();
        corrupt.signature = "invalid".into();
        assert!(corrupt.download(|_, _| {}, || {}).await.is_err());
        assert_eq!(fs::read(&executable).unwrap(), previous_bytes);
        let bytes = next.download(|_, _| {}, || {}).await.unwrap();
        next.install(bytes).unwrap();
        let result = std::process::Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", "Print :CFBundleShortVersionString"])
            .arg(target.join("Contents/Info.plist"))
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected);
        assert!(std::process::Command::new("codesign")
            .args(["--verify", "--strict", "--deep"])
            .arg(&target)
            .status()
            .unwrap()
            .success());
        println!("Update verified: {old} -> {expected}; bad signature rejected; installed bundle verified.");
    });
}
#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("Requires macOS");
}
