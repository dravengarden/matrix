use super::*;
use crate::store::portolan::BlueprintCommit;
use crate::store::preferences::{PreferenceChange, PreferenceResult};
fn row(n: i64, time: i64) -> Revision {
    Revision {
        revision: n,
        actor: "a".repeat(64),
        privileged: false,
        accepted_ms: time,
        owner_id: "owner".into(),
        projection:
            r#"{"version":1,"kind":"preferences","id":"about","fields":{"usage_order":[]}}"#.into(),
        commit_oid: None,
    }
}
#[test]
fn durable_window_and_actor_boundaries() {
    let mut rows = vec![row(1, 100)];
    assert_eq!(due(&rows), 300100);
    for i in 2..=5 {
        rows.push(row(i, 100 + (i - 1) * 200_000));
    }
    assert_eq!(due(&rows), 900100);
    rows[4].actor = "b".repeat(64);
    assert_eq!(due(&rows), 0);
    assert_eq!(range_len(&rows), 4);
    rows[2].privileged = true;
    assert_eq!(range_len(&rows), 2);
    assert_eq!(range_len(&rows[2..]), 1);
    assert_eq!(due(&rows[2..]), 0);
}
#[test]
fn recovery_after_publish_before_ack_and_quarantine() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let git = Git::open(dir.path())?;
    assert!(Git::open(dir.path()).is_err());
    let rows = [row(1, 0), row(2, 1)];
    let published = Cursor::default().publish(&git, &rows[..1], true)?.unwrap();
    drop(git);
    let git = Git::open(dir.path())?;
    let mut recovered = Cursor::default();
    assert_eq!(recovered.publish(&git, &rows, true)?.unwrap(), published);
    assert_eq!(recovered.publish(&git, &rows, true)?.unwrap().0, 2);
    let mut wrong = rows.clone();
    wrong[0].actor = "b".repeat(64);
    assert!(Cursor::default().publish(&git, &wrong, true).is_err());
    drop(git);
    std::fs::write(dir.path().join("index.lock"), "unknown")?;
    assert!(Git::open(dir.path()).is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("index.lock"))?,
        "unknown"
    );
    Ok(())
}
async fn contract(url: &str) -> Result<()> {
    let data = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    let store = Store::connect(url, data.path().join("artifacts")).await?;
    store.migrate().await?;
    store.start_capture().await?;
    let change = PreferenceChange {
        scope: "about".into(),
        expected_revision: 0,
        changes: serde_json::json!({"usage_order":["x"]}),
    };
    let owner = "portolan-owner";
    assert!(
        store
            .update_preferences_as(
                owner,
                "stale",
                &change,
                None,
                Some(BlueprintCommit {
                    confirmation: None,
                    base: 2,
                    digest: "test"
                })
            )
            .await
            .is_err()
    );
    assert_eq!(
        store.preferences(owner, "about").await?.unwrap().revision,
        0
    );
    for _ in 0..2 {
        assert!(matches!(
            store
                .update_preferences_as(
                    owner,
                    "about-op",
                    &change,
                    None,
                    Some(BlueprintCommit {
                        confirmation: None,
                        base: 0,
                        digest: "test"
                    })
                )
                .await?,
            PreferenceResult::Applied(_)
        ));
    }
    let mirror = Mirror {
        git: Arc::new(Git::open(dir.path())?),
        store: store.clone(),
    };
    assert_eq!(store.portolan_history().await?.len(), 1);
    assert!(mirror.checkout("other").await?.1.is_empty());
    assert_eq!(mirror.checkout(owner).await?.1.len(), 1);
    let caller = operations::Caller {
        defaults_hub: None,
        owner,
        agent_session: Some("sess-a"),
    };
    let mut files = mirror.checkout(owner).await?.1;
    let doc = files.get_mut("preferences/about/preference.json").unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(doc)?;
    value["fields"]["usage_order"] = serde_json::json!(["y"]);
    *doc = serde_json::to_vec(&value)?;
    let reviewed = mirror.plan(&caller, files).await?;
    for _ in 0..2 {
        mirror.apply(&caller, &reviewed, "about-update").await?;
    }
    assert_eq!(store.portolan_history().await?.len(), 2);
    assert!(mirror.apply(&caller, &reviewed, "different").await.is_err());
    assert!(
        mirror
            .apply(
                &operations::Caller {
                    defaults_hub: None,
                    owner: "another",
                    agent_session: None
                },
                &reviewed,
                "about-update"
            )
            .await
            .is_err()
    );
    defaults_contract(&store).await?;
    assert!(!store.portolan_pending().await?.is_empty());
    let (shutdown, rx) = watch::channel(false);
    let (entered, started) = tokio::sync::oneshot::channel();
    let mut entered = Some(entered);
    let remote = tokio::spawn(push::drive(rx.clone(), move || {
        entered.take().unwrap().send(()).unwrap();
        std::future::pending()
    }));
    let exporter = tokio::spawn(mirror.clone().run(rx));
    started.await?;
    shutdown.send(true)?;
    tokio::time::timeout(Duration::from_secs(10), exporter).await???;
    tokio::time::timeout(Duration::from_secs(1), remote).await??;
    assert!(store.portolan_pending().await?.is_empty());
    assert_eq!(
        store.portolan_history().await?[2].commit_oid,
        mirror.git.head()?
    );
    assert!(
        store
            .update_preferences(owner, "closed", &change)
            .await
            .is_err()
    );
    Ok(())
}
#[tokio::test]
async fn sqlite_portolan() -> Result<()> {
    let dir = tempfile::tempdir()?;
    contract(&format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("db").display()
    ))
    .await
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_portolan() -> Result<()> {
    contract(&std::env::var("COWBOY_TEST_POSTGRES_URL")?).await
}
#[test]
fn stale_ref_lock_requires_exact_reconstruction() -> Result<()> {
    let root = tempfile::tempdir()?;
    let rows = [row(1, 50)];
    let git = Git::open(root.path())?;
    let mut tree = BTreeMap::new();
    extend(&mut tree, &rows)?;
    let oid = git.commit(&tree, &rows, None, true)?;
    let lock = root.path().join("refs/heads/portolan.lock");
    std::fs::write(&lock, format!("{oid}\n"))?;
    drop(git);
    let git = Git::open(root.path())?;
    let mut cursor = Cursor::default();
    assert_eq!(cursor.publish(&git, &rows, true)?.unwrap().2, oid);
    assert!(!lock.try_exists()?);
    std::fs::write(&lock, "ambiguous")?;
    assert!(cursor.publish(&git, &rows, true).is_err());
    assert_eq!(std::fs::read_to_string(lock)?, "ambiguous");
    Ok(())
}

