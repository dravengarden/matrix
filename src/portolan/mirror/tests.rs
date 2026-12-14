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
    let manifest = if url.starts_with("sqlite") {
        include_str!("../sqlite.txt")
    } else {
        include_str!("../postgres.txt")
    };
    let actual = store
        .portolan_catalog()
        .await?
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let expected = manifest
        .lines()
        .map(String::from)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        actual.symmetric_difference(&expected).collect::<Vec<_>>(),
        Vec::<&String>::new()
    );
    store
        .start_capture(
            validate_projection,
            prior_defaults,
            Some("abababababababababababababababab"),
            false,
        )
        .await?;
    let change = PreferenceChange {
        scope: "about".into(),
        expected_revision: 0,
        changes: serde_json::json!({"usage_order":["x"]}),
    };
    let owner = "abababababababababababababababab";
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
        shutdown: Default::default(),
        git: Arc::new(Git::open(dir.path())?),
        store: store.clone(),
    };
    assert_eq!(store.portolan_history().await?.len(), 1);
    assert!(mirror.checkout("other").await?.1.is_empty());
    assert_eq!(mirror.checkout(owner).await?.1.len(), 1);
    let main = dir.path().join("refs/heads/main");
    let oid = mirror.git.head()?.unwrap();
    let object = dir.path().join("objects").join(&oid[..2]).join(&oid[2..]);
    let intact = std::fs::read(&object)?;
    for damaged in [
        b"invalid zlib stream".as_slice(),
        &intact[..intact.len() - 1],
    ] {
        std::fs::write(&object, damaged)?;
        assert!(mirror.checkout(owner).await.is_err());
        assert!(store.exporter_state().1);
        std::fs::write(&object, &intact)?;
        mirror.scheduled().await?;
        assert!(!store.exporter_state().1);
    }
    let saved = std::fs::read(&main)?;
    std::fs::write(&main, "corrupt")?;
    assert!(mirror.checkout(owner).await.is_err());
    assert!(store.exporter_state().1);
    std::fs::write(&main, saved)?;
    assert_eq!(mirror.checkout(owner).await?.1.len(), 1);
    assert!(!store.exporter_state().1);
    let caller = operations::Caller {
        services: None,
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
                    services: None,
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
    captured_writers(&mirror, owner).await?;
    bounded_plan(&mirror, owner).await?;
    approval_contract(&store, owner).await?;
    skills_removal(&mirror, owner).await?;
    defaults_contract(&store).await?;
    notification_contract(&mirror, owner).await?;
    store
        .revise_defaults(
            crate::store::portolan::defaults::Defaults {
                agent: "codex",
                owner,
                operation: "same",
                expected: [1; 3],
                values: {
                    let mut v = test_defaults("codex");
                    v[2]["max_per_turn"] = 2.into();
                    v
                },
                commit: None,
            },
            |_| {},
        )
        .await?;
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
    {
        let _locked = store.config_barrier(false).await;
        assert!(
            tokio::time::timeout(Duration::from_secs(1), mirror.checkout(owner))
                .await?
                .is_err()
        );
    }
    assert!(store.portolan_pending().await?.is_empty());
    assert_eq!(
        store.portolan_history().await?.last().unwrap().commit_oid,
        mirror.git.head()?
    );
    assert!(
        store
            .update_preferences(owner, "closed", &change)
            .await
            .is_err()
    );
    let resumed = Store::connect(url, data.path().join("resumed")).await?;
    resumed.suspend_capture().await?;
    assert!(
        resumed
            .start_capture(validate_projection, prior_defaults, Some(owner), false)
            .await
            .is_err()
    );
    resumed
        .start_capture(validate_projection, prior_defaults, Some(owner), true)
        .await?;
    assert!(resumed.portolan_pending().await?.is_empty());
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
    let mut values = test_defaults(agent);
    values[2]["max_per_turn"] = 2.into();
    let save = |operation| Defaults {
        owner: "abababababababababababababababab",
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
    for values in [
        test_defaults(agent),
        std::array::from_fn(|_| serde_json::Value::Null),
    ] {
        assert!(
            store
                .revise_defaults(
                    Defaults {
                        expected: [1; 3],
                        values,
                        ..save("widen")
                    },
                    |_| panic!("published widening")
                )
                .await
                .is_err()
        );
    }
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
    for (fault, published) in [
        ("partial-object", false),
        ("portolan.lock", false),
        ("refs/heads/main", true),
    ] {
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

fn prior_defaults(agent: &str, values: [serde_json::Value; 3]) -> [serde_json::Value; 3] {
    if values[0].is_null() {
        test_defaults(agent)
    } else {
        values
    }
}
fn test_defaults(_: &str) -> [serde_json::Value; 3] {
    let mut values = [
        serde_json::json!({"memory":{"tools":true,"recall":false},"calls":{"enabled":true,"images":false,"self_images":false,"max_concurrent":2}}),
        serde_json::json!({"gpt_effort":"standard"}),
        serde_json::json!({"max_per_turn":3}),
    ];
    values[2]["document"] = crate::managed_calls::canonical_digest(&values[0]).into();
    values
}

async fn captured_writers(mirror: &Mirror, owner: &str) -> Result<()> {
    let store = &mirror.store;
    let initial = store.portolan_history().await?.len();
    for actor in [None, Some("sess-a")] {
        for (scope, changes) in [
            ("trash", serde_json::json!({"retention_days":1})),
            (
                "context_rollover",
                serde_json::json!({"min_context_tokens":8000}),
            ),
        ] {
            let request = PreferenceChange {
                scope: scope.into(),
                expected_revision: 0,
                changes,
            };
            assert!(matches!(
                store
                    .update_preferences_as(owner, "bypass", &request, actor, None)
                    .await?,
                PreferenceResult::Invalid(_)
            ));
        }
    }
    let agent = serde_json::from_value(serde_json::json!({
        "runtime":"codex","backend_id":"codex.openai","account_id":"a","model":"m","effort":"low",
        "override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false
    }))?;
    assert!(
        store
            .create_agent(owner, "changeme", &agent, None)
            .await
            .is_err()
    );
    assert_eq!(store.portolan_history().await?.len(), initial);
    let id = store.create_agent(owner, "Valid", &agent, None).await?;
    let path = format!("agents/{id}/agent.json");
    assert!(mirror.checkout(owner).await?.1.contains_key(&path));
    store
        .revise_agent(owner, &id, 1, "Valid", &agent, true)
        .await?;
    assert!(!mirror.checkout(owner).await?.1.contains_key(&path));
    Ok(())
}
async fn notification_contract(mirror: &Mirror, owner: &str) -> Result<()> {
    use crate::store::task_notifications::StoredSubscription;
    let store = &mirror.store;
    let mut sub = StoredSubscription {
        endpoint_sha256: "aa".repeat(32),
        owner_user_id: owner.into(),
        endpoint: "https://example.invalid".into(),
        p256dh: "a".into(),
        auth: "b".into(),
        preferences: "{}".into(),
    };
    store.upsert_web_push_subscription(&sub, None, 1).await?;
    store
        .upsert_automation_push_settings(
            &sub.endpoint_sha256,
            owner,
            Some(2),
            Some(false),
            None,
            None,
            2,
        )
        .await?;
    let mut files = mirror.checkout(owner).await?.1;
    let path = files
        .keys()
        .find(|k| k.starts_with("notifications/"))
        .unwrap()
        .clone();
    let mut doc: serde_json::Value = serde_json::from_slice(&files[&path])?;
    doc["fields"]["completed"] = true.into();
    files.insert(path.clone(), serde_json::to_vec(&doc)?);
    let caller = operations::Caller {
        owner,
        services: None,
        agent_session: None,
        defaults_hub: None,
    };
    let review = mirror.plan(&caller, files).await?;
    sub.p256dh = "replacement".into();
    store.upsert_web_push_subscription(&sub, None, 3).await?;
    assert!(
        mirror
            .apply(&caller, &review, "old-generation")
            .await
            .is_err()
    );
    assert!(
        !store
            .remove_web_push_subscription_if_generation(&sub.endpoint_sha256, 1)
            .await?
    );
    assert!(mirror.checkout(owner).await?.1.contains_key(&path));
    store
        .remove_web_push_subscription(&sub.endpoint_sha256)
        .await?;
    assert!(!mirror.checkout(owner).await?.1.contains_key(&path));
    Ok(())
}

async fn approval_contract(store: &Store, owner: &str) -> Result<()> {
    use crate::store::{
        ProductUser, ProductUserSession,
        portolan::{
            Confirmation,
            authorization::{Request, authorized},
        },
    };
    let now = chrono::Utc::now().timestamp_millis();
    store
        .insert_user(&ProductUser {
            id: owner.into(),
            username: "portolan".into(),
            password_algo: "none".into(),
            password_hash: "unavailable".into(),
            created_at_ms: now,
            updated_at_ms: now,
            disabled_at_ms: None,
        })
        .await?;
    let session = ProductUserSession {
        token_hash: "f".repeat(64),
        session_id: "portolan-test-session".into(),
        user_id: owner.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        created_at_ms: now,
        expires_at_ms: now + 60000,
        last_seen_at_ms: now,
        user_agent: None,
        passkey_verified_at_ms: None,
        primary_authenticated_at_ms: now,
        primary_auth_method: None,
        revoked_at_ms: None,
        revoke_reason: None,
        auth_provider_id: Some("cardea".into()),
        auth_issuer: None,
        auth_subject: None,
        auth_sid: None,
        id_token_ciphertext: None,
    };
    store.insert_user_session(&session).await?;
    for (operation, allowed, proof, expected, success) in [
        ("login", true, None, 0, false),
        ("revoked", false, Some("p"), 0, false),
        ("expires", true, Some("p"), 0, false),
        ("approved", true, Some("p"), 0, true),
        ("reused", true, Some("p"), 1, false),
    ] {
        let expires_ms = if operation == "expires" {
            chrono::Utc::now().timestamp_millis() + 30
        } else {
            now + 30000
        };
        let change = PreferenceChange {
            scope: "trash".into(),
            expected_revision: expected,
            changes: serde_json::json!({"retention_days":20-expected}),
        };
        use crate::store::portolan::authorization::Purpose;
        let (purpose, digest) = if store.capture_active().await {
            (Purpose::Blueprint, operation.to_string())
        } else {
            (
                Purpose::Preference,
                crate::store::preferences::approval_digest(
                    owner,
                    &session.session_id,
                    operation,
                    &change,
                )?,
            )
        };
        let request = Request {
            purpose,
            session: session.clone(),
            proof: proof.map(String::from),
            proof_expires_ms: Some(expires_ms),
            current: Box::new(move || {
                // Stall the transactional authorization check past expiry.
                if operation == "expires" {
                    std::thread::sleep(Duration::from_millis(40));
                }
                allowed
            }),
            registry_revision: None,
            digest: digest.clone(),
        };
        let confirmation = Some(Confirmation {
            owner,
            digest: &digest,
            session: &session,
            expires_ms,
        });
        let commit = BlueprintCommit {
            base: store.portolan_history().await?.len() as i64,
            digest: &digest,
            confirmation,
        };
        let result = authorized(
            request,
            store.update_preferences_as(owner, operation, &change, None, Some(commit)),
        )
        .await;
        assert_eq!(
            matches!(result, Ok(PreferenceResult::Applied(_))),
            success,
            "{operation}"
        );
    }
    assert_eq!(
        store.preferences(owner, "trash").await?.unwrap().revision,
        1
    );
    Ok(())
}

async fn skills_removal(mirror: &Mirror, owner: &str) -> Result<()> {
    let defaults = crate::store::preferences::skills::defaults();
    for (revision, group) in [
        (0, defaults["delegation"].clone()),
        (1, serde_json::Value::Null),
    ] {
        let change = PreferenceChange {
            scope: "skills".into(),
            expected_revision: revision,
            changes: serde_json::json!({"delegation":group}),
        };
        let result = mirror
            .store
            .update_preferences(owner, &format!("skills-{revision}"), &change)
            .await?;
        assert!(matches!(result, PreferenceResult::Applied(_)));
        let files = mirror.checkout(owner).await?.1;
        assert_eq!(
            files.contains_key("preferences/skills/preference.json"),
            revision == 0
        );
    }
    Ok(())
}

#[test]
fn failed_object_and_unrelated_orphan_do_not_block_live_retry() -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::tempdir()?;
    let git = Git::open(dir.path())?;
    let _writer = git.serial.lock().unwrap();
    let mut cursor = Cursor::default();
    git::FAULT.set(Some("partial-object"));
    assert!(cursor.publish(&git, &[row(1, 1)], true).is_err());
    for entry in std::fs::read_dir(dir.path())? {
        assert!(!entry?.file_name().to_string_lossy().ends_with(".tmp"));
    }
    let orphan = dir.path().join(format!(".portolan-{}.tmp", "0".repeat(40)));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&orphan)?;
    assert!(cursor.publish(&git, &[row(1, 2)], true)?.is_some());
    assert!(!orphan.try_exists()?);
    Ok(())
}

#[tokio::test]
async fn bounded_widening_and_single_use_are_independent_of_capture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
    store.migrate().await?;
    approval_contract(&store, "abababababababababababababababab").await?;
    let owner = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
    for (scope, changes) in [
        ("trash", serde_json::json!({"retention_days":1})),
        (
            "context_rollover",
            serde_json::json!({"min_context_tokens":8000}),
        ),
        ("doc_translation", serde_json::json!({"enabled":true})),
        ("skills", serde_json::json!({"review":null})),
    ] {
        let change = PreferenceChange {
            scope: scope.into(),
            expected_revision: 0,
            changes,
        };
        for actor in [None, Some("session")] {
            assert_eq!(
                store
                    .update_preferences_as(owner, scope, &change, actor, None)
                    .await?,
                PreferenceResult::Invalid("step_up_required")
            );
        }
    }
    assert!(store.portolan_history().await?.is_empty());
    Ok(())
}

