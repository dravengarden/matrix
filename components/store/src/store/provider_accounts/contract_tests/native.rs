//! Sign-ins: into the vault of an account, and natively on a Machine with its generations,
//! sessions, renewals, transitions and the logout of the kill switch.
use super::metadata::identity;
use super::*;
use crate::provider_account::{
    NativeLogoutObservation, NativeLogoutRequest, NativeProfileReceipt, PreparedBinding,
    WorkerExitObservation, WorkerExitRequest, account_stop_command_id,
};
use crate::session_agent_key::SessionAgentKey;
use crate::store::provider_accounts::logins::{
    Claim, DispatchRejection, DispatchScope, NativeCompletion, Request, native_logout,
};
use crate::store::provider_accounts::portable::{PortableCall, SignInLogin, Use};
use crate::store::provider_accounts::revocation::stops::Evidence;
use crate::store::provider_accounts::transitions::{BindingCommit, Intent, Request as Transition};

pub(super) fn request(account: &ProviderAccountId, machine: &str) -> Request {
    Request {
        account_id: account.clone(),
        machine_id: machine.into(),
        provider_version: "1.0.0".into(),
        generation_digest: "sha256:fixture".into(),
        method: "native".into(),
    }
}

pub(super) fn completion(provider: &str, claim: &Claim) -> NativeCompletion {
    let (receipt, input) = (&claim.receipt, &claim.receipt.input);
    NativeCompletion {
        machine_id: input.machine_id.clone(),
        recipient_fingerprint: recipient(3),
        profile: NativeProfileReceipt {
            account_id: input.account_id.clone(),
            provider_id: provider.into(),
            request_id: receipt.request_id.clone(),
            generation: receipt.native_generation.unwrap(),
            method: input.method.clone(),
            provider_version: input.provider_version.clone(),
            generation_digest: input.generation_digest.clone(),
            auth_contract_fingerprint: "contract".into(),
            identity: identity("person"),
        },
    }
}

impl Book<'_> {
    pub(super) async fn claim(
        &mut self,
        owner: &str,
        operation: &str,
        input: &Request,
    ) -> Option<Claim> {
        let claim = self
            .store
            .claim_provider_login(owner, operation, input)
            .await;
        let (noted, claim) = match claim {
            Ok(claim) => (
                Ok(json!({"fresh": claim.fresh, "receipt": claim.receipt})),
                Some(claim),
            ),
            Err(error) => (Err(error), None),
        };
        self.note(&format!("{owner}: claim {operation}"), noted)
            .await;
        claim
    }

    pub(super) async fn dispatch(&mut self, owner: &str, operation: &str, claim: &Claim) {
        let registry_revision = self.registry(owner).await.revision;
        let scope = DispatchScope {
            registry_revision,
            recipient_fingerprint: recipient(3),
        };
        self.dispatch_in(owner, operation, claim, &scope).await;
    }

    async fn dispatch_in(
        &mut self,
        owner: &str,
        operation: &str,
        claim: &Claim,
        scope: &DispatchScope,
    ) {
        let sent = self
            .store
            .with_provider_login_dispatch(owner, operation, claim, scope, || Ok("sent"));
        let sent = sent.await;
        self.note(&format!("{owner}: dispatch {operation}"), sent)
            .await;
    }

    /// A native sign-in from its claim to its binding.
    pub(super) async fn sign_in(
        &mut self,
        owner: &str,
        operation: &str,
        input: &Request,
        provider: &str,
    ) -> NativeCompletion {
        let claim = self.claim(owner, operation, input).await.unwrap();
        self.dispatch(owner, operation, &claim).await;
        let done = completion(provider, &claim);
        let recorded = self
            .store
            .record_native_login_completion(owner, operation, &done)
            .await;
        self.note(&format!("{owner}: complete {operation}"), recorded)
            .await;
        let revision = self.registry(owner).await.revision;
        let bound = self
            .store
            .bind_native_login_identity(owner, operation, &done, revision)
            .await;
        self.note(
            &format!("{owner}: bind {operation}"),
            bound.map(|registry| registry.revision),
        )
        .await;
        done
    }
}

