use anyhow::Result;
use serde_json::{Value, json};

use matrix_store::{
    model::{SessionMeta, settings_keys as keys},
    session_binding::{Binding, COLUMNS, Change, Login, Release, SETTINGS, Target},
    session_import,
    store::{Store, fixtures::session},
};

const ACCOUNT: &str = "8b9e4b2e-5e0c-4f43-9d3a-0c4a2b1f7d10";

async fn store(dir: &std::path::Path) -> Result<Store> {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.into()).await?;
    store.migrate().await?;
    Ok(store)
}

async fn read(store: &Store) -> Binding {
    store.session_binding("s").await.unwrap().unwrap()
}

fn key(prefix: &str) -> String {
    format!("{prefix}s")
}

/// Every listed column and setting is read, and the move of the queue leaves each
/// of them here.
#[tokio::test]
async fn every_field_of_the_binding_is_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(dir.path()).await?;
    assert_eq!(store.session_binding("s").await?, None);
    store.insert_session(&session("s")).await?;
    let mut before = read(&store).await;
    for column in COLUMNS {
        let stays = session_import::COLUMNS
            .iter()
            .any(|(name, kind)| name == column && *kind == session_import::Column::Stays);
        assert!(stays, "{column}");
        let value = match *column {
            "provider_auth_generation" => "7",
            "provider_behavior" | "execution_binding" | "colocated_failure" => {
                "'{\"any\":\"value\"}'"
            }
            _ => "'other'",
        };
        let change = format!("UPDATE sessions SET {column}={value} WHERE id='s'");
        store.execute_for_test(&change).await?;
        let after = read(&store).await;
        assert_ne!(after, before, "{column}");
        before = after;
    }
    for prefix in SETTINGS {
        assert!(session_import::SETTINGS.iter().any(|(name, kind)| {
            name == prefix && !matches!(kind, session_import::Setting::Moves(_))
        }));
        store.put_setting(&key(prefix), &json!(["other"])).await?;
        let after = read(&store).await;
        assert_ne!(after, before, "{prefix}");
        before = after;
    }
    Ok(())
}

fn meta(named: bool, (version, digest): (&str, &str), login: Option<u64>) -> SessionMeta {
    let mut meta = session("s");
    if named {
        meta.provider_account_id = ACCOUNT.to_string().try_into().unwrap();
    }
    meta.provider_version = version.into();
    meta.provider_generation_digest = digest.into();
    meta.provider_auth_generation = login;
    meta
}

fn release((version, digest): (&str, &str)) -> Release {
    Release {
        version: Some(version.into()),
        digest: Some(digest.into()),
        behavior: None,
    }
}

const fn target((version, digest): (&'static str, &'static str)) -> Target<'static> {
    Target { version, digest }
}

fn login(named: bool, generation: Option<u64>) -> Login {
    if named {
        Login::Generation(generation.map(|one| i64::try_from(one).unwrap()))
    } else {
        Login::Default
    }
}

/// Today's statements and the rule say the same, and store the same.
async fn agree(store: &Store, applied: bool, before: &Binding, change: Change<'_>, case: &str) {
    let expected = before.changed(change);
    assert_eq!(expected.is_some(), applied, "{case}");
    assert_eq!(
        &read(store).await,
        expected.as_ref().unwrap_or(before),
        "{case}"
    );
}

const OLD: (&str, &str) = ("1", "one");
const NEW: (&str, &str) = ("2", "two");
const ELSE: (&str, &str) = ("3", "three");

async fn fresh(
    named: bool,
    pin: (&str, &str),
    record: Option<&Value>,
) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path()).await.unwrap();
    store
        .insert_session(&meta(named, pin, Some(4)))
        .await
        .unwrap();
    if let Some(record) = record {
        let key = key(keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX);
        store.put_setting(&key, record).await.unwrap();
    }
    (dir, store)
}