async fn defaults_contract(store: &Store) -> Result<()> {
    use crate::store::portolan::defaults::Defaults;
    let agent = "codex";
    let values = [
        serde_json::json!({"memory":{"tools":true,"recall":false},"calls":{"enabled":true,"images":false,"self_images":false,"max_concurrent":2}}),
        serde_json::json!({"gpt_effort":"standard"}),
        serde_json::json!({"max_per_turn":3}),
    ];
    let save = |operation| Defaults {
        owner: "portolan-owner",
        agent,
        operation,
        expected: [0; 3],
        values: values.clone(),
        commit: None,
    };
    store.revise_defaults(save("default-first"), |_| {}).await?;
    assert!(
        store
            .revise_defaults(save("default-stale"), |_| panic!("published on conflict"))
            .await
            .is_err()
    );
    assert_eq!(store.defaults_revisions(agent).await?, [1; 3]);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn same_uid_cannot_reopen_controller_descriptors() -> Result<()> {
    use std::os::fd::AsRawFd;
    let initial = rustix::process::dumpable_behavior()?;
    let dir = tempfile::tempdir()?;
    protect_descriptors()?;
    let handle = std::fs::File::open(dir.path())?;
    let pid = std::process::id();
    let result = std::process::Command::new("sh")
        .args(["-c", r#"test ! -r "$1" && test ! -r "$2""#, "probe"])
        .arg(format!("/proc/{pid}/fd/{}", handle.as_raw_fd()))
        .arg(format!("/proc/{pid}/root"))
        .status();
    rustix::process::set_dumpable_behavior(initial)?;
    assert!(result?.success());
    Ok(())
}

#[test]
fn storage_failure_before_and_after_rename_keeps_range_recoverable() -> Result<()> {
    for (fault, published) in [("portolan.lock", false), ("refs/heads/main", true)] {
        let dir = tempfile::tempdir()?;
        let rows = [row(1, 500)];
        let git = Git::open(dir.path())?;
        let mut cursor = Cursor::default();
        git::FAULT.set(Some(fault));
        let failure = cursor.publish(&git, &rows, true).unwrap_err();
        assert_eq!(
            failure
                .downcast_ref::<std::io::Error>()
                .unwrap()
                .raw_os_error(),
            Some(libc::ENOSPC)
        );
        assert_eq!(cursor.offset, 0);
        let head = git.head()?;
        assert_eq!(head.is_some(), published);
        drop(git);
        let recovered = Git::open(dir.path())?;
        let mut replay = Cursor::default();
        let (first, last, hash) = replay.publish(&recovered, &rows, true)?.unwrap();
        assert_eq!((first, last), (1, 1));
        if let Some(previous) = head {
            assert_eq!(hash, previous);
        }
        assert!(replay.publish(&recovered, &rows, true)?.is_none());
    }
    Ok(())
}
