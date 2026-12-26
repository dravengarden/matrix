//! The end of an account: what the plan captures, the proof that each part of it is gone,
//! and the completion.
use super::native::{completion, request, session};
use super::*;
use crate::provider_account::{
    LoginStopObservation, LoginStopRequest, NativeLogoutObservation, NativeLogoutRequest,
    WorkerExitObservation, WorkerExitRequest,
};
use crate::session_agent_key::SessionAgentKey;
use crate::store::provider_accounts::portable::{PortableCall, RemoteWipe, Use};
use crate::store::provider_accounts::{logins::native_logout, revocation as stages};

const REVOKE: &str = "revoke";

impl Book<'_> {
    async fn readiness(&mut self, owner: &str) {
        let store = self.store;
        let ready = store.provider_revocation_readiness(owner, REVOKE).await;
        self.note(&format!("{owner}: what is missing"), ready).await;
        let done = store.complete_provider_revocation(owner, REVOKE).await;
        self.note(&format!("{owner}: complete"), done).await;
    }

    async fn found(&mut self, owner: &str, account: &ProviderAccountId) {
        let store = self.store;
        let found = store.provider_account_revocation(owner, account).await;
        self.note(
            &format!("{owner}: the revocation"),
            found.map(|found| found.map(|(id, _)| id)),
        )
        .await;
        let done = store.completed_provider_account_revocations(owner).await;
        self.note(&format!("{owner}: what is over"), done).await;
        let page = store.provider_account_revocations(None).await;
        let page = page.map(|page| format!("{:?} {:?}", page.operations, page.next));
        self.note("revocations of all owners", page).await;
    }
}

/// An account of the vault: its key is wiped here and on each Machine.
#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn portable(book: &mut Book<'_>) {
    // Helen
    const OWNER: &str = "68656c656e0000000000000000000000";
    let store = book.store;
    let account = book.owner(OWNER, "codex").await;
    let input = request(&account, MACHINE);
    let claim = book.claim(OWNER, "vault", &input).await.unwrap();
    book.dispatch(OWNER, "vault", &claim).await;
    let refused = book.claim(OWNER, "refused", &input).await.unwrap();
    let reason = crate::store::provider_accounts::logins::DispatchRejection::CleanupRequired;
    store
        .reject_provider_login(OWNER, "refused", &refused, reason)
        .await
        .unwrap();
    let marked = store.with_portable_account(
        OWNER,
        &account,
        Use::Commit,
        PortableCall::Vault,
        |_| true,
        || async { Ok(()) },
    );
    let marked = marked.await;
    book.note("the first key", marked).await;
    book.found(OWNER, &account).await;
    book.change(
        OWNER,
        REVOKE,
        Change::BeginRevocation {
            id: account.clone(),
        },
    )
    .await;
    book.change(
        OWNER,
        "revoke-again",
        Change::BeginRevocation {
            id: account.clone(),
        },
    )
    .await;
    book.change(
        OWNER,
        "enable",
        Change::SetEnabled {
            id: account.clone(),
            enabled: true,
        },
    )
    .await;
    book.claim(OWNER, "late", &input).await;
    book.found(OWNER, &account).await;
    book.readiness(OWNER).await;

    let mut stop = stages::login_stops::Evidence {
        login_operation: "vault".into(),
        machine_id: MACHINE.into(),
        recipient_fingerprint: recipient(3),
        observation: LoginStopObservation {
            request: LoginStopRequest {
                account_id: account.clone(),
                provider_id: "codex".into(),
                login_request_id: claim.receipt.request_id.clone(),
            },
            process_started: true,
            leader_exited: false,
            candidate_removed: true,
            process_tree_exited: false,
        },
    };
    let running = store
        .record_provider_login_stop(OWNER, REVOKE, &stop, || true)
        .await;
    book.note("a sign-in that still runs", running).await;
    stop.observation.leader_exited = true;
    stop.observation.process_tree_exited = true;
    for (step, operation, current) in [
        ("the end of a sign-in for another operation", "create", true),
        ("the end of a sign-in over an old connection", REVOKE, false),
        ("the end of a sign-in", REVOKE, true),
        ("the end of a sign-in again", REVOKE, false),
    ] {
        let done = store
            .record_provider_login_stop(OWNER, operation, &stop, || current)
            .await;
        book.note(step, done).await;
    }
    let mut wipe = RemoteWipe {
        machine_id: MACHINE.into(),
        recipient_fingerprint: recipient(3),
        generation: 2,
    };
    let early = store
        .record_portable_remote_wipe(OWNER, REVOKE, &wipe, || true)
        .await;
    book.note("a wipe on a Machine before that of the vault", early)
        .await;
    for generation in [2, 2, 3] {
        let done = store
            .record_portable_local_wipe(OWNER, REVOKE, generation)
            .await;
        book.note(&format!("the wipe of the vault at {generation}"), done)
            .await;
    }
    book.readiness(OWNER).await;
    for (step, machine, seed, generation) in [
        ("an old wipe on a Machine", MACHINE, 3, 1),
        ("a wipe of another enrolment", MACHINE, 4, 2),
        ("a wipe on a Machine", MACHINE, 3, 2),
        ("a wipe on the other Machine", OTHER_MACHINE, 4, 2),
    ] {
        wipe = RemoteWipe {
            machine_id: machine.into(),
            recipient_fingerprint: recipient(seed),
            generation,
        };
        let done = store
            .record_portable_remote_wipe(OWNER, REVOKE, &wipe, || true)
            .await;
        book.note(step, done).await;
    }
    book.readiness(OWNER).await;
    book.readiness(OWNER).await;
    book.found(OWNER, &account).await;
}

