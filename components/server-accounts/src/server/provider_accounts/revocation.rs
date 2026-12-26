//! Scoped reconciliation of one immutable owner-authorized revocation plan.
#![allow(dead_code)]
use crate::{
    remote_runtime::{RemoteRuntime, account_stop::Outcome},
    runtime_router::RuntimeRouter,
    store::{Store, provider_accounts::revocation::stops::Evidence},
};
use anyhow::{Context as _, Result};
use std::{sync::Arc, time::Duration};

mod batch;
mod grants;
mod native;
mod pass;
mod recovery;
mod remote;
mod sandbox;
mod temporary;
mod worker_trees;
pub use recovery::run as run_recovery;

/// Stop and confirm cleanup for every active, idle, or unconfirmed durable
/// subagent row belonging to `account_id` so account revocation can complete.
async fn stop_account_subagents(
    state: &Arc<super::super::AppState>,
    account_id: &str,
) -> Result<bool> {
    let store = state.store.as_ref().context("store unavailable")?;
    let rows = store
        .active_or_unconfirmed_subagents_for_account(account_id)
        .await?;
    if rows.is_empty() {
        return Ok(true);
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let mut all_confirmed = true;
    for rec in rows {
        if state
            .hub
            .has_subagent_start_in_flight(&rec.child_session_id)
        {
            let _ = store
                .mark_subagent_stopping(&rec.parent_session_id, &rec.subagent_id, now_ms)
                .await;
            all_confirmed = false;
            continue;
        }
        if !matches!(
            rec.state,
            crate::store::subagents::SubagentState::Stopping
                | crate::store::subagents::SubagentState::Killed
                | crate::store::subagents::SubagentState::Failed
        ) {
            let _ = store
                .mark_subagent_stopping(&rec.parent_session_id, &rec.subagent_id, now_ms)
                .await;
        }
        let _ = state
            .supervisor
            .send(&rec.child_session_id, cowboy::acp::AgentCommand::Cancel);
        if !super::child_cleanup::close_and_delete(state, &rec.child_session_id).await {
            all_confirmed = false;
            continue;
        }
        let confirmed = if rec.state == crate::store::subagents::SubagentState::Failed {
            store
                .mark_subagent_failed_confirmed(
                    &rec.subagent_id,
                    rec.last_error.as_deref().unwrap_or("account revoking"),
                    now_ms,
                )
                .await
                .is_ok()
        } else {
            store
                .confirm_subagent_killed(&rec.subagent_id, now_ms)
                .await
                .is_ok()
        };
        if !confirmed {
            all_confirmed = false;
        }
    }
    if !all_confirmed {
        return Ok(false);
    }
    let remaining = store
        .active_or_unconfirmed_subagents_for_account(account_id)
        .await?;
    Ok(remaining.is_empty())
}

/// Explicit bounded retry of an existing owner-scoped revocation intent.
pub async fn reconcile(
    state: &Arc<super::super::AppState>,
    owner: &str,
    operation: &str,
) -> Result<serde_json::Value, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let receipt = store
        .provider_account_receipt(owner, operation)
        .await
        .map_err(|_| "unavailable")?
        .ok_or("revocation_operation_missing")?;
    if receipt.revocation.is_none() {
        return Err("revocation_plan_missing");
    }
    if receipt.revocation_completed {
        return Ok(completed_result());
    }
    let run = pass::run(
        store,
        &state.runtime_router,
        &state.machine_control,
        &state.provider_auth,
        owner,
        operation,
        |login| async move {
            super::login::cancel_operation(state, owner, &login)
                .await
                .map(|_| ())
                .map_err(anyhow::Error::msg)
        },
        |account_id| async move { stop_account_subagents(state, &account_id).await },
    );
    let report = run.await.map_err(|_| "revocation_reconciliation_failed")?;
    let ready = report.ready_for_erasure();
    let subagents_known = report.subagents_stopped.is_some();
    let mut result = serde_json::to_value(report).map_err(|_| "unavailable")?;
    result["worker_trees"] = worker_trees::run(state, owner, operation)
        .await
        .map_err(|_| "revocation_reconciliation_failed")?;
    result["browsers"] = serde_json::to_value(
        super::browser::revocation::run(state, owner, operation, subagents_known)
            .await
            .map_err(|_| "revocation_reconciliation_failed")?,
    )
    .map_err(|_| "unavailable")?;
    let native = if ready {
        native::run(store, &state.machine_control, owner, operation)
            .await
            .map_err(|_| "revocation_reconciliation_failed")?
    } else {
        Vec::new()
    };
    let cleanup_ready = ready && native::permits_cleanup(&native);
    result["native_profiles"] = serde_json::to_value(native).map_err(|_| "unavailable")?;
    result["temporary_logins"] = serde_json::to_value(
        temporary::run(state, owner, operation)
            .await
            .map_err(|_| "revocation_reconciliation_failed")?,
    )
    .map_err(|_| "unavailable")?;
    // Destructive: only after every session stopped and every native
    // profile was cleaned up. Completion waits for every receipt.
    result["account_sandboxes"] = if cleanup_ready {
        serde_json::to_value(
            sandbox::run(
                store,
                &sandbox::MachineRemover(Arc::clone(state)),
                owner,
                operation,
            )
            .await
            .map_err(|_| "revocation_reconciliation_failed")?,
        )
        .map_err(|_| "unavailable")?
    } else {
        serde_json::json!({"state": if ready { "waiting_for_native_logout" } else { "waiting_for_session_stop" }})
    };
    result["remote_grants"] = if cleanup_ready {
        serde_json::to_value(
            remote::run(state, owner, operation)
                .await
                .map_err(|_| "revocation_reconciliation_failed")?,
        )
        .map_err(|_| "unavailable")?
    } else {
        serde_json::json!({"state": if ready { "waiting_for_native_logout" } else { "waiting_for_session_stop" }})
    };
    result["portable_credentials"] = if ready {
        super::portable::revocation::run(state, owner, operation)
            .await
            .map_err(|_| "revocation_reconciliation_failed")?
    } else {
        serde_json::json!({"state":"waiting_for_session_stop"})
    };
    if store
        .complete_provider_revocation(owner, operation)
        .await
        .map_err(|_| "revocation_reconciliation_failed")?
    {
        result["status"] = serde_json::json!("completed");
    }
    result["completion"] = serde_json::to_value(
        store
            .provider_revocation_readiness(owner, operation)
            .await
            .map_err(|_| "revocation_reconciliation_failed")?,
    )
    .map_err(|_| "unavailable")?;
    Ok(result)
}

