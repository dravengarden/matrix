use super::*;
use crate::store::{Keep, managed_calls::rules};

async fn reopen(path: &Path) -> Result<(Store, Host)> {
    let url = format!("sqlite://{}", path.join("main.sqlite").display());
    let store = Store::connect(&url, path.join("artifacts")).await?;
    store.migrate().await?;
    let host = calls_beside(path, Some(&store)).await?;
    Ok((store, host))
}

pub(super) async fn with_queue(path: &Path) -> Result<(Store, Host)> {
    let (store, host) = if path.join("main.sqlite").exists() {
        reopen(path).await?
    } else {
        let store = main_store(path).await?;
        let host = calls_beside(path, Some(&store)).await?;
        (store, host)
    };
    store
        .prepare_call_outbox_for_test(path, host.ledger())
        .await?;
    Ok((store, host))
}

async fn ending(host: &Host, store: &Store, parent: &str) -> Result<(Record, Record)> {
    let (record, request) = managed_call([parent, "end", "child", "request"], "look", true, 1);
    let owner = store.call_notification_owner(parent).await?;
    let new = Call::Admit(Box::new(Admit {
        record: record.clone(),
        request,
        owner_turn: None,
        owner,
        clear_generation: 0,
        approval: None,
    }));
    say(host, "new", "end", &new).await?;
    let failed = managed_call_in(&record, Phase::Failed, 2);
    Ok((record, failed))
}

#[tokio::test]
async fn single_queue_system_parent_has_no_push() -> Result<()> {
    for parent in ["a", "b"] {
        let dir = tempdir()?;
        let store = main_store(dir.path()).await?;
        store
            .execute_for_test("UPDATE sessions SET system=TRUE WHERE id='a'")
            .await?;
        assert_eq!(
            store.managed_call_parent_owner("a").await?.as_deref(),
            Some("owner")
        );
        let (record, request) = managed_call([parent, "main", "other", "other"], "look", true, 1);
        store.admit_managed_call(&record, &request).await?;
        let failed = managed_call_in(&record, Phase::Failed, 2);
        assert!(store.advance_managed_call(&record, &failed).await?);
        assert!(store.due_intents(i64::MAX, 10).await?.is_empty());
        let host = calls_beside(dir.path(), Some(&store)).await?;
        store
            .prepare_call_outbox_for_test(dir.path(), host.ledger())
            .await?;
        let (old, end) = ending(&host, &store, parent).await?;
        say(&host, "finish", "end", &advance(&old, &[end])).await?;
        assert!(row(&host, "end").unwrap().record.state.terminal());
        assert_eq!(
            host.scalar("SELECT count(*) FROM core_calls_occurrences"),
            0
        );
        assert_eq!(host.scalar("SELECT count(*) FROM core_outbox_intents"), 0);
        host.shutdown().await?;
    }
    Ok(())
}

#[tokio::test]
async fn single_queue_hold_until_choice() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path();
    let (store, host) = with_queue(path).await?;
    let hold = store.hold_notices()?;
    store
        .move_notices_for_test(&hold, path, host.ledger(), &path.join("test-outbox-floor"))
        .await?;
    drop(hold);
    let (old, end) = ending(&host, &store, "a").await?;
    store.execute_for_test("UPDATE agent_api_operations SET request_hash='moved:old' WHERE owner_user_id='matrix.moved' AND operation_id='outbox'").await?;
    assert!(store.locate_outbox(path, host.ledger()).await.is_err());
    let command = advance(&old, std::slice::from_ref(&end));
    for op in ["finish", "repeat"] {
        let reply = say(&host, op, "end", &command).await?;
        assert!(matches!(reply,call_actor::Reply::Refused { code } if code=="awaiting_outbox"));
    }
    assert_eq!(row(&host, "end").unwrap().record.revision, old.revision);
    assert_eq!(
        host.scalar("SELECT count(*) FROM deliveries WHERE kind='wake'"),
        1
    );
    assert_eq!(host.scalar("SELECT count(*) FROM messages"), 0);
    assert_eq!(host.scalar("SELECT count(*) FROM core_outbox_intents"), 0);
    host.shutdown().await?;
    drop((host, store));

    let (store, host) = reopen(path).await?;
    store.may_write_outbox_for_test();
    assert!(store.locate_outbox(path, host.ledger()).await.is_err());
    // Waiting for a decision must not park the original delivery.
    host.deliver_due().await?;
    assert_eq!(
        host.scalar("SELECT attempts FROM deliveries WHERE kind='wake'"),
        0
    );
    let choice = store
        .outbox_difference()
        .await?
        .context("no restore choice")?;
    let denied = store
        .settle_outbox(Keep::Main, choice["accept"].as_str().unwrap())
        .await;
    assert!(denied.unwrap_err().to_string().contains("WORK"));
    store
        .settle_outbox(Keep::Home, choice["accept"].as_str().unwrap())
        .await?;
    Forward::default().bring(&host, "kind='wake'")?;
    settle(&host).await?;
    assert!(row(&host, "end").unwrap().record == end);
    host.shutdown().await?;
    drop((host, store));
    let (store, host) = reopen(path).await?;
    store.locate_outbox(path, host.ledger()).await?;
    assert!(row(&host, "end").unwrap().record == end);
    assert_eq!(
        say(&host, "again", "end", &command).await?,
        call_actor::Reply::Stale
    );
    settle(&host).await?;
    assert_eq!(
        host.scalar("SELECT count(*) FROM core_calls_occurrences"),
        0
    );
    assert_eq!(host.scalar("SELECT count(*) FROM core_outbox_intents"), 1);
    assert_eq!(store.due_intents(i64::MAX, 10).await?.len(), 1);
    assert_eq!(host.scalar("SELECT count(*) FROM core_notices_rows"), 1);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn single_queue_one_commit() -> Result<()> {
    for duplicate in [false, true] {
        let dir = tempdir()?;
        let (store, host) = with_queue(dir.path()).await?;
        let (old, end) = ending(&host, &store, "a").await?;
        let occurrence = rules::occurrence(&end).unwrap();
        if duplicate {
            store.record_occurrence(&occurrence, 17).await?;
        } else {
            let db = Connection::open(dir.path().join("home.sqlite3"))?;
            db.execute_batch("CREATE TRIGGER refuse_push BEFORE INSERT ON core_outbox_intents BEGIN SELECT RAISE(ABORT,'no push'); END")?;
            let result = say(
                &host,
                "failed",
                "end",
                &advance(&old, std::slice::from_ref(&end)),
            )
            .await;
            assert!(format!("{:#}", result.unwrap_err()).contains("no push"));
            assert!(row(&host, "end").unwrap().record == old);
            assert_eq!(host.scalar("SELECT count(*) FROM messages"), 0);
            db.execute_batch("DROP TRIGGER refuse_push")?;
        }
        say(
            &host,
            "finish",
            "end",
            &advance(&old, std::slice::from_ref(&end)),
        )
        .await?;
        assert!(row(&host, "end").unwrap().record == end);
        assert_eq!(
            host.scalar("SELECT count(*) FROM core_calls_occurrences"),
            0
        );
        let due = store.due_intents(i64::MAX, 10).await?;
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].dedupe_key, occurrence.dedupe_key);
        if duplicate {
            assert_eq!(
                host.scalar("SELECT created_at_ms FROM core_outbox_intents"),
                17
            );
        }
        host.shutdown().await?;
    }
    Ok(())
}
