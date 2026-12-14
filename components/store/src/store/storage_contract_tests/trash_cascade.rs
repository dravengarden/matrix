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
        let store = Store::connect(&url, dir.path().join("artifacts"))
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
        for id in ["coord", "parent", "sleeper"] {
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
        store
            .ensure_active_swarm(crate::store::swarms::EnsureSwarmRequest {
                swarm_id: "sw".into(),
                coordinator_session_id: "coord".into(),
                owner_user_id: "o".into(),
                provider_account_id: String::new(),
                runtime_machine_id: "hawk".into(),
                target_machine_id: "hawk".into(),
                title: "swarm".into(),
                clear_generation: 0,
                now_ms: 1,
            })
            .await
            .unwrap();
        assert_eq!(
            trash(store, "coord").await,
            TrashIdleResult::SessionRefused("coord".into())
        );
        // Once trashed, every admission is refused without poisoning.
        for id in ["sleeper", "parent"] {
            assert_eq!(trash(store, id).await, TrashIdleResult::Moved);
        }
        store
            .set_sessions_trashed(&["coord".into()], Some(10))
            .await
            .unwrap();
        assert!(!store.upsert_wakeup("sleeper", 5, "wake").await.unwrap());
        assert!(store.load_wakeups().await.unwrap().is_empty());
        assert_eq!(
            store
                .record_pending_approval(&approval("p2", "parent"))
                .await
                .unwrap(),
            RecordApprovalOutcome::ParentUnavailable
        );
        assert!(
            store
                .ensure_active_swarm(crate::store::swarms::EnsureSwarmRequest {
                    swarm_id: "sw-2".into(),
                    coordinator_session_id: "coord".into(),
                    owner_user_id: "o".into(),
                    provider_account_id: String::new(),
                    runtime_machine_id: "hawk".into(),
                    target_machine_id: "hawk".into(),
                    title: "swarm".into(),
                    clear_generation: 0,
                    now_ms: 1,
                })
                .await
                .is_err()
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