pub(super) fn session(id: &str, owner: &str, done: &NativeCompletion) -> crate::model::SessionMeta {
    serde_json::from_value(json!({
        "id": id,
        "provider": done.profile.provider_id,
        "provider_version": done.profile.provider_version,
        "provider_generation_digest": done.profile.generation_digest,
        "provider_account_id": done.profile.account_id,
        "provider_auth_generation": done.profile.generation,
        "machine_id": done.machine_id,
        "cwd": "/fixture",
        "title": id,
        "origin": "web",
        "status": "starting",
        "owner_user_id": owner,
    }))
    .unwrap()
}

#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn vault(book: &mut Book<'_>) {
    // Clara
    const OWNER: &str = "636c6172610000000000000000000000";
    let store = book.store;
    let account = book.owner(OWNER, "codex").await;
    let input = request(&account, MACHINE);
    book.claim(OWNER, "no good", &input).await;
    let empty = Request {
        method: String::new(),
        ..input.clone()
    };
    book.claim(OWNER, "vault", &empty).await;
    book.claim("nobody", "vault", &input).await;
    let claim = book.claim(OWNER, "vault", &input).await.unwrap();
    let again = book.claim(OWNER, "vault", &input).await.unwrap();
    book.claim(OWNER, "vault", &request(&account, OTHER_MACHINE))
        .await;
    let wrong = |registry_revision, seed| DispatchScope {
        registry_revision,
        recipient_fingerprint: recipient(seed),
    };
    book.dispatch_in(OWNER, "vault", &again, &wrong(1, 3)).await;
    book.dispatch_in(OWNER, "vault", &claim, &wrong(0, 3)).await;
    book.dispatch_in(OWNER, "vault", &claim, &wrong(1, 4)).await;
    book.dispatch(OWNER, "vault", &claim).await;
    book.dispatch(OWNER, "vault", &claim).await;
    let request_id = claim.receipt.request_id.clone();
    let found = store
        .provider_login_operation_for_request(OWNER, &request_id)
        .await;
    book.note("the operation of a request", found).await;
    let found = store
        .provider_login_operation_for_request("nobody", &request_id)
        .await;
    book.note("the operation of a request of another", found)
        .await;

    for (step, machine, checked, subject, floor) in [
        (
            "sign in from another Machine",
            OTHER_MACHINE,
            true,
            "person",
            4,
        ),
        (
            "sign in after the request ran out",
            MACHINE,
            false,
            "person",
            4,
        ),
        ("sign in", MACHINE, true, "person", 4),
        ("sign in again", MACHINE, true, "person", 5),
        ("sign in as another person", MACHINE, true, "another", 6),
    ] {
        let login = SignInLogin {
            request_id: &request_id,
            machine_id: machine,
        };
        let who = identity(subject);
        let precheck = || {
            anyhow::ensure!(checked, "authentication_request_expired");
            Ok(())
        };
        let write = |least| Ok((json!({"above": least}), floor));
        let done = store.commit_subscription_sign_in(OWNER, &account, &who, login, precheck, write);
        let done = done.await;
        book.note(step, done).await;
    }
    for owner in [OWNER, "nobody"] {
        let first = store.first_vault_sign_in(owner, &account).await.unwrap();
        let latest = store.latest_vault_sign_in(owner, &account).await.unwrap();
        book.note(
            &format!("the vault sign-ins of {owner}"),
            Ok((first, latest)),
        )
        .await;
        let least = store.native_generation_floor(owner, &account).await;
        book.note(&format!("the highest native generation of {owner}"), least)
            .await;
    }

    let cancelled = book.claim(OWNER, "cancelled", &input).await.unwrap();
    book.note(
        "cancel",
        store.cancel_provider_login(OWNER, "cancelled").await,
    )
    .await;
    book.note(
        "cancel again",
        store.cancel_provider_login(OWNER, "cancelled").await,
    )
    .await;
    book.note(
        "cancel nothing",
        store.cancel_provider_login(OWNER, "unknown").await,
    )
    .await;
    book.dispatch(OWNER, "cancelled", &cancelled).await;
    let rejected = book.claim(OWNER, "rejected", &input).await.unwrap();
    for (step, reason) in [
        ("reject", DispatchRejection::CleanupRequired),
        ("reject again", DispatchRejection::CleanupRequired),
        (
            "reject for another reason",
            DispatchRejection::StartRejected,
        ),
    ] {
        let done = store
            .reject_provider_login(OWNER, "rejected", &rejected, reason)
            .await;
        book.note(step, done).await;
    }
    book.dispatch(OWNER, "rejected", &rejected).await;
    book.note(
        "a receipt",
        store.provider_login_receipt(OWNER, "vault").await,
    )
    .await;
    book.note(
        "no receipt",
        store.provider_login_receipt("nobody", "vault").await,
    )
    .await;
    portable_use(book, OWNER, &account).await;
}