#[tokio::test]
async fn a_reload_changes_the_binding_as_the_statements_do() {
    let rollback_key = key(keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX);
    let stored = json!({"operation_id": "earlier"});
    let record = json!({"operation_id": "op"});
    for named in [true, false] {
        for generation in [Some(4), Some(5), None] {
            for rollback in [None, Some(&record)] {
                let case = format!("{named} {generation:?} {rollback:?}");
                let (_dir, store) = fresh(named, OLD, Some(&stored)).await;
                let before = read(&store).await;
                let next = meta(named, NEW, generation);
                let setting = rollback.map(|value| (rollback_key.as_str(), value));
                let applied = store.reload_provider_with_rollback(&next, setting).await;
                let change = Change::Reload {
                    release: release(NEW),
                    login: login(named, generation),
                    rollback: rollback.cloned(),
                };
                agree(&store, applied.unwrap(), &before, change, &case).await;
            }
        }
    }
}

#[tokio::test]
async fn an_undo_changes_the_binding_as_the_statements_do() {
    let stored = json!({"operation_id": "op"});
    for named in [true, false] {
        for generation in [Some(4), Some(5)] {
            for pin in [OLD, NEW, ELSE, ("1", "two")] {
                let case = format!("{named} {generation:?} {pin:?}");
                let (_dir, store) = fresh(named, pin, Some(&stored)).await;
                let before = read(&store).await;
                let back = meta(named, OLD, generation);
                let applied = store.rollback_provider_reload(&back, NEW.0, NEW.1).await;
                let change = Change::Undo {
                    release: release(OLD),
                    target: target(NEW),
                    login: login(named, generation),
                };
                agree(&store, applied.unwrap(), &before, change, &case).await;
            }
        }
    }
}

#[tokio::test]
async fn a_stop_is_recorded_as_the_statements_do() {
    let rollback_key = key(keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX);
    let record = |operation: &str, phase: Value, stop: Value| {
        json!({"operation_id": operation, "target_version": NEW.0, "target_digest": NEW.1,
            "phase": phase, "stop_command_id": stop})
    };
    let other_target = json!({"operation_id": "op", "target_version": "3",
        "target_digest": NEW.1});
    let next = record("op", json!("stop_attempted"), json!("stop"));
    let mut outcomes = [0; 2];
    for pin in [NEW, OLD] {
        for stored in [
            None,
            Some(json!("no object")),
            Some(other_target.clone()),
            Some(record("op", Value::Null, Value::Null)),
            Some(record("op", json!("before_stop_attempt"), Value::Null)),
            Some(record("", json!("before_stop_attempt"), Value::Null)),
            Some(record("another", json!("before_stop_attempt"), Value::Null)),
            Some(record("op", json!("stop_attempted"), json!("stop"))),
            Some(record("op", json!("stop_attempted"), json!("another"))),
            Some(record("op", json!("unknown"), json!("stop"))),
        ] {
            for operation in ["op", ""] {
                let case = format!("{pin:?} {stored:?} {operation}");
                let (_dir, store) = fresh(true, pin, stored.as_ref()).await;
                let before = read(&store).await;
                let applied = store
                    .mark_reload_stop_attempted("s", &rollback_key, operation, NEW.0, NEW.1, &next)
                    .await
                    .unwrap();
                outcomes[usize::from(applied)] += 1;
                let change = Change::StopAttempted {
                    operation,
                    target: target(NEW),
                    rollback: next.clone(),
                };
                agree(&store, applied, &before, change, &case).await;
            }
        }
    }
    assert!(outcomes.iter().all(|count| *count > 0), "{outcomes:?}");
}

#[tokio::test]
async fn a_native_id_changes_the_binding_as_the_statements_do() -> Result<()> {
    let (_dir, store) = fresh(true, OLD, None).await;
    for id in [Some("one"), Some("two"), None] {
        let before = read(&store).await;
        store.update_agent_session_id("s", id).await?;
        let change = Change::Native(id.map(str::to_owned));
        agree(&store, true, &before, change, &format!("{id:?}")).await;
    }
    Ok(())
}
