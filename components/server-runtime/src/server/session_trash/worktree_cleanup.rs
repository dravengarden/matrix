//! Permanent deletion nudges cleanup after the store writer commits. A
//! bounded inventory pass recovers missed broadcasts and offline Machines.
use super::{AppState, Outbound};
use crate::machine_protocol::execution::{
    Action, CLEANUP_PAGE, CleanupOperation, Request, Response, WORKTREE_CLEANUP_PROTOCOL,
    WorktreeCandidate,
};
use crate::store::session_lineage::worktree_deletions::Evidence;
use std::time::Duration;

pub(super) async fn run(state: &AppState) {
    let mut events = state.hub.subscribe();
    let mut sweep = super::super::purge_sweep_interval();
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Also inspect already connected peers immediately. The first regular
    // tick follows the purge sweeper's startup grace for reconnecting peers.
    reconcile(state).await;
    loop {
        tokio::select! {
            _ = sweep.tick() => reconcile(state).await,
            event = events.recv() => match event {
                Ok(frame) => if let Outbound::SessionRemoved {session_id} = frame.outbound() {
                    deleted(state,session_id).await;
                },
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => (),
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    }
}

async fn request(state: &AppState, machine: &str, operation: CleanupOperation) -> Option<Response> {
    let control = &state.machine_control;
    let (token, protocol) = control.connection_protocol(machine)?;
    if protocol < WORKTREE_CLEANUP_PROTOCOL {
        tracing::info!(
            machine,
            protocol,
            "skipping worktree cleanup on previous Machine protocol"
        );
        return None;
    }
    let request = Request {
        service_id: state.service_id.clone(),
        machine_id: machine.to_owned(),
        action: Action::WorktreeCleanup { operation },
    };
    match control.execution_request_bound(&token, None, request).await {
        Ok(response) => Some(response),
        Err(error) => {
            tracing::warn!(machine, %error, "worktree cleanup request unavailable");
            None
        }
    }
}

async fn deleted(state: &AppState, id: &str) {
    let Some(store) = &state.store else { return };
    // SessionRemoved follows enqueue, not necessarily commit. Never use
    // that broadcast by itself as evidence of permanent deletion.
    for delay in [0, 50, 200, 750] {
        tokio::time::sleep(Duration::from_millis(delay)).await;
        if let Ok(Evidence::Deleted { execution, .. }) = store.worktree_deletion(id).await {
            inspect(state, &execution, Some(id)).await;
            return;
        }
    }
}

async fn reconcile(state: &AppState) {
    if state.store.is_none() {
        return;
    }
    for machine in state.machine_control.connected_machine_ids() {
        inspect(state, &machine, None).await;
    }
}

async fn inspect(state: &AppState, machine: &str, id: Option<&str>) {
    let operation = CleanupOperation::Inspect {
        session_id: id.map(str::to_owned),
    };
    let Some(Response::Worktrees { candidates }) = request(state, machine, operation).await else {
        return;
    };
    for candidate in candidates.into_iter().take(CLEANUP_PAGE) {
        if id.is_some_and(|expected| expected != candidate.session_id)
            || !authorized(state, machine, &candidate).await
        {
            continue;
        }
        // Acceptance only schedules an attempt. A later pass observes any
        // remaining checkout again, including after a lost acknowledgement.
        let _ = request(state, machine, CleanupOperation::Reclaim { candidate }).await;
    }
}

async fn authorized(state: &AppState, machine: &str, candidate: &WorktreeCandidate) -> bool {
    let id = &candidate.session_id;
    let Some(store) = &state.store else {
        return false;
    };
    if state.hub.session_info(id).is_some() {
        return false;
    }
    match store.worktree_deletion(id).await {
        Ok(Evidence::Deleted {
            runtime,
            execution,
            incarnation,
        }) => {
            execution == machine
                && runtime == candidate.runtime
                && incarnation == candidate.incarnation
        }
        Ok(Evidence::ArchivedPurge) => true,
        Ok(Evidence::Purged) => {
            // Require positive durable deletion evidence in addition to the
            // execution Machine's ownership proof.
            candidate.journaled
                || (candidate.runtime != machine
                    && matches!(
                        request(
                            state,
                            &candidate.runtime,
                            CleanupOperation::Terminal {
                                session_id: id.clone()
                            }
                        )
                        .await,
                        Some(Response::Terminal { deleted: true })
                    ))
        }
        // The journal of a Machine alone is no proof: every plain stop
        // writes it, also the one before a Plugin uninstall that is then given up.
        Ok(Evidence::LiveOrUnsupported | Evidence::Kept | Evidence::Missing) => false,
        Err(error) => {
            tracing::warn!(session = %id, %error, "worktree deletion evidence unavailable");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass};
    use crate::machine_protocol::{MachineCommand, MachineEvent};
    use crate::server::peer_notices::tests::document_fixture;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn deleted_session_worktree_routes_to_execution_and_reconciles_after_hard_purge() {
        let fixture = document_fixture().await;
        let state = &fixture.state;
        let id = "sess-reclaim";
        fixture.add(id, "codex", true).await;
        let store = state.store.as_ref().unwrap();
        let control = &state.machine_control;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let token = control.install(
            "hawk".into(),
            "one".into(),
            false,
            WORKTREE_CLEANUP_PROTOCOL,
            tx,
        );
        let candidate = WorktreeCandidate {
            session_id: id.into(),
            runtime: "ovh".into(),
            incarnation: "incarnation-one".into(),
            journaled: false,
            root_identity: "test".into(),
        };
        assert!(!authorized(state, "hawk", &candidate).await);
        store.delete_session(id).await.unwrap();
        state.hub.detach_session(id);
        assert!(!authorized(state, "ovh", &candidate).await);
        for pass in 0..3 {
            if pass == 1 {
                store
                    .execute_for_test("UPDATE sessions SET deleted_at_ms=1 WHERE id='sess-reclaim'")
                    .await
                    .unwrap();
                assert_eq!(store.purge_deleted(3).await.unwrap(), 1);
            }
            let driver = async {
                if pass == 0 {
                    deleted(state, id).await;
                } else {
                    reconcile(state).await;
                }
            };
            let machine = async {
                let MachineCommand::Execution {
                    request_id,
                    request,
                } = rx.recv().await.unwrap()
                else {
                    panic!()
                };
                assert_eq!(request.machine_id, "hawk");
                assert!(
                    matches!(request.action, Action::WorktreeCleanup {operation: CleanupOperation::Inspect {session_id}} if session_id.as_deref() == (pass == 0).then_some(id))
                );
                let candidates = if pass == 2 {
                    vec![]
                } else {
                    vec![candidate.clone()]
                };
                control.record_remote(
                    &token,
                    MachineEvent::ExecutionResponse {
                        request_id,
                        response: Box::new(Response::Worktrees { candidates }),
                    },
                );
                if pass != 2 {
                    let MachineCommand::Execution {
                        request_id,
                        request,
                    } = rx.recv().await.unwrap()
                    else {
                        panic!()
                    };
                    assert!(
                        matches!(request.action, Action::WorktreeCleanup {operation: CleanupOperation::Reclaim {candidate: current}} if current == candidate)
                    );
                    control.record_remote(
                        &token,
                        MachineEvent::ExecutionResponse {
                            request_id,
                            response: Box::new(Response::CleanupAccepted),
                        },
                    );
                }
            };
            tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(driver, machine)
            })
            .await
            .unwrap();
            assert!(rx.try_recv().is_err());
        }
    }

    /// The ledger can be the older or the newer side, so neither may speak for it.
    #[tokio::test]
    async fn a_worktree_stays_while_its_session_has_a_mark() {
        let fixture = document_fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let id = "sess-marked";
        fixture.add(id, "codex", true).await;
        store.delete_session(id).await.unwrap();
        state.hub.detach_session(id);
        let Evidence::Deleted {
            runtime,
            execution,
            incarnation,
        } = store.worktree_deletion(id).await.unwrap()
        else {
            panic!("the row of a deleted session names its worktree")
        };
        let candidate = WorktreeCandidate {
            session_id: id.into(),
            runtime,
            incarnation,
            // Enough by itself for a session that nothing is known about.
            journaled: true,
            root_identity: "test".into(),
        };
        assert!(authorized(state, &execution, &candidate).await);
        let marks = [
            r#"{"state":"held","reason":"the ledger is older"}"#,
            r#"{"state":"moving","generation":1}"#,
            r#"{"state":"moved","generation":1}"#,
        ];
        // The second time the row is gone.
        for purged in [false, true] {
            for mark in marks {
                store
                    .execute_for_test(&format!(
                        "INSERT INTO settings (key,value) VALUES ('session_ledger:session:{id}','{mark}')"
                    ))
                    .await
                    .unwrap();
                assert!(!authorized(state, &execution, &candidate).await, "{mark}");
                store
                    .execute_for_test(&format!(
                        "DELETE FROM settings WHERE key='session_ledger:session:{id}'"
                    ))
                    .await
                    .unwrap();
            }
            assert!(authorized(state, &execution, &candidate).await);
            if !purged {
                store
                    .execute_for_test("UPDATE sessions SET deleted_at_ms=1 WHERE id='sess-marked'")
                    .await
                    .unwrap();
                assert_eq!(store.purge_deleted(3).await.unwrap(), 1);
            }
        }
    }

    /// The backup is from before the session. Its Machine has stopped it for good
    /// before a Plugin uninstall that was given up, and the session lives.
    #[tokio::test]
    async fn an_older_main_store_gives_no_worktree_away() {
        let fixture = document_fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let candidate = |id: &str| WorktreeCandidate {
            session_id: id.into(),
            runtime: "host".into(),
            incarnation: "incarnation".into(),
            journaled: true,
            root_identity: "test".into(),
        };
        assert!(!authorized(state, "host", &candidate("sess-unknown")).await);
        // One whose purge this Store has noted, without a place, still goes.
        fixture.add("sess-gone", "codex", false).await;
        store.delete_session("sess-gone").await.unwrap();
        state.hub.detach_session("sess-gone");
        store
            .execute_for_test("UPDATE sessions SET deleted_at_ms=1 WHERE id='sess-gone'")
            .await
            .unwrap();
        assert_eq!(store.purge_deleted(3).await.unwrap(), 1);
        assert_eq!(
            store.worktree_deletion("sess-gone").await.unwrap(),
            Evidence::Purged
        );
        assert!(authorized(state, "host", &candidate("sess-gone")).await);
        let mut other = candidate("sess-gone");
        other.journaled = false;
        assert!(!authorized(state, "host", &other).await);
    }

    /// Earlier evidence that a session with this ID was deleted.
    async fn note_earlier_deletion(store: &crate::store::Store, id: &str) {
        store
            .execute_for_test(&format!(
                "INSERT INTO archived_lineage_segments
                 (segment_id,source_session_id,title,provider,before_seq,reason,created_at_ms)
                 VALUES ('segment','{id}','test','codex',1,'delete',1)"
            ))
            .await
            .unwrap();
    }

    /// The ledger decides about a session. Whatever it does not name stays, also when the
    /// main Store has older evidence, or never knew the session.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_purge_in_the_ledger_gives_only_the_worktree_that_it_names() {
        use crate::session_rows::{self, SessionTables};
        use crate::store::preferences::faults;
        use crate::store::session_lineage::moved_purge::{PurgeTables, Tx, fixtures};

        let id = "sess-ledger";
        let candidate = WorktreeCandidate {
            session_id: id.into(),
            runtime: "host".into(),
            incarnation: "incarnation".into(),
            journaled: true,
            root_identity: "test".into(),
        };
        for point in [None, Some("after the purge commit")] {
            let home = tempfile::tempdir().unwrap();
            let evidence = RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            };
            let writer = HomeWriter::open(home.path(), 10, 1024, Startup::Live, evidence);
            let ledger = Ledger::start(writer.unwrap());
            ledger.install_core::<SessionTables>().unwrap();
            ledger.install_core::<PurgeTables>().unwrap();
            let fixture = document_fixture().await;
            let store = fixture.state.store.as_ref().unwrap();
            fixture.add(id, "codex", false).await;
            store.delete_session(id).await.unwrap();
            fixture.state.hub.detach_session(id);
            note_earlier_deletion(store, id).await;
            store
                .execute_for_test(&format!(
                    "UPDATE sessions SET deleted_at_ms=1 WHERE id='{id}'"
                ))
                .await
                .unwrap();
            let take = |_| {
                ledger.core::<SessionTables, _>(WriteClass::Control, move |tx| {
                    session_rows::take(tx, id)?;
                    let actor = format!("session:{id}");
                    tx.execute("INSERT INTO actors VALUES(?,'scope',1,x'')", [actor])?;
                    // It works in place.
                    let state = fixtures::State {
                        machine: "host",
                        cwd: "/work",
                        source: "",
                        native: "native",
                    };
                    fixtures::put(tx, id, &state)
                })
            };
            store.move_session(&ledger, id, take).await.unwrap();
            assert!(!authorized(&fixture.state, "host", &candidate).await);
            // Its owner is not certain.
            let at_rest = |_: &Tx<'_>, _| Ok(1);
            store.purges_for_test(home.path());
            // The writer can still be busy with the end of the write before.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let purge = store.purge_moved(&ledger, id, 3, at_rest);
            let Some(point) = point else {
                assert!(purge.await.unwrap());
                assert_eq!(store.worktree_deletion(id).await.unwrap(), Evidence::Kept);
                assert!(!authorized(&fixture.state, "host", &candidate).await);
                continue;
            };
            assert!(faults::failing_at(point, purge).await.is_err());
            // A main Store without the session, its mark and the note of the purge.
            let older = document_fixture().await;
            let store = older.state.store.as_ref().unwrap();
            note_earlier_deletion(store, id).await;
            for _ in 0..2 {
                let home = Some(home.path().to_owned());
                store.settle_session_marks(home, None).await.unwrap();
                assert_eq!(store.finish_purges(&ledger).await.unwrap(), 0);
                assert_eq!(
                    store.worktree_deletion(id).await.unwrap(),
                    Evidence::LiveOrUnsupported
                );
                assert!(!authorized(&older.state, "host", &candidate).await);
            }
        }
    }

    #[tokio::test]
    async fn deleted_session_worktree_skips_disconnected_and_old_peers() {
        let fixture = document_fixture().await;
        let state = &fixture.state;
        inspect(state, "hawk", Some("sess-one")).await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        state.machine_control.install(
            "hawk".into(),
            "old".into(),
            false,
            WORKTREE_CLEANUP_PROTOCOL - 1,
            tx,
        );
        reconcile(state).await;
        assert!(rx.try_recv().is_err());
        let candidate = WorktreeCandidate {
            session_id: "sess-missing".into(),
            runtime: "ovh".into(),
            incarnation: "old".into(),
            journaled: false,
            root_identity: "test".into(),
        };
        assert!(!authorized(state, "hawk", &candidate).await);
    }

    #[tokio::test]
    async fn deleted_session_worktree_archived_delete_and_purge_exclude_clear() {
        let fixture = document_fixture().await;
        let store = fixture.state.store.as_ref().unwrap();
        for reason in ["clear", "delete", "purge"] {
            store.execute_for_test(&format!(
                "INSERT INTO archived_lineage_segments (segment_id,source_session_id,title,provider,before_seq,reason,created_at_ms)
                 VALUES ('segment-{reason}','sess-{reason}','test','codex',1,'{reason}',1)"
            )).await.unwrap();
            assert_eq!(
                store
                    .worktree_deletion(&format!("sess-{reason}"))
                    .await
                    .unwrap(),
                if reason == "clear" {
                    Evidence::Missing
                } else {
                    Evidence::ArchivedPurge
                }
            );
        }
    }

    #[tokio::test]
    async fn deleted_session_worktree_web_placement_survives_hard_purge() {
        let fixture = document_fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        for id in ["sess-web", "sess-shared", "sess-api", "sess-no-source"] {
            fixture.add(id, "codex", false).await;
            store.delete_session(id).await.unwrap();
            state.hub.detach_session(id);
        }
        store.execute_for_test("UPDATE sessions SET deleted_at_ms=1,
            origin=CASE WHEN id='sess-api' THEN 'api' ELSE 'web' END,
            workspace_source_path=CASE WHEN id='sess-no-source' THEN NULL WHEN id='sess-shared' THEN cwd ELSE '/source' END").await.unwrap();
        for pass in 0..2 {
            if pass == 1 {
                assert_eq!(store.purge_deleted(3).await.unwrap(), 4);
            }
            let mut candidate = WorktreeCandidate {
                session_id: "sess-web".into(),
                runtime: "hawk".into(),
                incarnation: "@unattested-web".into(),
                root_identity: "root".into(),
                journaled: false,
            };
            assert!(authorized(state, "hawk", &candidate).await);
            candidate.incarnation = "a".repeat(32);
            assert!(!authorized(state, "hawk", &candidate).await);
            for id in ["sess-api", "sess-shared", "sess-no-source"] {
                assert_eq!(
                    store.worktree_deletion(id).await.unwrap(),
                    if pass == 0 {
                        Evidence::LiveOrUnsupported
                    } else {
                        Evidence::Purged
                    }
                );
            }
        }
    }
}
