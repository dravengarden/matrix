//! A Clear's outcome, settled by the store writer itself (docs/widgets.md).
//! The writer is the only executor of Clear transactions and runs
//! them one at a time, and each one advances its session's transcript
//! generation in the same transaction.
//!
//! A failure before COMMIT is definite: the transaction rolled back, so it
//! is reported at once and nothing is settled. Only a COMMIT whose reply was
//! lost ([`crate::store::CommitUnconfirmed`]) is settled, and it is not
//! retried: the generation read before the attempt, compared with the
//! generation once no transaction can still advance it, is this Clear's own
//! receipt, so a Clear that did commit is applied like one acknowledged at
//! once, its reducer state reset before the acknowledgement and before any
//! later write of the session runs. When even that read keeps failing, the
//! outcome stays unknown and is isolated to the session (the writer
//! quarantines it and reports [`CLEAR_OUTCOME_UNKNOWN`]), so the shared
//! writer never waits on one session for ever. A Clear whose generation
//! cannot be read first is not attempted.

use std::future::Future;
use std::time::Duration;

use crate::store::Store;

/// The acknowledgement of a Clear whose commit may or may not have happened:
/// the session is quarantined in the writer until the Controller restarts
/// and reloads it from the database.
pub const CLEAR_OUTCOME_UNKNOWN: &str = "Clear outcome unknown: the store did not confirm the commit; \
     the session's writes are held until the Controller restarts";

/// Reads of the generation before an unconfirmed commit is isolated
/// (about 6 s of backoff).
const SETTLE_ATTEMPTS: u32 = 6;

/// How one attempt of the Clear's transaction ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Attempt {
    Committed(Option<serde_json::Value>),
    /// It failed before COMMIT (or was never attempted): nothing changed.
    Definite,
    /// COMMIT was sent and its reply lost.
    Unconfirmed,
}

/// What the writer learned about a Clear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClearOutcome {
    Committed(Option<serde_json::Value>),
    Recovered,
    NotCommitted,
    Unknown,
}

/// Run the Clear `write` with its retries: a definite failure is retried,
/// an unconfirmed commit is not (it may have committed).
pub(super) async fn attempt_clear(store: &Store, write: &crate::core::StoreWrite) -> Attempt {
    for attempt in 0..4 {
        match super::clear_context(store, write).await {
            Ok(fence) => return Attempt::Committed(fence),
            Err(error) if crate::store::is_commit_unconfirmed(&error) => {
                tracing::warn!(%error, "Clear commit unconfirmed; settling it");
                return Attempt::Unconfirmed;
            }
            Err(error) if crate::store::is_terminal_store_write_error(&error) => {
                tracing::error!(%error, "Clear refused by the store");
                return Attempt::Definite;
            }
            Err(error) => tracing::warn!(%error, attempt, "Clear failed before its commit"),
        }
        tokio::time::sleep(Duration::from_millis(50 << attempt)).await;
    }
    Attempt::Definite
}

/// Run `attempt` (the Clear's transaction, with its retries) and settle its
/// outcome.
pub(super) async fn commit_clear(
    store: &Store,
    session_id: &str,
    attempt: impl Future<Output = Attempt>,
) -> ClearOutcome {
    let before = match store.session_widget_generation(session_id).await {
        Ok(generation) => generation,
        Err(error) => {
            tracing::warn!(%error, session = %session_id, "Clear not attempted: generation unreadable");
            return ClearOutcome::NotCommitted;
        }
    };
    match attempt.await {
        Attempt::Committed(fence) => return ClearOutcome::Committed(fence),
        Attempt::Definite => return ClearOutcome::NotCommitted,
        Attempt::Unconfirmed => {}
    }
    // The database may have committed and the reply been lost. Nothing else of
    // this writer runs meanwhile, so no later write of the session can land
    // first; the wait is bounded.
    let mut wait = Duration::from_millis(100);
    for _ in 0..SETTLE_ATTEMPTS {
        match store.settled_widget_generation(session_id).await {
            Ok(Some(generation)) if generation > before => return ClearOutcome::Recovered,
            // Not advanced, or the session is gone: nothing was cleared.
            Ok(_) => return ClearOutcome::NotCommitted,
            Err(error) => {
                tracing::warn!(%error, session = %session_id, "Clear outcome unknown; retrying");
            }
        }
        tokio::time::sleep(wait).await;
        wait *= 2;
    }
    tracing::error!(session = %session_id, "Clear outcome unknown; isolating the session");
    ClearOutcome::Unknown
}

impl ClearOutcome {
    /// A confirmed commit owns its receipt. Only uncertain commits may read
    /// the setting again, after generation settlement established the commit.
    pub(super) async fn fence(
        &self,
        recover: impl Future<Output = Option<serde_json::Value>>,
    ) -> Option<serde_json::Value> {
        match self {
            Self::Committed(value) => value.clone(),
            Self::Recovered => recover.await,
            _ => None,
        }
    }
}

pub(super) async fn recovered_fence(store: &Store, key: &str) -> Option<serde_json::Value> {
    let mut wait = Duration::from_millis(100);
    for _ in 0..SETTLE_ATTEMPTS {
        if let Ok(Some(value)) = store.get_setting(key).await {
            return Some(value);
        }
        tokio::time::sleep(wait).await;
        wait *= 2;
    }
    None
}

/// Sessions whose next committed Clear reports failure, as if its commit
/// reply were lost (tests).
#[cfg(test)]
static LOST_REPLIES: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);