fn completed_result() -> serde_json::Value {
    serde_json::json!({
        "status": "completed",
        "completion": {
            "account_completed": true,
            "missing": [],
            "completion_admission": "internal_only"
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Historical process-stop evidence only; not account-wide completion.
    Stopped(Evidence),
    Pending,
    Refused(String),
}

fn current(
    router: &RuntimeRouter,
    machine: &str,
    runtime: &Arc<RemoteRuntime>,
    epoch: u64,
) -> bool {
    runtime.account_stop_connection() == Some(epoch)
        && router
            .runtime(machine)
            .is_some_and(|active| Arc::ptr_eq(&active, runtime))
}

/// Caller authenticates the owner and authorizes the revocation operation.
/// No absent/offline Machine or lost acknowledgement is counted as completed.
pub async fn stop_session(
    store: &Store,
    router: &RuntimeRouter,
    owner: &str,
    operation: &str,
    session: &str,
) -> Result<Step> {
    if let Some(evidence) = store
        .provider_account_stop(owner, operation, session)
        .await?
    {
        return Ok(Step::Stopped(evidence));
    }
    let receipt = store
        .provider_account_receipt(owner, operation)
        .await?
        .context("revocation_operation_missing")?;
    let target = receipt
        .revocation
        .as_ref()
        .context("revocation_plan_missing")?
        .sessions
        .iter()
        .find(|target| target.session_id == session)
        .context("stop_scope_mismatch")?;
    stop_planned_session(store, router, owner, operation, &receipt.account_id, target).await
}

async fn stop_planned_session(
    store: &Store,
    router: &RuntimeRouter,
    owner: &str,
    operation: &str,
    account: &crate::provider_account::ProviderAccountId,
    target: &crate::store::provider_accounts::revocation::SessionTarget,
) -> Result<Step> {
    let session = &target.session_id;
    if target.is_unknown() {
        // One of its agents can still run.
        return Ok(Step::Pending);
    }
    if let Some(evidence) = store
        .provider_account_stop(owner, operation, session)
        .await?
    {
        anyhow::ensure!(
            &evidence.account_id == account
                && target.machine_id.as_ref() == Some(&evidence.machine_id),
            "stop_scope_mismatch"
        );
        return Ok(Step::Stopped(evidence));
    }
    let key = store.current_revocation_agent_key(target, account).await?;
    let Some(machine) = &target.machine_id else {
        return Ok(Step::Pending);
    };
    let Some(runtime) = router.runtime(machine) else {
        return Ok(Step::Pending);
    };
    let Some(epoch) = runtime.account_stop_connection() else {
        return Ok(Step::Pending);
    };
    if !current(router, machine, &runtime, epoch) {
        return Ok(Step::Pending);
    }
    let evidence = Evidence {
        tree_exit: None,
        account_id: account.clone(),
        session_id: session.clone(),
        machine_id: machine.clone(),
        recipient_fingerprint: runtime
            .account_stop_recipient()
            .context("machine_enrollment_missing")?,
    };
    let pending = store
        .dispatch_provider_account_agent_stop(owner, operation, &key, &evidence, || {
            anyhow::ensure!(
                current(router, machine, &runtime, epoch),
                "machine_connection_changed"
            );
            runtime.quiesce_account_session(operation, &key, &evidence.account_id)
        })
        .await?;
    match pending.wait(Duration::from_secs(60)).await {
        Outcome::Stopped => {
            let evidence = store
                .record_provider_account_agent_stop(owner, operation, &key, &evidence, || {
                    current(router, machine, &runtime, epoch)
                })
                .await?;
            Ok(Step::Stopped(evidence))
        }
        Outcome::Refused(reason) => Ok(Step::Refused(reason)),
        Outcome::Unconfirmed => Ok(Step::Pending),
    }
}

/// The sessions of a plan with one whose agents nobody knows.
#[cfg(test)]
pub(in crate::server) const UNKNOWN_SESSION: &str =
    r#"[{"session_id":"gone","agent_nos":[2147483647],"machine_id":null}]"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completed_retry_retains_completion_object_without_remote_stages() {
        let result = completed_result();
        assert_eq!(result["status"], "completed");
        assert_eq!(result["completion"]["account_completed"], true);
        assert_eq!(result["completion"]["missing"], serde_json::json!([]));
        assert!(result.get("remote_grants").is_none());
    }
    use crate::core::Hub;
    use crate::machine_protocol::execution::Response as ExecutionResponse;
    use crate::machine_protocol::{MachineCommand, MachineEvent};
    const OWNER: &str = "0123456789abcdef0123456789abcdef";

    async fn fixture(store: &Store) -> String {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        use base64::Engine as _;
        let key = base64::engine::general_purpose::STANDARD.encode([12; 32]);
        let enrollment = store
            .create_machine_enrollment("step-machine", "Fixture", 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&enrollment, &format!("ssh-ed25519 {key}"), &key)
            .await
            .unwrap();
        store
            .insert_user(&crate::store::ProductUser {
                id: OWNER.into(),
                username: "owner".into(),
                password_algo: "fixture".into(),
                password_hash: "fixture".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                disabled_at_ms: None,
            })
            .await
            .unwrap();
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "claude-code".into(),
                        label: "Personal".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create account")
        };
        fixture_sessions(store, &created.account_id).await;
        store
            .claim_native_provider_login(
                OWNER,
                "login",
                &crate::store::provider_accounts::logins::Request {
                    account_id: created.account_id.clone(),
                    machine_id: "step-machine".into(),
                    provider_version: "fixture".into(),
                    generation_digest: "fixture".into(),
                    method: "native".into(),
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            store
                .mutate_provider_accounts(
                    OWNER,
                    "revoke",
                    &Mutation {
                        expected_revision: 1,
                        change: Change::BeginRevocation {
                            id: created.account_id
                        },
                    }
                )
                .await
                .unwrap(),
            MutationResult::Applied(_)
        ));
        key
    }

    async fn fixture_sessions(store: &Store, account: &crate::provider_account::ProviderAccountId) {
        use base64::Engine as _;
        let key = base64::engine::general_purpose::STANDARD.encode([13; 32]);
        let enrollment = store
            .create_machine_enrollment("offline-machine", "Offline", 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&enrollment, &format!("ssh-ed25519 {key}"), &key)
            .await
            .unwrap();
        let hub = Hub::new();
        for (id, machine) in [
            ("session", "step-machine"),
            ("offline-session", "offline-machine"),
        ] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/fixture".into(),
                "Fixture".into(),
                crate::core::SessionOrigin::Api,
                false,
            );
            let mut meta = hub.session_info(id).unwrap().meta;
            meta.machine_id = machine.into();
            meta.owner_user_id = Some(OWNER.into());
            meta.provider_account_id = account.clone();
            store.insert_session(&meta).await.unwrap();
        }
    }

    /// Only a child that no Machine ever got ends without an answer of its Machine.
    #[tokio::test]
    async fn a_subagent_is_not_over_before_its_machine_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::server::standalone_browsers::lifecycle_tests::fixture_state;
        let (state, store) = fixture(dir.path()).await;
        let row = |id| store.insert_session(id);
        let new = |id: &str| {
            let (id, provider) = (id.to_owned(), "codex".to_owned());
            let origin = crate::core::SessionOrigin::Api;
            let hub = Hub::new();
            for hub in [&hub, &state.hub] {
                let (id, provider) = (id.clone(), provider.clone());
                hub.create_local_session(id, provider, "/".into(), "".into(), origin, false);
            }
            hub.session_info(&id).unwrap().meta
        };
        let (parent, here, lost) = (new("parent"), new("here"), new("lost"));
        let machine = "INSERT INTO machines(id,display_name,connection_mode,platform,\
             architecture) VALUES('local','Local','local','linux','x86_64')";
        store.execute_for_test(machine).await.unwrap();
        for meta in [&parent, &here, &lost] {
            row(meta).await.unwrap();
        }
        // The start left it out.
        state.hub.delete_session("lost");
        // The tools of `here` are on another Machine than its worker.
        let tools = serde_json::json!({
            "schema": 1, "phase": "preparing", "machine_id": "tools", "workspace_id": "w",
            "runtime": {"machine_id": "near", "cwd": "/runtime/here"},
            "source_path": "/w", "executor_digest": format!("sha256:{}", "ab".repeat(32)),
        });
        let tools = cowboy::execution_environment::ExecutionBinding::from_record(tools);
        let subagent = |child: &str| {
            format!(
                "INSERT INTO subagent_sessions(subagent_id,parent_session_id,child_session_id,\
                 operation_id,args_hash,owner_user_id,provider_account_id,runtime_machine_id,\
                 target_machine_id,type_name,role,workspace_mode,state,cleanup_state,\
                 created_at_ms,updated_at_ms) VALUES('sub-{child}','parent','{child}',\
                 'op-{child}','h','o','account','near','far','t','r','share','running',\
                 'unconfirmed',1,1)"
            )
        };
        let deleted = async |id: &str| {
            let kept = store.load_restore_index().await.unwrap();
            !kept.iter().any(|row| row.meta.id == id)
        };
        let stop = async || stop_account_subagents(&state, "account").await.unwrap();
        store.execute_for_test(&subagent("never")).await.unwrap();
        assert!(stop().await);

        let runtime = RemoteRuntime::for_test(state.hub.clone(), Vec::new());
        runtime.connect_for_test();
        runtime.await_inventory_for_test(false);
        let machine = here.machine_id.clone();
        state.runtime_router.install(machine, Arc::clone(&runtime));
        // This Machine answers the stop of a worker at once.
        let there = Arc::clone(&runtime);
        let answers = tokio::spawn(async move {
            loop {
                there.answer_stops_for_test(true).await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        store.execute_for_test(&subagent("here")).await.unwrap();
        assert!(!stop().await, "nothing says where its tools are");
        assert!(state.hub.session_info("here").is_some());
        state.hub.delete_session("here");
        state.hub.create_session(crate::core::SessionRegistration {
            id: "here".into(),
            provider: here.provider.clone(),
            provider_account_id: here.provider_account_id.clone(),
            provider_version: here.provider_version.clone(),
            provider_generation_digest: here.provider_generation_digest.clone(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "near".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: Some(tools),
            cwd: "/runtime/here".into(),
            title: String::new(),
            origin: here.origin,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        assert!(!stop().await, "the Machine of its tools is away");
        let (tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
        let control = &state.machine_control;
        let protocol = crate::machine_protocol::MACHINE_PROTOCOL_VERSION;
        let connection = control.install("tools".into(), "one".into(), false, protocol, tx);
        let mut closed = async || {
            let command = tokio::time::timeout(Duration::from_secs(9), asked.recv()).await;
            let Ok(Some(MachineCommand::Execution { request_id, .. })) = command else {
                panic!("the tools were not asked");
            };
            let answer = MachineEvent::ExecutionResponse {
                request_id,
                response: Box::new(ExecutionResponse::Closed),
            };
            control.record_remote(&connection, answer);
        };
        let (ended, ()) = tokio::join!(stop(), closed());
        assert!(!ended, "the Machine of its worker is not connected");
        assert!(state.hub.session_info("here").is_some());
        // The Machine of its worker connects again before it has answered the stop.
        let connects = || {
            let runtime = RemoteRuntime::for_test(state.hub.clone(), Vec::new());
            runtime.connect_for_test();
            runtime.await_inventory_for_test(false);
            let near = "near".to_owned();
            state.runtime_router.install(near, Arc::clone(&runtime));
            runtime
        };
        // The stop itself: the turn is cancelled before it.
        let asked = async |runtime: &RemoteRuntime| {
            for _ in 0..100 {
                if runtime.stop_answer("here") == crate::remote_runtime::StopAnswer::Waiting {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            false
        };
        let first = connects();
        let again = async {
            closed().await;
            assert!(asked(&first).await);
            let second = connects();
            assert!(asked(&second).await, "its new connection got no stop");
            assert!(state.hub.session_info("here").is_some());
            second.answer_stops_for_test(true).await;
        };
        let (ended, ()) = tokio::join!(stop(), again);
        assert!(ended);
        answers.abort();
        assert!(state.hub.session_info("here").is_none());
        assert!(deleted("here").await);

        store.execute_for_test(&subagent("lost")).await.unwrap();
        assert!(!stop().await, "the Hub does not have it");
        assert!(!deleted("lost").await);
        // A person can say that it has ended, but not of one that is not stopping.
        assert!(!store.end_subagent_by_hand("sub-other", 2).await.unwrap());
        assert!(store.end_subagent_by_hand("sub-lost", 2).await.unwrap());
        assert!(stop().await);
        store.execute_for_test(&subagent("runs")).await.unwrap();
        assert!(!store.end_subagent_by_hand("sub-runs", 2).await.unwrap());

        let unreadable = "ALTER TABLE subagent_sessions RENAME TO gone";
        store.execute_for_test(unreadable).await.unwrap();
        assert!(stop_account_subagents(&state, "account").await.is_err());
    }

    /// Every known agent has stopped, or there is none. Each step that erases something
    /// on a Machine or here waits for `ready_for_erasure`.
    #[tokio::test]
    async fn no_cleanup_begins_while_the_agents_of_a_session_are_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"));
        let store = store.await.unwrap();
        store.migrate().await.unwrap();
        fixture(&store).await;
        let vault = crate::provider_service::ProviderAuthService::open(&dir.path().join("vault"));
        let vault = vault.unwrap();
        let router = RuntimeRouter::new();
        let control = crate::machine_control::MachineControl::default();
        for (unknown, subagents, stopped) in [
            (UNKNOWN_SESSION, true, false),
            ("[]", false, false),
            ("[]", true, true),
        ] {
            let change = format!(
                "UPDATE provider_account_operations SET \
                 result=json_set(result,'$.revocation.sessions',json('{unknown}')) \
                 WHERE operation_id='revoke'"
            );
            store.execute_for_test(&change).await.unwrap();
            let report = pass::run(
                &store,
                &router,
                &control,
                &vault,
                OWNER,
                "revoke",
                |_| async { Ok(()) },
                |_| async move {
                    anyhow::ensure!(subagents, "unreadable");
                    Ok(true)
                },
            );
            assert_eq!(
                report.await.unwrap().ready_for_erasure(),
                stopped,
                "{unknown}"
            );
        }
    }

    #[cfg(feature = "machine-host")]
    #[tokio::test]
    async fn account_pass_keeps_offline_targets_and_resumes_without_repeating_stops() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("batch.sqlite").display()
        );
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let key = fixture(&store).await;
        let router = RuntimeRouter::new();
        let runtime = RemoteRuntime::for_account_stop_test(key);
        router.install("step-machine".into(), runtime.clone());
        let (pass, ()) = tokio::join!(
            batch::stop_sessions(&store, &router, OWNER, "revoke"),
            ack_next(&runtime, true)
        );
        assert_batch_progress(pass.unwrap());
        drop(store);
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        assert_batch_progress(
            batch::stop_sessions(&store, &router, OWNER, "revoke")
                .await
                .unwrap(),
        );
        assert!(runtime.pending_for_test().is_empty());
    }

    #[cfg(feature = "machine-host")]
    #[tokio::test]
    async fn account_pass_keeps_partial_failures_and_never_claims_logout() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(
            &format!("sqlite://{}", dir.path().join("store.db").display()),
            dir.path().join("artifacts"),
        )
        .await
        .unwrap();
        store.migrate().await.unwrap();
        let key = fixture(&store).await;
        let router = RuntimeRouter::new();
        let runtime = RemoteRuntime::for_account_stop_test(key);
        router.install("step-machine".into(), runtime.clone());
        let vault =
            crate::provider_service::ProviderAuthService::open(&dir.path().join("vault")).unwrap();
        let machine_control = crate::machine_control::MachineControl::default();
        let (report, ()) = tokio::join!(
            pass::run(
                &store,
                &router,
                &machine_control,
                &vault,
                OWNER,
                "revoke",
                |operation| async move {
                    assert_eq!(operation, "login");
                    anyhow::bail!("fixture error must not leak into public report")
                },
                |_| async { Ok(true) },
            ),
            ack_next(&runtime, true)
        );
        let report = serde_json::to_value(report.unwrap()).unwrap();
        assert_eq!(report["status"], "revoking");
        assert_eq!(report["native_logout"], "pending");
        assert_eq!(report["logins"][0]["state"], "failed");
        assert_eq!(report["sessions"][0]["state"], "pending");
        assert_eq!(report["sessions"][1]["state"], "stopped");
        assert!(!report.to_string().contains("fixture error"));
        let retry = pass::run(
            &store,
            &router,
            &machine_control,
            &vault,
            OWNER,
            "revoke",
            |_| std::future::pending::<Result<()>>(),
            |_| async { Ok(true) },
        )
        .await
        .unwrap();
        let retry = serde_json::to_value(retry).unwrap();
        assert_eq!(retry["logins"][0]["state"], "pending");
        assert_eq!(retry["sessions"][1]["state"], "stopped");
        assert!(runtime.pending_for_test().is_empty());
        let receipt = store
            .provider_account_receipt(OWNER, "revoke")
            .await
            .unwrap()
            .unwrap();
        let value = super::super::receipt_value(&receipt);
        assert_eq!(value["status"], "revoking");
        assert_eq!(value["completion_state"], "unconfirmed");
        assert!(
            pass::run(
                &store,
                &router,
                &machine_control,
                &vault,
                "other-owner",
                "revoke",
                |_| async { panic!("wrong owner cannot cancel") },
                |_| async { Ok(true) },
            )
            .await
            .is_err()
        );
    }

    fn assert_batch_progress(pass: Vec<batch::SessionStop>) {
        assert_eq!(pass.len(), 2);
        assert_eq!(pass[0].session_id, "offline-session");
        assert!(matches!(&pass[0].outcome, Ok(Step::Pending)));
        assert_eq!(pass[1].session_id, "session");
        assert!(matches!(&pass[1].outcome, Ok(Step::Stopped(_))));
    }

    #[cfg(feature = "machine-host")]
    async fn ack_next(runtime: &RemoteRuntime, accepted: bool) {
        use crate::runtime_wire::{CoreCommand, Frame};
        let (session_id, command_id) = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                for command in runtime.pending_for_test() {
                    if let CoreCommand::QuiesceAccountSession {
                        session_id,
                        command_id,
                        ..
                    } = command
                    {
                        return (session_id, command_id);
                    }
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        runtime
            .project_trace_fixture(Frame::CommandAck {
                busy: None,
                session_id,
                command_id,
                accepted,
                reason: (!accepted).then(|| "still running".into()),
            })
            .await;
    }

    #[cfg(feature = "machine-host")]
    #[tokio::test]
    async fn stop_driver_records_only_positive_ack_and_replays_without_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("step.sqlite").display()
        );
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let key = fixture(&store).await;
        let router = RuntimeRouter::new();
        assert_eq!(
            stop_session(&store, &router, OWNER, "revoke", "session")
                .await
                .unwrap(),
            Step::Pending
        );
        let runtime = RemoteRuntime::for_account_stop_test(key);
        router.install("step-machine".into(), runtime.clone());
        let (refused, ()) = tokio::join!(
            stop_session(&store, &router, OWNER, "revoke", "session"),
            ack_next(&runtime, false)
        );
        assert_eq!(refused.unwrap(), Step::Refused("still running".into()));
        assert!(
            store
                .provider_account_stop(OWNER, "revoke", "session")
                .await
                .unwrap()
                .is_none()
        );
        let (stopped, ()) = tokio::join!(
            stop_session(&store, &router, OWNER, "revoke", "session"),
            ack_next(&runtime, true)
        );
        let Step::Stopped(evidence) = stopped.unwrap() else {
            panic!("positive stop")
        };
        assert_eq!(
            store
                .provider_account_stop(OWNER, "revoke", "session")
                .await
                .unwrap(),
            Some(evidence.clone())
        );
        runtime.disconnect();
        assert_eq!(
            stop_session(&store, &router, OWNER, "revoke", "session")
                .await
                .unwrap(),
            Step::Stopped(evidence)
        );
        assert!(runtime.pending_for_test().is_empty());
    }

    #[tokio::test]
    async fn replacement_runtime_cannot_complete_the_old_connections_step() {
        let router = RuntimeRouter::new();
        let old = RemoteRuntime::for_test(Hub::new(), vec![]);
        old.connect_for_test();
        router.install("machine".into(), old.clone());
        let old_epoch = old.account_stop_connection().unwrap();
        assert!(current(&router, "machine", &old, old_epoch));
        old.connect_for_test();
        assert!(!current(&router, "machine", &old, old_epoch));
        let reconnected_epoch = old.account_stop_connection().unwrap();
        let replacement = RemoteRuntime::for_test(Hub::new(), vec![]);
        replacement.connect_for_test();
        router.install("machine".into(), replacement.clone());
        assert!(!current(&router, "machine", &old, reconnected_epoch));
        let epoch = replacement.account_stop_connection().unwrap();
        assert!(current(&router, "machine", &replacement, epoch));
        replacement.disconnect();
        assert!(!current(&router, "machine", &replacement, epoch));
    }
}