/// What a holder of a key in the vault may do under the lock of the owner.
async fn portable_use(book: &mut Book<'_>, owner: &str, account: &ProviderAccountId) {
    let store = book.store;
    let meta: crate::model::SessionMeta = serde_json::from_value(json!({
        "id": "session-vault", "provider": "codex", "provider_version": "1.0.0",
        "provider_generation_digest": "sha256:fixture", "provider_account_id": account,
        "provider_auth_generation": 5, "machine_id": MACHINE, "cwd": "/fixture", "title": "vault",
        "origin": "web", "status": "starting", "owner_user_id": owner,
    }))
    .unwrap();
    let mut wrong = meta.clone();
    wrong.provider_version = "2.0.0".into();
    let person = identity("person");
    for (step, usage, serves) in [
        ("use for another Provider", Use::Commit, false),
        ("use to commit", Use::Commit, true),
        ("use to sign in", Use::SignIn(&person), true),
        ("use to observe", Use::Observe, true),
        (
            "use by a session that is not there",
            Use::Existing(&meta),
            true,
        ),
        ("use to insert a session", Use::Insert(&meta), true),
        ("use by the session", Use::Existing(&meta), true),
        ("use by another release of it", Use::Existing(&wrong), true),
    ] {
        let used = store.with_portable_account(
            owner,
            account,
            usage,
            PortableCall::Other,
            |_| serves,
            || async { Ok("used") },
        );
        let used = used.await;
        book.note(step, used).await;
    }
    let failed = store.with_portable_account(
        owner,
        account,
        Use::Observe,
        PortableCall::Usage,
        |_| true,
        || async {
            anyhow::bail!("the action failed");
            #[allow(unreachable_code)]
            Ok(())
        },
    );
    let failed = failed.await;
    book.note("use with an action that fails", failed).await;
}