#[cfg(test)]
pub(super) fn lose_reply(session_id: &str) -> bool {
    LOST_REPLIES.lock().remove(session_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Envelope, Event, StoreWrite};
    use crate::persistence::EventReducer;
    use crate::store::Store;

    async fn store(session: &str) -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .insert_session(&crate::store::fixtures::session(session))
            .await
            .unwrap();
        (directory, store)
    }

    fn tool(seq: u64, kind: &str) -> Envelope {
        Envelope {
            session_id: "s".to_owned(),
            seq,
            event: Event::Update {
                update: serde_json::json!({"sessionUpdate":kind,"toolCallId":"call-1",
                    "status":"in_progress","title":"t"}),
            },
            cmid: None,
        }
    }

    /// The generation is this Clear's receipt: a Clear whose commit was
    /// unconfirmed is settled as committed when it did commit; one that did
    /// not, or whose session is gone, is not.
    #[tokio::test]
    async fn a_lost_commit_reply_is_settled_from_the_generation() {
        let (_dir, store) = store("s").await;
        let committed = commit_clear(&store, "s", async {
            store.clear_events("s", 0).await.unwrap();
            Attempt::Unconfirmed
        })
        .await;
        assert_eq!(committed, ClearOutcome::Recovered);
        assert_eq!(
            commit_clear(&store, "s", async { Attempt::Unconfirmed }).await,
            ClearOutcome::NotCommitted
        );
        assert_eq!(
            commit_clear(&store, "missing", async { Attempt::Unconfirmed }).await,
            ClearOutcome::NotCommitted
        );
        assert_eq!(
            commit_clear(&store, "s", async { Attempt::Committed(None) }).await,
            ClearOutcome::Committed(None)
        );
    }

    #[tokio::test]
    async fn confirmed_clear_uses_merged_receipt_even_if_setting_read_fails() {
        let (_dir, store) = store("confirmed").await;
        let merged = serde_json::json!(["old-native", "cleared-native"]);
        let outcome = commit_clear(&store, "confirmed", async {
            Attempt::Committed(Some(merged.clone()))
        })
        .await;
        assert_eq!(
            outcome
                .fence(async { panic!("confirmed Clear must not reread settings") })
                .await,
            Some(merged)
        );
        assert_eq!(ClearOutcome::Recovered.fence(async { None }).await, None);
    }

    /// Fails every write of the generation table, as a database that lets
    /// the writer read the generation but not change it would.
    async fn refuse_generation_writes(store: &Store) {
        for event in ["INSERT", "UPDATE"] {
            store
                .execute_for_test(&format!(
                    "CREATE TRIGGER refuse_clear_{event} BEFORE {event} ON session_widget_clears \
                     BEGIN SELECT RAISE(ABORT, 'generation is read-only'); END"
                ))
                .await
                .unwrap();
        }
    }

    /// A Clear that fails before its COMMIT is reported failed at once and
    /// never settled, even when the settlement's own read would fail too:
    /// the writer moves on instead of retrying for ever.
    #[tokio::test]
    async fn a_definite_failure_is_returned_without_settlement() {
        let (_dir, store) = store("s").await;
        refuse_generation_writes(&store).await;
        assert!(store.settled_widget_generation("s").await.is_err());
        let write = StoreWrite::ClearEvents {
            session_id: "s".to_owned(),
            calls_before_ms: i64::MAX,
            fence: None,
            ack_id: None,
            turn_lost: None,
            cleared_worker: None,
        };
        let outcome = tokio::time::timeout(
            Duration::from_secs(10),
            commit_clear(&store, "s", attempt_clear(&store, &write)),
        )
        .await
        .expect("a definite failure never waits for settlement");
        assert_eq!(outcome, ClearOutcome::NotCommitted);
    }

    /// An unconfirmed commit whose generation stays unreadable is reported
    /// unknown after a bounded wait instead of blocking the writer.
    #[tokio::test]
    async fn an_unsettleable_commit_is_isolated_after_a_bounded_wait() {
        let (_dir, store) = store("s").await;
        refuse_generation_writes(&store).await;
        let outcome = tokio::time::timeout(
            Duration::from_secs(30),
            commit_clear(&store, "s", async { Attempt::Unconfirmed }),
        )
        .await
        .expect("settlement is bounded");
        assert_eq!(outcome, ClearOutcome::Unknown);
    }

    /// A Clear the writer reported failed although it committed resets the
    /// writer's reducer like an acknowledged one: an update of a call that
    /// survived the Clear is a new row, never folded into a sequence the
    /// Clear deleted.
    #[tokio::test]
    async fn a_recovered_clear_resets_the_writers_reducer() {
        let (_dir, store) = store("s").await;
        let mut reducer = EventReducer::default();
        assert!(reducer.reduce(tool(1, "tool_call")).is_some());
        LOST_REPLIES.lock().insert("s".to_owned());
        let ok = super::super::apply_store_batch(
            &store,
            &mut reducer,
            vec![StoreWrite::ClearEvents {
                session_id: "s".to_owned(),
                calls_before_ms: i64::MAX,
                fence: None,
                ack_id: None,
                turn_lost: None,
                cleared_worker: None,
            }],
        )
        .await;
        assert!(ok, "the recovered Clear is acknowledged as committed");
        assert!(LOST_REPLIES.lock().is_empty(), "the reply was lost");
        assert_eq!(store.session_widget_generation("s").await.unwrap(), 1);
        let fresh = reducer
            .reduce(tool(2, "tool_call_update"))
            .expect("a fresh row");
        assert_eq!(fresh.seq, 2);
    }
}
