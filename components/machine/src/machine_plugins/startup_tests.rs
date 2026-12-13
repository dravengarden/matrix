use super::*;
use crate::telemetry_plugin::writer_admission::MACHINE_POLICY_FILE;

#[test]
fn invalid_writer_does_not_create_a_journal_owner() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join(MACHINE_POLICY_FILE), b"{}").unwrap();
    fs::set_permissions(
        root.path().join(MACHINE_POLICY_FILE),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(operations::Journal::open(root.path()).is_err());
    assert!(
        !root.path().join("plugin-operations").exists(),
        "invalid policy must precede journal initialization"
    );
}

#[test]
fn invalid_writer_does_not_initialize_auth_or_migrate_legacy_plugins() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("providers")).unwrap();
    fs::write(
        root.path().join("providers/fixture"),
        b"retained fixture bytes",
    )
    .unwrap();
    fs::write(root.path().join(MACHINE_POLICY_FILE), b"{}").unwrap();
    fs::set_permissions(
        root.path().join(MACHINE_POLICY_FILE),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).is_err());
    for unexpected in ["plugin-operations", "provider-auth", "plugins"] {
        assert!(
            !root.path().join(unexpected).exists(),
            "invalid policy must precede {unexpected} initialization"
        );
    }
    assert_eq!(
        fs::read(root.path().join("providers/fixture")).unwrap(),
        b"retained fixture bytes"
    );
}

#[test]
fn symlinked_state_root_keeps_session_agent_journal_on_real_root() {
    use crate::provider_account::SessionAgentKey;
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("cowboy-machine");
    let alias = tmp.path().join("matrix-machine");
    fs::create_dir(&state).unwrap();
    symlink("cowboy-machine", &alias).unwrap();
    let store = MachinePluginStore::new(&alias, Platform::Linux, "x86_64".into()).unwrap();
    let real = state.canonicalize().unwrap();
    assert_eq!(store.auth_base, real.join("provider-auth"));
    assert_eq!(store.session_agents_root(), real.join("session-agents"));

    let key = SessionAgentKey::new("sess-fixture", 1);
    let mut journal = store.session_agent_journal(&key).unwrap();
    journal.aborted.push("op-fixture".into());
    store.persist_session_agent_journal(&key, &journal).unwrap();
    fs::remove_file(&alias).unwrap();
    assert_eq!(store.session_agent_journal(&key).unwrap(), journal);

    fs::rename(real.join("session-agents"), real.join("original")).unwrap();
    symlink("original", real.join("session-agents")).unwrap();
    assert!(store.session_agent_journal(&key).is_err());
    assert!(store.persist_session_agent_journal(&key, &journal).is_err());
}

#[test]
fn symlinked_state_root_rejects_provider_auth_link() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("cowboy-machine");
    let alias = tmp.path().join("matrix-machine");
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(&state).unwrap();
    symlink(&state, &alias).unwrap();
    symlink(outside.path(), state.join("provider-auth")).unwrap();
    assert!(MachinePluginStore::new(&alias, Platform::Linux, "x86_64".into()).is_err());
    assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
}
