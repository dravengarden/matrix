use crate::store::{Store, fixtures::session, observed_sql as sql, session_marks::STATE_MARK};
use anyhow::Result;
use serde_json::json;

async fn pair() -> Result<(tempfile::TempDir, Store)> {
    let root = tempfile::tempdir()?;
    let store = Store::connect("sqlite::memory:", root.path().join("objects")).await?;
    store.migrate().await?;
    for id in ["marked", "plain"] {
        store.insert_session(&session(id)).await?;
    }
    store
        .execute_for_test(&format!(
            "INSERT INTO settings(key,value) VALUES('{STATE_MARK}marked','1')"
        ))
        .await?;
    Ok((root, store))
}

#[tokio::test]
async fn state_startup_preserves_tools_and_budget() -> Result<()> {
    let (_dir, s) = pair().await?;
    let tools = json!({"schema":1,"matrix":{"tools":false}});
    let budget = json!({"max_per_turn":1,"document":"obsolete"});
    for id in ["marked", "plain"] {
        s.put_setting(&format!("session_tools:{id}"), &tools)
            .await?;
        s.put_setting(&format!("session_turn_budget:{id}"), &budget)
            .await?;
    }
    s.migrate().await?;
    assert_eq!(s.get_setting("session_tools:marked").await?, Some(tools));
    assert_eq!(
        s.get_setting("session_turn_budget:marked").await?,
        Some(budget)
    );
    assert_eq!(
        s.get_setting("session_tools:plain").await?,
        Some(json!({"schema":1,"memory":{"tools":false}}))
    );
    assert_eq!(
        s.get_setting("session_turn_budget:plain").await?,
        Some(json!(null))
    );
    Ok(())
}

#[tokio::test]
async fn state_startup_does_not_resolve_moved_creations() -> Result<()> {
    let (_dir, s) = pair().await?;
    for id in ["marked", "plain"] {
        s.claim_creation(
            id,
            &json!({"pending":true,"session_id":id,"owner":"example"}),
        )
        .await?;
    }
    s.migrate().await?;
    assert_eq!(
        s.creation_receipt("marked").await?.unwrap()["pending"],
        true
    );
    assert_eq!(s.creation_receipt("plain").await?.unwrap()["status"], 409);
    Ok(())
}

#[tokio::test]
async fn state_startup_excludes_projection_repairs() -> Result<()> {
    let (_dir, s) = pair().await?;
    s.execute_for_test("DELETE FROM session_agent_segments")
        .await?;
    s.execute_for_test("UPDATE sessions SET agent_session_id='later'")
        .await?;
    s.migrate().await?;
    let pool = &s.sqlite().pool;
    let ids: Vec<String> = sql::query_scalar("SELECT session_id FROM session_agent_segments")
        .fetch_all(pool)
        .await?;
    assert_eq!(ids, ["plain"]);
    let repaired: Vec<String> =
        sql::query_scalar("SELECT session_id FROM session_agents WHERE agent_session_id='later'")
            .fetch_all(pool)
            .await?;
    assert_eq!(repaired, ["plain"]);
    s.execute_for_test("DELETE FROM session_agents").await?;
    s.migrate().await?;
    let present: Vec<String> = sql::query_scalar("SELECT session_id FROM session_agents")
        .fetch_all(pool)
        .await?;
    assert_eq!(present, ["plain"]);
    Ok(())
}

#[tokio::test]
async fn state_startup_skips_stale_catalog_input() -> Result<()> {
    let (_dir, s) = pair().await?;
    s.execute_for_test("PRAGMA foreign_keys=OFF").await?;
    s.execute_for_test("PRAGMA ignore_check_constraints=ON")
        .await?;
    s.execute_for_test("UPDATE sessions SET owner_user_id='example' WHERE id='marked'")
        .await?;
    s.put_setting("session_mcp_bindings:marked", &json!({}))
        .await?;
    s.execute_for_test("UPDATE settings SET value='{' WHERE key='session_mcp_bindings:marked'")
        .await?;
    s.migrate().await?;
    Ok(())
}

#[tokio::test]
async fn state_startup_unreadable_ledger_preserves_the_existing_hold() -> Result<()> {
    let (dir, s) = pair().await?;
    let floor = dir.path().join("floor");
    let unreadable = Some(dir.path().join("missing"));
    s.settle_session_marks(unreadable.clone(), Some(&floor))
        .await?;
    assert!(s.every_session_held().is_none());
    std::fs::write(&floor, r#"{"schema":1,"readerSchema":13}"#)?;
    s.settle_session_marks(unreadable.clone(), Some(&floor))
        .await?;
    assert!(s.every_session_held().is_some());
    assert!(
        s.load_restore_index()
            .await?
            .iter()
            .any(|r| r.meta.id == "plain")
    );
    s.release_every_session(&json!({"by":"operator"})).await?;
    s.settle_session_marks(unreadable, Some(&floor)).await?;
    assert!(s.every_session_held().is_none());
    Ok(())
}
