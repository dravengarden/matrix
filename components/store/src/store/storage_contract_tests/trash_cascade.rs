use super::*;
use crate::model::settings_keys::SESSION_TRASHED_WITH_PREFIX;
use serde_json::json;

async fn cascade_contract(store: &Store) {
    for id in ["root", "child", "grandchild"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    let ids = vec![
        "root".to_owned(),
        "child".to_owned(),
        "grandchild".to_owned(),
    ];
    let cascade = vec![
        ("child".into(), "root".into()),
        ("grandchild".into(), "root".into()),
    ];
    let mut missing = ids.clone();
    missing.push("missing".into());
    assert_eq!(
        store
            .trash_idle_sessions_with_cascade(&missing, &[], &[], 10, None, &cascade)
            .await
            .unwrap(),
        TrashIdleResult::SessionRefused("missing".into()),
    );
    assert!(
        store
            .load_all()
            .await
            .unwrap()
            .iter()
            .all(|row| row.meta.trashed_at_ms.is_none())
    );
    assert!(
        !store
            .load_settings()
            .await
            .unwrap()
            .iter()
            .any(|(key, _)| key.starts_with(SESSION_TRASHED_WITH_PREFIX))
    );

    assert_eq!(
        store
            .trash_idle_sessions_with_cascade(&ids, &[], &[], 10, None, &cascade)
            .await
            .unwrap(),
        TrashIdleResult::Moved,
    );
    let settings = store.load_settings().await.unwrap();
    for (child, root) in &cascade {
        assert!(settings.contains(&(
            format!("{SESSION_TRASHED_WITH_PREFIX}{child}"),
            json!({"root":root, "trashed_at_ms":10})
        )));
    }
    assert!(
        store
            .load_all()
            .await
            .unwrap()
            .iter()
            .all(|row| row.meta.trashed_at_ms == Some(10))
    );

    // Independently restoring a member clears its marker in the same SQL
    // transaction as Trash. Re-trashing at the same millisecond cannot
    // recreate the previous batch membership.
    let one = ["child".to_owned()];
    store.set_sessions_trashed(&one, None).await.unwrap();
    assert!(store.trash_idle_sessions(&one, &[], &[], 10).await.unwrap());
    let settings = store.load_settings().await.unwrap();
    assert!(
        !settings
            .iter()
            .any(|(key, _)| key == "session_trashed_with:child")
    );
    assert!(settings.contains(&(
        "session_trashed_with:grandchild".into(),
        json!({"root":"root", "trashed_at_ms":10})
    )));
    store
        .set_sessions_trashed(&["root".into(), "grandchild".into()], None)
        .await
        .unwrap();
    assert!(
        !store
            .load_settings()
            .await
            .unwrap()
            .iter()
            .any(|(key, _)| key.starts_with(SESSION_TRASHED_WITH_PREFIX))
    );
    let child = store
        .load_all()
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.meta.id == "child")
        .unwrap();
    assert_eq!(child.meta.trashed_at_ms, Some(10));
}