pub(super) async fn sign_ins(book: &mut Book<'_>) {
    // Dora
    const OWNER: &str = "646f7261000000000000000000000000";
    const CLAUDE: &str = "claude-code";
    let store = book.store;
    let account = book.owner(OWNER, CLAUDE).await;
    let input = request(&account, MACHINE);
    book.reads(OWNER, &account).await;
    let claim = book.claim(OWNER, "one", &input).await.unwrap();
    book.reads(OWNER, &account).await;
    let one = completion(CLAUDE, &claim);
    let revision = book.registry(OWNER).await.revision;
    let early = store
        .bind_native_login_identity(OWNER, "one", &one, revision)
        .await;
    book.note("bind before it is complete", early.map(drop))
        .await;
    book.dispatch(OWNER, "one", &claim).await;
    let mut wrong = one.clone();
    wrong.profile.generation = 2;
    for (step, done) in [
        ("complete another generation", &wrong),
        ("complete", &one),
        ("complete again", &one),
    ] {
        let recorded = store
            .record_native_login_completion(OWNER, "one", done)
            .await;
        book.note(step, recorded).await;
    }
    for (step, revision) in [
        ("bind at an old revision", 0),
        ("bind", revision),
        ("bind again", revision),
    ] {
        let bound = store
            .bind_native_login_identity(OWNER, "one", &one, revision)
            .await;
        book.note(step, bound.map(|registry| registry.revision))
            .await;
    }
    book.reads(OWNER, &account).await;

    let meta = session("session-native", OWNER, &one);
    let mut foreign = meta.clone();
    foreign.provider_auth_generation = Some(9);
    book.note(
        "a session of another generation",
        store
            .insert_native_session(OWNER, "one", &one, &foreign)
            .await,
    )
    .await;
    book.note(
        "a session",
        store.insert_native_session(OWNER, "one", &one, &meta).await,
    )
    .await;
    book.note(
        "the login of a session",
        store
            .native_login_for_registered_session(OWNER, &meta.id)
            .await,
    )
    .await;
    book.note(
        "the login of no session",
        store
            .native_login_for_registered_session("nobody", &meta.id)
            .await,
    )
    .await;
    book.traffic(OWNER, &one, &meta).await;
    renewals(book, OWNER, &account, &one).await;

    // A second sign-in: first one that is given up, then one that is waited for.
    let given_up = book.claim(OWNER, "given-up", &input).await.unwrap();
    book.traffic(OWNER, &one, &meta).await;
    book.note(
        "give it up",
        store.cancel_provider_login(OWNER, "given-up").await,
    )
    .await;
    book.dispatch(OWNER, "given-up", &given_up).await;
    book.reads(OWNER, &account).await;
    let newer = Request {
        provider_version: "1.1.0".into(),
        generation_digest: "sha256:newer".into(),
        ..input.clone()
    };
    let two = book.sign_in(OWNER, "two", &newer, CLAUDE).await;
    book.reads(OWNER, &account).await;
    book.traffic(OWNER, &one, &meta).await;
    renewals(book, OWNER, &account, &one).await;
    transition(book, OWNER, &meta, &two).await;
    logout(book, OWNER, &account, &two).await;
    book.reads(OWNER, &account).await;
    let mut digests = store.native_login_generation_digests().await.unwrap();
    digests.sort();
    book.note("the releases that sign-ins need", Ok(digests))
        .await;
}

impl Book<'_> {
    /// What the readers of native sign-ins say about an account.
    async fn reads(&mut self, owner: &str, account: &ProviderAccountId) {
        let store = self.store;
        let current = store
            .native_login_for_session(owner, account, MACHINE)
            .await;
        self.note("the login for a new session", current).await;
        let pending = store.native_login_pending(owner, account, MACHINE).await;
        self.note("is a sign-in pending", pending).await;
        let receipts = store.native_login_receipts(owner, account, "", 10).await;
        let receipts = receipts.map(|all| {
            all.into_iter()
                .map(|one| one.request_id)
                .collect::<Vec<_>>()
        });
        self.note("the logins on each Machine", receipts).await;
        for generation in [1, 2, 3] {
            let login = store
                .native_login_for_generation(owner, account, MACHINE, generation)
                .await;
            let login = login.map(|login| login.map(|(operation, _)| operation));
            self.note(&format!("the login of generation {generation}"), login)
                .await;
        }
        let state = store
            .native_login_finalization_state(owner, account, MACHINE, 1)
            .await;
        self.note(
            "is generation 1 finalized",
            state.map(|state| format!("{state:?}")),
        )
        .await;
        self.note(
            "the Machines of an account",
            store.native_generation_machines(owner, account).await,
        )
        .await;
        let targets = store.native_logout_targets(owner, account).await;
        self.note(
            "what to log out",
            targets.map(|targets| format!("{targets:?}")),
        )
        .await;
    }

    /// What a worker of the session may send, start or report.
    async fn traffic(
        &mut self,
        owner: &str,
        done: &NativeCompletion,
        meta: &crate::model::SessionMeta,
    ) {
        let store = self.store;
        let new = store
            .with_native_login_binding(owner, "one", done, || Ok("yes"))
            .await;
        self.note("may a new session start", new).await;
        let sends = store
            .with_native_session_binding(owner, "one", done, &meta.id, || async { Ok("yes") })
            .await;
        self.note("may the session send", sends).await;
        let sends = store
            .with_native_session_release_binding(owner, "one", done, meta, || async { Ok("yes") })
            .await;
        self.note("may its release send", sends).await;
        for donor in [None, Some(1), Some(3)] {
            let reports = store
                .with_native_session_snapshot_binding(owner, "one", done, meta, donor, || async {
                    Ok("yes")
                })
                .await;
            self.note(&format!("may it report with {donor:?}"), reports)
                .await;
        }
        let starts = store
            .with_native_session_launch_binding(owner, "one", done, meta, |donor| async move {
                Ok(donor)
            })
            .await;
        self.note("with which generation does it start", starts)
            .await;
    }
}

