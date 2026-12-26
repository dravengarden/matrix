//! What the ledger says of the conversations that the outbox wants to delete.
use super::*;
use crate::{
    actor_ledger::{CoreTx, HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass},
    session_rows::SessionTables,
    store::session_lineage::moved_purge::fixtures,
};

/// A session whose binding is in the ledger can be missing in the rows of the main Store,
/// or have another agent there. Its conversations stay at the Provider.
#[tokio::test(flavor = "multi_thread")]
async fn the_ledger_says_too_who_uses_a_conversation() {
    let (dir, store) = test_sqlite_store().await;
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let mut rows = Vec::new();
    for id in ["gone", "claimed", "child"] {
        let session = agy_session(id, &account);
        store.insert_session(&session).await.unwrap();
        let root = uuid::Uuid::new_v4().to_string();
        let set = store.update_agent_session_id(id, Some(&root));
        set.await.unwrap();
        store.delete_session(id).await.unwrap();
        let machine = &session.machine_id;
        let operation = purge_operation_id(machine, "antigravity", account.as_str(), id, &root);
        rows.push((operation, root));
    }
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 3);
    let (gone, claimed, child) = (&rows[0], &rows[1], &rows[2]);
    let mut now = Utc::now().timestamp_millis() + 1_000;
    let claim = async |row: &(String, String), now| {
        let claim = store.claim_native_conversation_purge(&row.0, now, 1).await;
        claim.unwrap()
    };
    let is_claimed = |claim| matches!(claim, NativeConversationPurgeClaim::Claimed { .. });
    assert!(is_claimed(claim(claimed, now).await));

    // The main Store knows this one with another Provider.
    let named = &child.1;
    let other = crate::store::fixtures::session("other");
    store.insert_session(&other).await.unwrap();
    let event = Envelope {
        session_id: "other".to_owned(),
        seq: 1,
        cmid: None,
        event: Event::Update {
            update: serde_json::json!({"sessionUpdate": crate::transcript_anchors::SUBAGENT_UPDATE, "sessionId": named}),
        },
    };
    let batch = [event];
    let cursors = std::collections::HashMap::new();
    let stored = store.upsert_event_batch_with_anchors(&batch, &cursors, &[], &[]);
    stored.await.unwrap();

    // Without the ledger nobody can say it.
    let mark = async |on: bool| {
        store
            .execute_for_test(if on {
                "INSERT INTO settings(key,value) VALUES('session_ledger:session:x','{}')"
            } else {
                "DELETE FROM settings WHERE key='session_ledger:session:x'"
            })
            .await
            .unwrap();
    };
    mark(true).await;
    now += DEFERRED_RECHECK_MS + 60_000;
    for row in [gone, claimed] {
        assert!(!is_claimed(claim(row, now).await));
    }
    mark(false).await;

    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer = HomeWriter::open(dir.path(), 10, 1024, Startup::Live, evidence);
    let ledger = Ledger::start(writer.unwrap());
    ledger.install_core::<SessionTables>().unwrap();
    let natives = [gone.1.clone(), claimed.1.clone()];
    let put = move |tx: &CoreTx<'_, SessionTables>| {
        for (id, native) in ["other", "far"].into_iter().zip(&natives) {
            let state = fixtures::State {
                machine: "any",
                cwd: "/work",
                source: "",
                native,
            };
            fixtures::put(tx, id, &state)?;
        }
        Ok(())
    };
    ledger.core(WriteClass::Control, put).await.unwrap();
    store.open_session_ledger(&ledger);
    now += DEFERRED_RECHECK_MS + 60_000;
    // One that has reached a Machine before stays claimed, and nobody asks it again.
    for row in &rows {
        let answer = claim(row, now).await;
        assert!(!is_claimed(answer.clone()), "{answer:?}");
    }

    let end = |tx: &CoreTx<'_, SessionTables>| {
        for id in ["other", "far"] {
            crate::session_binding::rows::forget(tx, id)?;
            crate::session_details::rows::forget(tx, id)?;
        }
        Ok(())
    };
    ledger.core(WriteClass::Control, end).await.unwrap();
    now += DEFERRED_RECHECK_MS + 60_000;
    for row in &rows {
        assert!(is_claimed(claim(row, now).await));
    }
}