/// The marks of the library against these. `both` and its child went together.
async fn correction_contract(store: &Store) {
    use crate::store::library::marks::Mark;
    let ids = [
        "both", "child", "earlier", "gone", "live", "main", "working",
    ]
    .map(String::from);
    for id in &ids {
        store.insert_session(&session(id)).await.unwrap();
    }
    let cascade = [("child".to_owned(), "both".to_owned())];
    let together = ["both".to_owned(), "child".to_owned()];
    let set = store.set_sessions_trashed_with_cascade(&together, Some(5), &cascade);
    set.await.unwrap();
    for id in ["earlier", "gone", "main"] {
        let one = [id.to_owned()];
        store.set_sessions_trashed(&one, Some(5)).await.unwrap();
    }
    store.delete_session("gone").await.unwrap();
    assert!(store.upsert_wakeup("working", 5, "wake").await.unwrap());

    let mark = |at_ms, kept| Mark { at_ms, kept };
    let ledger = [
        ("both", 5),
        ("earlier", 9),
        ("gone", 5),
        ("live", 7),
        ("working", 7),
    ];
    let mut ledger: std::collections::BTreeMap<_, _> = ledger
        .map(|(id, at_ms)| (id.to_owned(), mark(at_ms, false)))
        .into();
    let expected = std::collections::BTreeMap::from([
        ("both".to_owned(), mark(5, false)),
        ("child".to_owned(), mark(5, true)),
        ("earlier".to_owned(), mark(9, false)),
        ("live".to_owned(), mark(7, true)),
        ("main".to_owned(), mark(5, true)),
    ]);
    for again in [false, true] {
        let done = store.correct_trash_marks(&ledger).await.unwrap();
        let counts = [
            done.only_main,
            done.only_ledger,
            done.other_time,
            done.left_live,
        ];
        // The first time stands even if the ledger never heard of it.
        let counted = if again { [3, 0, 0, 1] } else { [2, 1, 1, 1] };
        assert_eq!(counts, counted);
        assert_eq!(store.trashed_sessions().await.unwrap(), expected);
        let (mut both, mut keys) = (ledger.clone(), Vec::new());
        for (id, mark) in done.ledger {
            match mark {
                Some(mark) => both.insert(id, mark),
                None => both.remove(&id),
            };
        }
        assert_eq!(both, expected);
        for (key, _) in store.load_settings().await.unwrap() {
            if key.starts_with("session_trash") {
                keys.push(key);
            }
        }
        keys.sort();
        let kept = ["child", "live", "main"].map(|id| format!("session_trash_kept:{id}"));
        assert_eq!(keys, kept, "the child is not a member any more");
        ledger.remove("live");
        ledger.insert("earlier".into(), mark(9, false));
    }
    let done = store.correct_trash_marks(&expected).await.unwrap();
    assert!(done.is_nothing() && done.ledger.is_empty());
    // Out of the Trash, it is like any other.
    let one = ["child".to_owned()];
    store.set_sessions_trashed(&one, None).await.unwrap();
    store.set_sessions_trashed(&one, Some(5)).await.unwrap();
    let marks = store.trashed_sessions().await.unwrap();
    assert_eq!(marks["child"], mark(5, false));
}