async fn renewals(
    book: &mut Book<'_>,
    owner: &str,
    account: &ProviderAccountId,
    done: &NativeCompletion,
) {
    let store = book.store;
    let request = done.profile.request_id.as_str();
    for (step, owner, generation, request, at) in [
        (
            "a renewal for an owner without accounts",
            "nobody",
            1,
            request,
            10,
        ),
        ("a renewal for a generation to come", owner, 9, request, 10),
        ("a renewal for another request", owner, 1, "another", 10),
        ("a renewal", owner, 1, request, 10),
        ("an older renewal", owner, 1, request, 9),
        ("a newer renewal", owner, 1, request, 20),
    ] {
        let kept = store
            .record_native_login_renewal(
                owner, account, MACHINE, generation, request, "refresh", at,
            )
            .await;
        book.note(step, kept).await;
    }
    let read = store.native_login_renewal(owner, account, MACHINE).await;
    book.note(
        "read the renewal",
        read.map(|renewal| format!("{renewal:?}")),
    )
    .await;
    for at in [15, 25] {
        let cleared = store
            .clear_native_login_renewal(owner, account, MACHINE, 1, at)
            .await;
        book.note(&format!("clear it with an attempt at {at}"), cleared)
            .await;
    }
    let read = store.native_login_renewal(owner, account, MACHINE).await;
    book.note(
        "read the renewal",
        read.map(|renewal| format!("{renewal:?}")),
    )
    .await;
    let kept = store
        .mark_native_login_finalized(owner, account, MACHINE, done.profile.generation)
        .await;
    book.note("finalize", kept).await;
}

#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
async fn transition(
    book: &mut Book<'_>,
    owner: &str,
    meta: &crate::model::SessionMeta,
    target: &NativeCompletion,
) {
    let store = book.store;
    let intent = Intent {
        request: Transition {
            session_id: meta.id.clone(),
            account_id: meta.provider_account_id.clone(),
            machine_id: meta.machine_id.clone(),
            provider: meta.provider.clone(),
            from_version: meta.provider_version.clone(),
            from_digest: meta.provider_generation_digest.clone(),
            from_generation: 1,
            target_login_operation: "two".into(),
        },
        target: target.clone(),
    };
    let mut wrong = intent.clone();
    wrong.request.from_digest = "sha256:stale".into();
    let plugin = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/claude-code/provider.json"
    ));
    let plugin: Value = serde_json::from_str(plugin).unwrap();
    let commit = BindingCommit {
        behavior: serde_json::from_value(plugin["runtime"]["behavior"].clone()).unwrap(),
    };

    book.note(
        "plan with a stale release",
        store
            .plan_native_session_transition(owner, "move", &wrong)
            .await,
    )
    .await;
    book.note(
        "plan",
        store
            .plan_native_session_transition(owner, "move", &intent)
            .await,
    )
    .await;
    book.note(
        "plan again",
        store
            .plan_native_session_transition(owner, "move", &intent)
            .await,
    )
    .await;
    book.note(
        "another plan with that ID",
        store
            .plan_native_session_transition(owner, "move", &wrong)
            .await,
    )
    .await;
    book.stage(owner).await;
    let early = store
        .commit_native_session_transition(owner, "move", &commit)
        .await;
    book.note("commit before the stop", early).await;
    for (request, operation) in [("send the stop", "move"), ("send no stop", "unknown")] {
        let sent = store
            .dispatch_native_session_transition_stop(owner, operation, |_| Ok("sent"))
            .await;
        book.note(request, sent).await;
    }
    let mut evidence = Evidence {
        account_id: meta.provider_account_id.clone(),
        session_id: meta.id.clone(),
        machine_id: meta.machine_id.clone(),
        recipient_fingerprint: target.recipient_fingerprint.clone(),
        tree_exit: None,
    };
    let early = store
        .record_native_session_transition_stop(owner, "move", &evidence, || true)
        .await;
    book.note("a stop without the end of the processes", early)
        .await;
    let stopped = WorkerExitObservation {
        request: WorkerExitRequest {
            agent_no: None,
            stop_command_id: Some(account_stop_command_id(
                "migration:move",
                &SessionAgentKey::new(&meta.id, 1),
                &meta.provider_account_id,
            )),
            account_id: meta.provider_account_id.clone(),
            session_id: meta.id.clone(),
        },
        launch_id: uuid::Uuid::from_u128(5),
    };
    evidence.tree_exit = Some(stopped.clone());
    for (step, current) in [
        ("a stop of an old connection", false),
        ("a stop", true),
        ("the stop again", false),
    ] {
        let recorded = store
            .record_native_session_transition_stop(owner, "move", &evidence, || current)
            .await;
        book.note(step, recorded).await;
    }
    book.stage(owner).await;
    book.note(
        "commit",
        store
            .commit_native_session_transition(owner, "move", &commit)
            .await,
    )
    .await;
    book.note(
        "commit again",
        store
            .commit_native_session_transition(owner, "move", &commit)
            .await,
    )
    .await;
    book.stage(owner).await;
    let admitted = PreparedBinding {
        operation: "move".into(),
        stopped,
        target: target.profile.clone(),
    };
    let mut other = admitted.clone();
    other.stopped.launch_id = uuid::Uuid::from_u128(6);
    for (step, admitted) in [
        ("finish for another launch", &other),
        ("finish", &admitted),
        ("finish again", &admitted),
    ] {
        let done = store
            .finish_native_session_transition(owner, "move", admitted, || Ok(()))
            .await;
        book.note(step, done).await;
    }
    book.stage(owner).await;
}