/// A native account with a session, a browser and a sign-in.
#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn native(book: &mut Book<'_>) {
    // Irene
    const OWNER: &str = "6972656e650000000000000000000000";
    const CLAUDE: &str = "claude-code";
    let store = book.store;
    let account = book.owner(OWNER, CLAUDE).await;
    let input = request(&account, MACHINE);
    let done = book.sign_in(OWNER, "one", &input, CLAUDE).await;
    let meta = session("session-revoked", OWNER, &done);
    store
        .insert_native_session(OWNER, "one", &done, &meta)
        .await
        .unwrap();
    book.change(
        OWNER,
        "browser",
        Change::SetBrowserEnabled {
            id: account.clone(),
            enabled: true,
        },
    )
    .await;
    store
        .admit_browser_placement(OWNER, &account, MACHINE, "b-9", 60)
        .await
        .unwrap()
        .unwrap();
    book.change(
        OWNER,
        REVOKE,
        Change::BeginRevocation {
            id: account.clone(),
        },
    )
    .await;
    book.found(OWNER, &account).await;
    let traffic = store
        .with_native_session_binding(OWNER, "one", &done, &meta.id, || async { Ok("yes") })
        .await;
    book.note("may the session still send", traffic).await;

    let mut evidence = stages::stops::Evidence {
        account_id: account.clone(),
        session_id: meta.id.clone(),
        machine_id: MACHINE.into(),
        recipient_fingerprint: recipient(4),
        tree_exit: None,
    };
    let key = SessionAgentKey::new(&meta.id, 1);
    let plan = store
        .provider_account_receipt(OWNER, REVOKE)
        .await
        .unwrap()
        .unwrap()
        .revocation
        .unwrap();
    let target = &plan.sessions[0];
    let current = store.current_revocation_agent_key(target, &account).await;
    book.note("the agent to stop", current.map(|key| format!("{key:?}")))
        .await;
    book.note(
        "is the target retired",
        store.revocation_target_retired(OWNER, REVOKE, target).await,
    )
    .await;
    let sent = store
        .dispatch_provider_account_stop(OWNER, REVOKE, &evidence, || Ok("sent"))
        .await;
    book.note("stop at another enrolment", sent).await;
    evidence.recipient_fingerprint = recipient(3);
    let other = SessionAgentKey::new(&meta.id, 2);
    let sent = store
        .dispatch_provider_account_agent_stop(OWNER, REVOKE, &other, &evidence, || Ok("sent"))
        .await;
    book.note("stop another agent", sent).await;
    let sent = store
        .dispatch_provider_account_stop(OWNER, REVOKE, &evidence, || Ok("sent"))
        .await;
    book.note("stop", sent).await;
    for (step, current) in [
        ("stopped, over an old connection", false),
        ("stopped", true),
        ("stopped again", false),
    ] {
        let kept = store
            .record_provider_account_stop(OWNER, REVOKE, &evidence, || current)
            .await;
        book.note(step, kept).await;
    }
    book.readiness(OWNER).await;
    evidence.tree_exit = Some(WorkerExitObservation {
        request: WorkerExitRequest {
            agent_no: None,
            stop_command_id: None,
            account_id: account.clone(),
            session_id: meta.id.clone(),
        },
        launch_id: uuid::Uuid::from_u128(8),
    });
    let kept = store
        .record_provider_account_agent_stop(OWNER, REVOKE, &key, &evidence, || true)
        .await;
    book.note("the processes ended", kept).await;
    let mut conflict = evidence.clone();
    conflict.tree_exit.as_mut().unwrap().launch_id = uuid::Uuid::from_u128(9);
    let kept = store
        .record_provider_account_stop(OWNER, REVOKE, &conflict, || true)
        .await;
    book.note("the processes of another launch", kept).await;
    book.note(
        "read the stop",
        store.provider_account_stop(OWNER, REVOKE, &meta.id).await,
    )
    .await;
    book.note(
        "read the stop of the agent",
        store.provider_account_agent_stop(OWNER, REVOKE, &key).await,
    )
    .await;
    book.note(
        "read no stop",
        store
            .provider_account_agent_stop(OWNER, REVOKE, &other)
            .await
            .map(|stop| stop.is_none()),
    )
    .await;

    native_logout_steps(book, OWNER, &done).await;
    let mut browser = stages::browser_revocations::Evidence {
        machine_id: MACHINE.into(),
        instance_id: "b-1".into(),
        operation_id: "browser-gone".into(),
        profile_revision: 2,
        observed_at_ms: 70,
    };
    let wrong = store
        .record_provider_browser_revocation(OWNER, REVOKE, &browser, || true)
        .await;
    book.note("the end of another browser", wrong).await;
    browser.instance_id = "b-9".into();
    for (step, current) in [
        ("the end of the browser over an old connection", false),
        ("the end of the browser", true),
        ("the end of the browser again", false),
    ] {
        let kept = store
            .record_provider_browser_revocation(OWNER, REVOKE, &browser, || current)
            .await;
        book.note(step, kept).await;
    }
    book.readiness(OWNER).await;
    book.found(OWNER, &account).await;
}