#[tokio::test]
async fn sqlite_marks_that_only_one_side_has_are_kept() {
    correction_contract(&test_support::sqlite().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_marks_that_only_one_side_has_are_kept() {
    correction_contract(&test_support::postgres().await.store).await;
}

#[tokio::test]
async fn sqlite_trash_cascade_membership_is_atomic() {
    cascade_contract(&test_support::sqlite().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_trash_cascade_membership_is_atomic() {
    cascade_contract(&test_support::postgres().await.store).await;
}

mod admission {
    use super::*;
    use crate::store::agent_api_operations::peer_watches::{
        PeerWatch, PeerWatchAdmission, PeerWatchAdmissionMode,
    };
    use crate::store::{
        ApprovalDecision, ApprovalDecisionInput, ApprovalScopeKind, DecideApprovalOutcome,
        NewApproval, RecordApprovalOutcome,
    };

    async fn file_store() -> (Store, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("state.sqlite").display());
        let store = Store::connect_without_template(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        (store, dir)
    }

    fn watch(sender: &str, target: &str, generation: &str) -> PeerWatch {
        PeerWatch {
            sender: sender.into(),
            target: target.into(),
            prompt: "p".into(),
            owner: None,
            kind: "submit".into(),
            started_at_ms: 1,
            generation: generation.into(),
            sender_created_at_ms: None,
            target_created_at_ms: None,
            terminal: None,
            reminders: "[]".into(),
        }
    }

    fn approval(id: &str, parent: &str) -> NewApproval {
        NewApproval {
            approval_id: format!("apr-{id}"),
            parent_session_id: parent.into(),
            request_id: format!("req-{id}"),
            scope_kind: ApprovalScopeKind::Preset,
            scope_value: "opus-max".into(),
            request_fingerprint: "fp".into(),
            agent: "claude".into(),
            purpose_json: "null".into(),
            summary: String::new(),
            reason: String::new(),
            preset: Some("opus-max".into()),
            deferred_call_json: None,
            expires_at_ms: i64::MAX,
            now_ms: 1,
        }
    }

    async fn trash(store: &Store, id: &str) -> TrashIdleResult {
        store
            .trash_idle_sessions_with_cascade(&[id.to_owned()], &[], &[], 10, None, &[])
            .await
            .unwrap()
    }

    async fn peer_watch_contract(store: &Store) {
        for id in ["a-sender", "b-target", "c-sender", "d-target"] {
            store.insert_session(&session(id)).await.unwrap();
        }
        // Admission first: the live watch then vetoes trashing either side.
        assert_eq!(
            store
                .admit_peer_watch(
                    &watch("a-sender", "b-target", "g"),
                    PeerWatchAdmissionMode::Live
                )
                .await
                .unwrap(),
            PeerWatchAdmission::Admitted
        );
        let admitted = store.peer_watches_before_generation("other").await.unwrap();
        assert!(admitted[0].sender_created_at_ms.is_some());
        assert!(admitted[0].target_created_at_ms.is_some());
        assert_eq!(
            trash(store, "b-target").await,
            TrashIdleResult::SessionRefused("b-target".into())
        );
        // Trash first: admission is refused on either side.
        assert_eq!(trash(store, "d-target").await, TrashIdleResult::Moved);
        assert_eq!(
            store
                .admit_peer_watch(
                    &watch("c-sender", "d-target", "g"),
                    PeerWatchAdmissionMode::Live
                )
                .await
                .unwrap(),
            PeerWatchAdmission::TargetUnavailable
        );
        assert_eq!(
            store
                .admit_peer_watch(
                    &watch("c-sender", "d-target", "g"),
                    PeerWatchAdmissionMode::Recovery
                )
                .await
                .unwrap(),
            PeerWatchAdmission::Admitted
        );
        assert_eq!(
            store
                .admit_peer_watch(
                    &watch("d-target", "c-sender", "g"),
                    PeerWatchAdmissionMode::Live
                )
                .await
                .unwrap(),
            PeerWatchAdmission::SenderUnavailable
        );
        // Concurrent admission and Trash: exactly one of them wins.
        for round in 0..8 {
            let (sender, target) = (format!("s{round}"), format!("t{round}"));
            for id in [&sender, &target] {
                store.insert_session(&session(id)).await.unwrap();
            }
            let candidate = watch(&sender, &target, "race");
            let (admitted, trashed) = tokio::join!(
                store.admit_peer_watch(&candidate, PeerWatchAdmissionMode::Live),
                trash(store, &target)
            );
            let admitted = admitted.unwrap() == PeerWatchAdmission::Admitted;
            assert!(
                admitted != (trashed == TrashIdleResult::Moved),
                "round {round}"
            );
        }
    }

    #[tokio::test]
    async fn peer_watch_admission_serializes_with_trash() {
        let (store, _dir) = file_store().await;
        peer_watch_contract(&store).await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_peer_watch_admission_serializes_with_trash() {
        peer_watch_contract(&test_support::postgres().await.store).await;
    }

    async fn approval_swarm_wakeup_contract(store: &Store) {
        for id in ["parent", "sleeper"] {
            store.insert_session(&session(id)).await.unwrap();
        }
        // Each admitted kind vetoes Trash.
        assert!(store.upsert_wakeup("sleeper", 5, "wake").await.unwrap());
        assert_eq!(
            trash(store, "sleeper").await,
            TrashIdleResult::SessionRefused("sleeper".into())
        );
        store.delete_wakeup("sleeper").await.unwrap();
        assert!(matches!(
            store
                .record_pending_approval(&approval("p1", "parent"))
                .await
                .unwrap(),
            RecordApprovalOutcome::Recorded { .. }
        ));
        assert_eq!(
            trash(store, "parent").await,
            TrashIdleResult::SessionRefused("parent".into())
        );
        let decline = ApprovalDecisionInput {
            approval_id: "apr-p1".into(),
            decision: ApprovalDecision::Decline,
            decline_notice: None,
        };
        assert!(matches!(
            store.decide_approval_batch("parent", &[decline], 0, 2).await.unwrap(),
            DecideApprovalOutcome::Decided { decided, .. } if decided.len() == 1
        ));
        // Once trashed, every admission is refused without poisoning.
        for id in ["sleeper", "parent"] {
            assert_eq!(trash(store, id).await, TrashIdleResult::Moved);
        }
        assert!(!store.upsert_wakeup("sleeper", 5, "wake").await.unwrap());
        assert!(store.load_wakeups().await.unwrap().is_empty());
        assert_eq!(
            store
                .record_pending_approval(&approval("p2", "parent"))
                .await
                .unwrap(),
            RecordApprovalOutcome::ParentUnavailable
        );
        // Concurrent wakeup admission and Trash: exactly one wins.
        for round in 0..8 {
            let id = format!("w{round}");
            store.insert_session(&session(&id)).await.unwrap();
            let (admitted, trashed) =
                tokio::join!(store.upsert_wakeup(&id, 5, "wake"), trash(store, &id));
            assert!(
                admitted.unwrap() != (trashed == TrashIdleResult::Moved),
                "round {round}"
            );
        }
    }

    #[tokio::test]
    async fn approval_swarm_and_wakeup_admission_serialize_with_trash() {
        let (store, _dir) = file_store().await;
        approval_swarm_wakeup_contract(&store).await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_approval_swarm_and_wakeup_admission_serialize_with_trash() {
        approval_swarm_wakeup_contract(&test_support::postgres().await.store).await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_approval_expiry_and_decision_serialize_without_deadlock() {
        let fixture = test_support::postgres().await;
        let store = &fixture.store;
        let parents: Vec<String> = (0..6).map(|index| format!("parent-{index}")).collect();
        for parent in &parents {
            store.insert_session(&session(parent)).await.unwrap();
        }
        for round in 0..10 {
            let mut decisions = Vec::new();
            for parent in &parents {
                let mut elapsed = approval(&format!("{parent}-old-{round}"), parent);
                elapsed.expires_at_ms = 5;
                store.record_pending_approval(&elapsed).await.unwrap();
                let live = approval(&format!("{parent}-live-{round}"), parent);
                store.record_pending_approval(&live).await.unwrap();
                decisions.push((parent.clone(), live.approval_id));
            }
            // Expiry sweeps take every parent lock in ascending order while
            // decisions and Trash lock single parents in reverse order.
            let decide_all = async {
                for (parent, approval_id) in decisions.iter().rev() {
                    let input = ApprovalDecisionInput {
                        approval_id: approval_id.clone(),
                        decision: ApprovalDecision::Once,
                        decline_notice: None,
                    };
                    store
                        .decide_approval_batch(parent, &[input], 60_000, 10)
                        .await
                        .unwrap();
                }
            };
            let expire = async {
                store.expire_approvals(10).await.unwrap();
            };
            let trash_reverse = async {
                let mut reversed = parents.clone();
                reversed.reverse();
                store
                    .trash_idle_sessions_with_cascade(&reversed, &[], &[], 10, None, &[])
                    .await
                    .unwrap()
            };
            tokio::time::timeout(std::time::Duration::from_secs(30), async {
                tokio::join!(decide_all, expire, trash_reverse)
            })
            .await
            .expect("approval expiry, decisions and Trash must not deadlock");
            store.set_sessions_trashed(&parents, None).await.unwrap();
        }
    }
}