impl Book<'_> {
    async fn stage(&mut self, owner: &str) {
        let store = self.store;
        for operation in ["move", "unknown"] {
            let stage = store
                .native_session_transition_stage(owner, operation)
                .await
                .unwrap();
            let plan = store
                .native_session_transition(owner, operation)
                .await
                .unwrap();
            let stop = store
                .native_session_transition_stop(owner, operation)
                .await
                .unwrap();
            let commit = store
                .native_session_transition_commit(owner, operation)
                .await
                .unwrap();
            let finished = store
                .native_session_transition_finished(owner, operation)
                .await
                .unwrap();
            let has = json!({"stage": stage, "plan": plan.is_some(), "stop": stop.is_some(),
                "commit": commit.is_some(), "finished": finished});
            self.note(&format!("the transition {operation}"), Ok(has))
                .await;
        }
    }
}

/// The logout of the kill switch, which keeps the account.
async fn logout(
    book: &mut Book<'_>,
    owner: &str,
    account: &ProviderAccountId,
    done: &NativeCompletion,
) {
    let store = book.store;
    let operation = "control-logout-fixture";
    let mut logout = native_logout::Completion {
        revocation_operation: operation.into(),
        machine_id: MACHINE.into(),
        recipient_fingerprint: recipient(4),
        observation: NativeLogoutObservation {
            request: NativeLogoutRequest {
                account_id: account.clone(),
                provider_id: done.profile.provider_id.clone(),
                generation: done.profile.generation,
                login_request_id: done.profile.request_id.clone(),
                operation_id: operation.into(),
            },
            succeeded: Some(true),
            profile_cleaned: false,
            process_trees_exited: true,
            credential_cleared: Some(true),
            history_retained: Some(true),
        },
    };
    let refused = store.record_control_logout(owner, "two", &logout).await;
    book.note("a logout of another enrolment", refused).await;
    logout.recipient_fingerprint = recipient(3);
    book.note(
        "a logout",
        store.record_control_logout(owner, "two", &logout).await,
    )
    .await;
    book.note(
        "the logout again",
        store.record_control_logout(owner, "two", &logout).await,
    )
    .await;
    logout.observation.succeeded = Some(false);
    let other = store.record_control_logout(owner, "two", &logout).await;
    book.note("another logout of that generation", other).await;
}