async fn native_logout_steps(
    book: &mut Book<'_>,
    owner: &str,
    done: &crate::store::provider_accounts::logins::NativeCompletion,
) {
    let store = book.store;
    let mut logout = native_logout::Completion {
        revocation_operation: REVOKE.into(),
        machine_id: MACHINE.into(),
        recipient_fingerprint: recipient(3),
        observation: NativeLogoutObservation {
            request: NativeLogoutRequest {
                account_id: done.profile.account_id.clone(),
                provider_id: done.profile.provider_id.clone(),
                generation: 1,
                login_request_id: done.profile.request_id.clone(),
                operation_id: REVOKE.into(),
            },
            succeeded: None,
            profile_cleaned: false,
            process_trees_exited: false,
            credential_cleared: None,
            history_retained: None,
        },
    };
    let sent = store
        .with_native_logout_dispatch(owner, "one", &logout, || Ok("sent"))
        .await;
    book.note("log out", sent).await;
    logout.observation.succeeded = Some(true);
    logout.observation.process_trees_exited = true;
    for (step, cleaned, current) in [
        ("logged out over an old connection", false, false),
        ("logged out", false, true),
        ("logged out and cleaned", true, true),
        ("logged out again", true, false),
    ] {
        logout.observation.profile_cleaned = cleaned;
        let kept = store
            .record_native_logout_completion(owner, "one", &logout, || current)
            .await;
        book.note(step, kept).await;
    }
}

