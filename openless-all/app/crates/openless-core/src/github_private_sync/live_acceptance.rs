//! Explicit network opt-in; writes synthetic encrypted fixtures to a dedicated private repo.
use super::*;
use std::collections::BTreeMap;

#[test]
#[ignore = "real GitHub writes; requires SPEAK_MORE_SYNC_ACCEPTANCE_REPO pointing to an empty dedicated private fixture"]
fn real_github_two_clients_encrypted_merge_and_stale_cas() {
    let repo = std::env::var("SPEAK_MORE_SYNC_ACCEPTANCE_REPO")
        .expect("explicit SPEAK_MORE_SYNC_ACCEPTANCE_REPO is required");
    validate_repo(&repo).unwrap();
    assert!(repo
        .split('/')
        .nth(1)
        .unwrap()
        .starts_with("speak-more-sync-acceptance-"));
    let transport = GhPrivateRepoTransport;
    let login = transport.verify_owned_private_repo(&repo).unwrap();
    assert!(repo.split('/').next().unwrap().eq_ignore_ascii_case(&login));
    assert!(
        transport.read(&repo).unwrap().is_none(),
        "refuse to overwrite an existing fixture; create a fresh private acceptance repo"
    );
    // Random strong password remains in this process only. Do not log or checkpoint it.
    let password = Zeroizing::new(format!(
        "Aa7!{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    ));
    let connect = || {
        let mut session = PrivateSyncSession::default();
        session.connect(repo.clone(), &transport).unwrap();
        session.unlock(password.to_string(), &transport).unwrap();
        session
    };
    let base = PrivateSyncSnapshot {
        vocabulary: vec!["FixtureDeletedWord".into(), "FixtureSharedWord".into()],
        prompt: "SYNTHETIC_ACCEPTANCE_INITIAL_PROMPT {{HOTWORDS}}".into(),
        input_preferences: InputPreferences {
            dictation_hotkey: crate::shared_types::ShortcutBinding::unassigned(),
            audio_cue_on_record: true,
            cursor_context_enabled: false,
        },
    };
    let mut a = connect();
    assert_eq!(
        a.sync(base.clone(), None, &transport).unwrap().status.state,
        "synced"
    );
    let first = transport.read(&repo).unwrap().unwrap();
    let mut b = connect();
    assert_eq!(
        b.sync(base.clone(), None, &transport).unwrap().status.state,
        "synced"
    );

    let mut local_a = base.clone();
    local_a.vocabulary = vec!["FixtureAOnlyWord".into(), "FixtureSharedWord".into()];
    local_a.prompt = "SYNTHETIC_ACCEPTANCE_PROMPT_A {{HOTWORDS}}".into();
    local_a.input_preferences.audio_cue_on_record = false;
    a.sync(local_a.clone(), None, &transport).unwrap();
    let before_cas = transport.read_version(&repo).unwrap();
    let stale = transport
        .write(&repo, Some(&first.sha), &first.envelope_bytes)
        .unwrap_err();
    assert_eq!(stale.code, BackendErrorCode::InvalidState);
    assert_eq!(
        transport.read_version(&repo).unwrap(),
        before_cas,
        "stale SHA must not overwrite cloud"
    );

    let mut local_b = base;
    local_b.vocabulary.push("FixtureBOnlyWord".into());
    local_b.prompt = "SYNTHETIC_ACCEPTANCE_PROMPT_B {{HOTWORDS}}".into();
    local_b.input_preferences.cursor_context_enabled = true;
    let conflict = b
        .sync(local_b.clone(), None, &transport)
        .unwrap()
        .status
        .conflict
        .unwrap();
    assert_eq!(conflict.fields, vec!["prompt"]);
    assert_eq!(conflict.local.prompt, local_b.prompt);
    assert_eq!(conflict.cloud.prompt, local_a.prompt);
    let stale_resolution = SyncResolution {
        remote_sha: conflict.remote_sha,
        local: conflict.local,
        choices: BTreeMap::from([("prompt".into(), FieldChoice::Local)]),
    };
    local_a.prompt = "SYNTHETIC_ACCEPTANCE_PROMPT_A_CHANGED {{HOTWORDS}}".into();
    a.sync(local_a.clone(), None, &transport).unwrap();
    let reviewed = b
        .sync_resolved(local_b.clone(), Some(stale_resolution), &transport)
        .unwrap();
    assert_eq!(reviewed.status.state, "conflict");
    let conflict = reviewed.status.conflict.unwrap();
    assert_eq!(conflict.cloud.prompt, local_a.prompt);
    let chosen = b
        .sync_resolved(
            local_b.clone(),
            Some(SyncResolution {
                remote_sha: conflict.remote_sha,
                local: conflict.local,
                choices: BTreeMap::from([("prompt".into(), FieldChoice::Local)]),
            }),
            &transport,
        )
        .unwrap();
    let merged = chosen.cloud_snapshot.unwrap();
    assert_eq!(
        merged.vocabulary,
        vec!["FixtureAOnlyWord", "FixtureBOnlyWord", "FixtureSharedWord"]
    );
    assert_eq!(merged.prompt, local_b.prompt);
    assert!(!merged.input_preferences.audio_cue_on_record);
    assert!(merged.input_preferences.cursor_context_enabled);
    b.acknowledge_restore().unwrap();
    let restored_a = a
        .sync(local_a, None, &transport)
        .unwrap()
        .cloud_snapshot
        .unwrap();
    assert_eq!(restored_a, merged);
    a.acknowledge_restore().unwrap();
    let mut reopened = connect();
    assert_eq!(
        reopened
            .sync(merged.clone(), None, &transport)
            .unwrap()
            .status
            .state,
        "synced"
    );
    let final_remote = transport.read(&repo).unwrap().unwrap();
    let envelope_text = std::str::from_utf8(&final_remote.envelope_bytes).unwrap();
    for plaintext in [
        "FixtureDeletedWord",
        "FixtureSharedWord",
        "SYNTHETIC_ACCEPTANCE",
        password.as_str(),
    ] {
        assert!(
            !envelope_text.contains(plaintext),
            "plaintext must not appear in cloud envelope"
        );
    }
    let key = new_password(password.to_string()).unwrap();
    let document = open_document(&final_remote, &repo, &key).unwrap();
    assert!(
        !document.dictionary["FixtureDeletedWord"].present,
        "real cloud keeps deletion tombstone"
    );
    assert_eq!(document.snapshot(), merged);
    eprintln!("real GitHub acceptance passed: repo={repo}, final_sha={}, synthetic_words={}, tombstone_verified=true; fixture retained", final_remote.sha, merged.vocabulary.len());
}