async fn bounded_plan(mirror: &Mirror, owner: &str) -> Result<()> {
    let mut caller = operations::Caller {
        owner,
        agent_session: None,
        services: None,
        defaults_hub: None,
    };
    let files = |id: &str, fields: serde_json::Value| {
        let doc = serde_json::json!({"version":1,"kind":"preferences","id":id,"fields":fields});
        BTreeMap::from([(
            format!("preferences/{id}/preference.json"),
            doc.to_string().into_bytes(),
        )])
    };
    for (id, fields) in [
        (
            "doc-translation",
            serde_json::json!({"model":"other-model"}),
        ),
        (
            "context-rollover",
            serde_json::json!({"min_context_tokens":8000}),
        ),
        ("skills", serde_json::json!({"review":null})),
    ] {
        let input = files(id, fields);
        compiler::validate(&input)?;
        assert!(mirror.plan(&caller, input).await.is_err());
    }
    assert!(
        compiler::validate(&files(
            "doc-translation",
            serde_json::json!({"base_url":"https://example.org"})
        ))
        .is_err()
    );
    let disable = PreferenceChange {
        scope: "context_rollover".into(),
        expected_revision: 0,
        changes: serde_json::json!({"enabled":false}),
    };
    assert!(matches!(
        mirror
            .store
            .update_preferences(owner, "disable-rollover", &disable)
            .await?,
        PreferenceResult::Applied(_)
    ));
    let restore = files("context-rollover", serde_json::json!({"enabled":true}));
    let review = mirror.plan(&caller, restore.clone()).await?;
    assert!(review.plan().requires_step_up);
    assert!(
        mirror
            .apply(&caller, &review, "no-confirmation")
            .await
            .is_err()
    );
    caller.agent_session = Some("session");
    assert!(mirror.plan(&caller, restore).await.is_err());
    Ok(())
}