/// An account with grants, and one whose Machine has a system user for it.
#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn granted(book: &mut Book<'_>) {
    // Julia
    const OWNER: &str = "6a756c69610000000000000000000000";
    // Karin
    const SECOND: &str = "6b6172696e0000000000000000000000";
    let store = book.store;
    let account = book.owner(OWNER, "codex").await;
    let committed = book
        .prepare(
            "prepare",
            OWNER,
            "committed",
            &super::grants::prepare(&account, 1),
        )
        .await
        .unwrap();
    store
        .finish_provider_grant(OWNER, &committed, 1)
        .await
        .unwrap();
    book.prepare(
        "prepare",
        OWNER,
        "pending",
        &super::grants::prepare(&account, 2),
    )
    .await;
    book.change(
        OWNER,
        REVOKE,
        Change::BeginRevocation {
            id: account.clone(),
        },
    )
    .await;
    for (step, grant, evidence) in [
        (
            "a wipe of the wrong kind",
            "committed",
            stages::LocalWipe::CancelledDiscarded,
        ),
        (
            "the wipe of a grant",
            "committed",
            stages::LocalWipe::Wiped { generation: 2 },
        ),
        (
            "the wipe of a grant again",
            "committed",
            stages::LocalWipe::Wiped { generation: 3 },
        ),
        (
            "the wipe of a cancelled grant",
            "pending",
            stages::LocalWipe::CancelledDiscarded,
        ),
        (
            "the wipe of no grant",
            "unknown",
            stages::LocalWipe::CancelledDiscarded,
        ),
    ] {
        let kept = store
            .with_provider_local_wipe(OWNER, REVOKE, grant, |_| Ok(evidence))
            .await;
        book.note(step, kept).await;
    }
    let seen = store
        .with_provider_grant_revocation(OWNER, REVOKE, "committed", |grant| Ok(grant.phase.clone()))
        .await;
    book.note("clean up a grant", seen).await;
    book.readiness(OWNER).await;
    for (step, generation, current) in [
        ("the old wipe on the Machine", 1, true),
        ("the wipe on the Machine over an old connection", 2, false),
        ("the wipe on the Machine", 2, true),
        ("the wipe on the Machine again", 2, false),
        ("another wipe on the Machine", 3, true),
    ] {
        let wipe = stages::remote_wipes::Evidence {
            grant_operation: "committed".into(),
            machine_id: MACHINE.into(),
            recipient_fingerprint: recipient(3),
            generation,
        };
        let kept = store
            .record_provider_remote_wipe(OWNER, REVOKE, &wipe, || current)
            .await;
        book.note(step, kept).await;
    }
    book.readiness(OWNER).await;

    let account = book.owner(SECOND, "antigravity").await;
    let input = crate::store::provider_accounts::logins::Request {
        method: "google-account".into(),
        ..request(&account, MACHINE)
    };
    let claim = store
        .claim_native_provider_login(SECOND, "one", &input)
        .await
        .unwrap();
    book.dispatch(SECOND, "one", &claim).await;
    let done = completion("antigravity", &claim);
    let kept = store
        .record_native_login_completion(SECOND, "one", &done)
        .await;
    book.note("complete", kept).await;
    book.change(
        SECOND,
        REVOKE,
        Change::BeginRevocation {
            id: account.clone(),
        },
    )
    .await;
    let receipt = store
        .provider_account_receipt(SECOND, REVOKE)
        .await
        .unwrap()
        .unwrap();
    let asked = stages::account_removals::request(&receipt, REVOKE, MACHINE).unwrap();
    for (step, user_removed, seed, current) in [
        ("the user is still there", false, 3, true),
        ("removed at another enrolment", true, 4, true),
        ("removed over an old connection", true, 3, false),
        ("removed", true, 3, true),
        ("removed again", true, 3, false),
    ] {
        let evidence = stages::account_removals::Evidence {
            machine_id: MACHINE.into(),
            observation: stages::account_removals::RemoveObservation {
                request: asked.clone(),
                home_removed: true,
                user_removed,
            },
            observed_at_ms: 80,
            recipient_fingerprint: Some(recipient(seed)),
        };
        let kept = store
            .record_provider_account_removal(SECOND, REVOKE, &evidence, || current)
            .await;
        book.note(step, kept).await;
    }
    book.readiness(SECOND).await;
    book.found(SECOND, &account).await;
    let last = sql::query_scalar("SELECT MAX(rowid) FROM provider_account_operations");
    let last: i64 = last.fetch_one(&store.sqlite().pool).await.unwrap();
    let page = store.provider_account_revocations(Some(last)).await;
    book.note(
        "revocations after the last one",
        page.map(|page| page.operations.len()),
    )
    .await;
}
