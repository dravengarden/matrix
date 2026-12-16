use crate::machine_protocol::{
    COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION, COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION,
    COLOCATED_WORKSPACE_PROTOCOL_VERSION, MachineEvent, MachineWorkspace,
    colocated::{Outcome, Refusal},
};
use crate::session_workspace::{WorktreeRoots, colocated::prepare_colocated_with_in_place};
use cowboy::execution_environment::ColocatedPendingV1;

pub(crate) async fn prepare(
    protocol: u16,
    machine_id: String,
    request_id: String,
    pending: ColocatedPendingV1,
    roots: WorktreeRoots,
    workspaces: Vec<MachineWorkspace>,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
) {
    let required = if pending.base_session_id.is_some() {
        COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION
    } else {
        COLOCATED_WORKSPACE_PROTOCOL_VERSION
    };
    if protocol < required {
        return;
    }
    let outcome =
        if pending.machine_id == machine_id && !crate::machine_floor::scoped("antigravity") {
            prepare_colocated_with_in_place(
                &pending,
                &roots,
                &workspaces,
                protocol >= COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION,
            )
            .await
        } else {
            Outcome::Refused {
                code: Refusal::WorkspaceNotConfigured,
            }
        };
    let _ = events.send(MachineEvent::ColocatedWorkspacePrepared {
        request_id,
        preparation_id: pending.preparation_id,
        session_id: pending.session_id,
        outcome,
    });
}

#[cfg(test)]
#[tokio::test]
async fn colocated_machine_only_admits_fork_intent_at_its_protocol() {
    use crate::machine_protocol::ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION;
    let temp = tempfile::tempdir().unwrap();
    let roots = WorktreeRoots::single(temp.path().join("worktrees"));
    let mut pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep",
        "session_id": "child", "machine_id": "hawk", "workspace_id": "repo",
        "source_path": "/repo", "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
        "base_session_id": "parent"
    }))
    .unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    prepare(
        ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION,
        "hawk".into(),
        "too-old".into(),
        pending.clone(),
        roots.clone(),
        vec![],
        tx.clone(),
    )
    .await;
    assert!(rx.try_recv().is_err());
    prepare(
        COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION,
        "hawk".into(),
        "fork".into(),
        pending.clone(),
        roots.clone(),
        vec![],
        tx.clone(),
    )
    .await;
    assert!(matches!(
        rx.try_recv().unwrap(),
        MachineEvent::ColocatedWorkspacePrepared { request_id, outcome: Outcome::Refused {
            code: Refusal::WorkspaceNotConfigured
        }, .. } if request_id == "fork"
    ));
    pending.base_session_id = None;
    prepare(
        ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION,
        "hawk".into(),
        "fresh".into(),
        pending,
        roots,
        vec![],
        tx,
    )
    .await;
    assert!(matches!(
        rx.try_recv().unwrap(),
        MachineEvent::ColocatedWorkspacePrepared { request_id, outcome: Outcome::Refused {
            code: Refusal::WorkspaceNotConfigured
        }, .. } if request_id == "fresh"
    ));
}

#[cfg(test)]
#[tokio::test]
async fn colocated_machine_only_prepares_in_place_non_git_at_protocol_70() {
    use cowboy::execution_environment::ColocatedWorkspaceMode;
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().canonicalize().unwrap().join("project");
    std::fs::create_dir(&source).unwrap();
    let roots = WorktreeRoots::single(temp.path().join("worktrees"));
    let configured = vec![MachineWorkspace {
        id: "project".into(),
        display_name: "Project".into(),
        canonical_path: source.to_str().unwrap().into(),
    }];
    let pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep",
        "session_id": "session", "machine_id": "hawk", "workspace_id": "project",
        "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
    }))
    .unwrap();
    let request = |protocol, machine: &str, intent: ColocatedPendingV1| {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let roots = roots.clone();
        let configured = configured.clone();
        let machine = machine.to_owned();
        async move {
            prepare(
                protocol,
                machine,
                "request".into(),
                intent,
                roots,
                configured,
                tx,
            )
            .await;
            let MachineEvent::ColocatedWorkspacePrepared { outcome, .. } = rx.try_recv().unwrap()
            else {
                panic!("expected a preparation result");
            };
            outcome
        }
    };
    let refused = Outcome::Refused {
        code: Refusal::SharedRoot,
    };
    assert_eq!(request(69, "hawk", pending.clone()).await, refused);
    assert!(!roots.primary().join(".colocated-in-place").exists());
    let first = request(70, "hawk", pending.clone()).await;
    let Outcome::Prepared {
        workspace,
        mode: ColocatedWorkspaceMode::InPlaceNonGit,
        ..
    } = &first
    else {
        panic!("expected protocol-70 in-place result: {first:?}");
    };
    assert_eq!(workspace.cwd, pending.source_path);
    assert_eq!(
        serde_json::to_value(&first).unwrap()["mode"],
        "in_place_non_git"
    );
    assert_eq!(request(70, "hawk", pending.clone()).await, first);
    // A downgraded Controller must not receive even a replay of the new mode.
    assert_eq!(request(69, "hawk", pending.clone()).await, refused);
    assert_eq!(
        request(70, "falcon", pending.clone()).await,
        Outcome::Refused {
            code: Refusal::WorkspaceNotConfigured
        }
    );
    let mut fork = pending;
    fork.session_id = "fork".into();
    fork.base_session_id = Some("session".into());
    assert_eq!(request(70, "hawk", fork).await, refused);
}
