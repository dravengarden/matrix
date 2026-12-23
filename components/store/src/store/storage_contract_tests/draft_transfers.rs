use super::{Store, session, test_support};
use crate::model::QueuedMessage;
use crate::store::draft_documents::{Answered, Known, OpenTransfer};

fn row(id: &str) -> QueuedMessage {
    serde_json::from_value(serde_json::json!({"id": id, "text": id})).unwrap()
}

/// Write this answer and these drafts, and give back what was known before.
async fn answer(
    store: &Store,
    transfer: &str,
    record: &str,
    ended: bool,
    drafts: Option<&str>,
) -> anyhow::Result<Known> {
    let lists = drafts.map(|id| (Vec::new(), vec![row(id)]));
    let decide = |known: Known| {
        Ok(Answered {
            record: Some(record.into()),
            ended,
            lists,
            reply: known,
        })
    };
    store.answer_draft_transfer("s", transfer, decide).await
}

async fn drafts(store: &Store) -> Vec<String> {
    let sessions = store.load_all().await.unwrap();
    let s = sessions.into_iter().find(|row| row.meta.id == "s").unwrap();
    s.drafts.into_iter().map(|row| row.id).collect()
}

async fn an_answer_and_the_drafts_change_together(store: &Store) {
    store.insert_session(&session("s")).await.unwrap();
    store.insert_session(&session("other")).await.unwrap();
    let mut known = Known {
        record: None,
        trashed: false,
        reserved: false,
    };
    let first = answer(store, "t", "moved", false, Some("a")).await;
    assert_eq!(first.unwrap(), known);
    assert_eq!(drafts(store).await, ["a"]);
    let open = OpenTransfer {
        session: "s".into(),
        transfer: "t".into(),
        record: "moved".into(),
    };
    assert_eq!(store.open_draft_transfers().await.unwrap(), [open]);

    // The same answer again moves nothing, and no other session has it.
    assert!(answer(store, "t", "moved", false, Some("b")).await.is_err());
    let other = |_: Known| -> anyhow::Result<Answered<()>> { unreachable!() };
    let asked = store.answer_draft_transfer("other", "t", other).await;
    assert!(asked.is_err());
    assert_eq!(drafts(store).await, ["a"]);
    known.record = Some("moved".into());
    let ended = answer(store, "t", "ended", true, None).await;
    assert_eq!(ended.unwrap(), known);
    assert_eq!(store.open_draft_transfers().await.unwrap(), []);

    // In the Trash nothing is written if the drafts cannot change.
    let s = ["s".to_owned()];
    store.set_sessions_trashed(&s, Some(1)).await.unwrap();
    assert!(answer(store, "u", "moved", false, Some("b")).await.is_err());
    let known = answer(store, "u", "refused", false, None).await.unwrap();
    assert_eq!((known.record, known.trashed), (None, true));
    store.set_sessions_trashed(&s, None).await.unwrap();
    assert_eq!(drafts(store).await, ["a"]);
    assert_eq!(store.open_draft_transfers().await.unwrap().len(), 1);

    // The answers stay until each has ended and the session is purged.
    store.delete_session("s").await.unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 0);
    let known = answer(store, "u", "refused, ended", true, None).await;
    assert!(known.unwrap().trashed);
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    // Nothing is stored for a session that is gone.
    let known = answer(store, "u", "refused", false, None).await.unwrap();
    assert_eq!((known.record, known.trashed), (None, true));
    assert_eq!(store.open_draft_transfers().await.unwrap(), []);

    let gone = "DROP TABLE session_draft_transfers";
    store.execute_for_test(gone).await.unwrap();
    assert_eq!(store.open_draft_transfers().await.unwrap(), []);
}

#[tokio::test]
async fn sqlite_an_answer_and_the_drafts_change_together() {
    an_answer_and_the_drafts_change_together(&test_support::sqlite().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_an_answer_and_the_drafts_change_together() {
    an_answer_and_the_drafts_change_together(&test_support::postgres().await.store).await;
}
