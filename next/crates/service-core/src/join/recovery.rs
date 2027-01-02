//! Native inbox recovery. No Machine link or dispatch operation is available here.
use super::*;
use ledger::Status;
use rusqlite::OptionalExtension;

fn tree_choice(id: &str) -> Option<(&str, &str)> {
    id.split_once(':')
        .filter(|(a, t)| matches!(*a, "use" | "fresh" | "retry") && t.starts_with("worktree-"))
}
impl Joined {
    pub(super) fn failure(&self, session: &str) -> Result<Option<ledger::Entry>> {
        let mut first = None;
        for row in self.db.troubled(&key(session))? {
            if row.blocks {
                return Ok(Some(row));
            }
            if row.reason.is_some()
                && matches!(row.item.status, Status::Waiting | Status::Held(_))
                && (first.is_none()
                    || matches!(
                        row.item.input,
                        a::Input::WorkerEvent(_) | a::Input::EffectResult(_)
                    ))
            {
                first = Some(row)
            }
        }
        Ok(first)
    }

    pub(super) fn issue(&self, session: &str, reg: &Registration) -> Result<Option<InputIssue>> {
        use crate::execution::{Reason, State};
        let state = if let Some(router) = &self.execution {
            router.state(session)?
        } else if crate::execution::reserved(&self.db, session)? {
            Some(State::Held(Reason::Interrupted))
        } else {
            None
        };
        if state == Some(State::Recovering) {
            return Ok(Some(InputIssue {
                input_id: format!("execution:{session}"),
                state: IssueState::Held,
                reason: "Recovering the original workspace on the code Machine.".into(),
            }));
        }
        if state == Some(State::Verifying) {
            return Ok(Some(InputIssue {
                input_id: format!("execution:{session}"),
                state: IssueState::Held,
                reason: "Checking the original workspace on the code Machine before continuing."
                    .into(),
            }));
        }
        if matches!(
            state,
            Some(State::Closing | State::Closed | State::Held(Reason::UnconfirmedClose))
        ) {
            return Ok(Some(InputIssue {
                input_id: format!("execution:{session}"),
                state: IssueState::Held,
                reason: "The workspace of this session was closed to delete it. Delete the session again, or go on in a new one."
                    .into(),
            }));
        }
        if let Some(State::Held(reason)) = state {
            let ticket = self
                .execution
                .as_ref()
                .map(|r| r.ticket(session))
                .transpose()?
                .flatten();
            if reason == Reason::Lost
                && ticket.is_none()
                && let Some(router) = &self.execution
                && let Some(id) = router.recovery_id(session)?
            {
                let ended = self
                    .db
                    .read_with(|tx| machine::view(tx, session))?
                    .is_some_and(|v| v.exited);
                let detail = if ended {
                    "Code Machine lost the workspace process. With both Machines online, use Reevaluate to replace it on the original worktree. In-memory state will be lost. No tool command will be repeated."
                } else {
                    "Code Machine lost the workspace process. End the worker first, then use Reevaluate to recover the original worktree."
                };
                return Ok(Some(InputIssue {
                    input_id: format!("recover:{id}"),
                    state: IssueState::Held,
                    reason: detail.into(),
                }));
            }
            if ticket.is_none()
                && matches!(
                    reason,
                    Reason::CodeOffline | Reason::WorkerOffline | Reason::Interrupted
                )
                && let Some(issue) = self.unsent_start(session, reg)?
            {
                return Ok(Some(issue));
            }
            // Both Machines are there and the worker is not. What a person can
            // do is to end it, not to reconnect.
            if ticket.is_none()
                && reason == Reason::Interrupted
                && self
                    .db
                    .read_with(|tx| machine::view(tx, session))?
                    .is_some_and(|v| v.unreachable && !v.exited)
                && let Some(issue) = self.end_issue(session)?
            {
                return Ok(Some(issue));
            }
            let detail = match reason {
                Reason::WorkerOffline
                    if self
                        .db
                        .read_with(|tx| crate::execution::stopping(tx, session))?
                        == Some(crate::execution::Stopped::Ended) =>
                {
                    "Worker Machine offline. Its commands were stopped on the Machine with the files. The turn ends when the worker Machine is back."
                }
                Reason::Lost => "Code Machine lost the workspace process.",
                Reason::Capacity => {
                    "Execution is full. End an idle worker or delete a session for good to free a place."
                }
                Reason::Proof => {
                    "Code workspace ownership is unconfirmed. Restore the original workspace and reconnect the Machines."
                }
                Reason::UnknownCall => "Execution paused.",
                Reason::CodeOffline => {
                    "Code Machine offline. An open tool call may have run. Nothing will run locally."
                }
                Reason::WorkerOffline => {
                    "Worker Machine offline. Reconnect it to verify the worker."
                }
                Reason::InvalidBinding => {
                    "The workspace was refused, or its project is not set up on that Machine any more. Check the project and the Machine."
                }
                Reason::Storage => "Execution storage unavailable or full.",
                _ => {
                    "Execution interrupted. Reconnect both Machines to verify the original worker and workspace."
                }
            };
            return Ok(Some(InputIssue {
                input_id: format!("execution:{}", ticket.as_deref().unwrap_or(session)),
                state: IssueState::Held,
                reason: if ticket.is_some() {
                    format!(
                        "{detail} A command outcome is unknown. Check the workspace, then dismiss this warning to acknowledge it. The command will not run again."
                    )
                } else {
                    detail.into()
                },
            }));
        }
        if let Some(input_id) = self
            .db
            .read_with(|tx| machine::answer_refusal(tx, session))?
        {
            return Ok(Some(InputIssue {
                input_id,
                state: IssueState::Held,
                reason: if reg.provider == "codex" && self.pinned_native(session)? {
                    "The provider refused the sign-in of this session. It began with an earlier sign-in of its Machine, which a new one does not replace. Start a new session to continue."
                } else if reg.provider == "codex" {
                    "The provider refused the sign-in of this session. The account and its other sessions go on. Reload this session to use the current sign-in, then dismiss this warning. If it is refused again, start a new session."
                } else if reg.provider == "antigravity" {
                    "The outcome of the last turn is not proven. Review this session before continuing its queue."
                } else {
                    "The model refused to answer. Review this session before continuing its queue."
                }
                .into(),
            }));
        }
        if let Some(v) = self.db.read_with(|tx| machine::view(tx, session))? {
            if v.uncertain_effect
                && !v.exited
                && !v.unreachable
                && let Some(issue) = self.end_issue(session)?
            {
                return Ok(Some(issue));
            }
            if v.crashed && !v.exited && !v.unreachable {
                if let Some(n) = v.uncertain_sequence {
                    return Ok(Some(InputIssue {
                        input_id: format!("worker:{}", v.binding.epoch),
                        state: IssueState::Held,
                        reason: format!(
                            "Worker crashed, still running. Action {n} has an uncertain outcome. Check the workspace. Only a person can acknowledge it: Resume ends the worker."
                        ),
                    }));
                }
                return Ok(Some(InputIssue {
                    input_id: format!("worker:{}", v.binding.epoch),
                    state: IssueState::Held,
                    reason: "Worker crashed, still running. Resume ends it and starts the session again.".into(),
                }));
            }
            if !self.permits_session_launch(reg, &v.binding.launch.provider) {
                return Ok(Some(InputIssue {
                    input_id: format!("provider:{}", v.binding.epoch),
                    state: IssueState::Held,
                    reason: "Check the worker route. This session cannot use its launch provider."
                        .into(),
                }));
            }
            if v.uncertain_effect && !v.exited && !v.unreachable {
                return Ok(Some(InputIssue {
                    input_id: format!("uncertain:{}",v.binding.epoch),
                    state: IssueState::Held,
                    reason: "The outcome of a worker action is uncertain. Check the workspace, then choose End to acknowledge the action and end the worker.".into(),
                }));
            }
            if let Some(reason) = self.login_reason(reg, &v.binding) {
                return Ok(Some(InputIssue {
                    input_id: format!("login:{}", v.binding.epoch),
                    state: IssueState::Held,
                    reason: reason.into(),
                }));
            }
            if v.exited && v.missing_conversation() {
                return Ok(Some(InputIssue{input_id:format!("thread:{}",v.binding.epoch),state:IssueState::Held,
                    reason:"The previous provider conversation cannot be resumed. No new worker was started.".into()}));
            }
            if let Some((input_id, detail)) = v.start_failure {
                if let Some(issue) = self.end_issue(session)? {
                    return Ok(Some(issue));
                }
                return Ok(Some(InputIssue {
                    input_id,
                    state: IssueState::Held,
                    reason: format!("Machine start failed. {detail}"),
                }));
            }
            if v.worker_limit {
                return Ok(Some(InputIssue {input_id:format!("worker:{}",v.binding.epoch),state:IssueState::Held,reason:"Machine connection has reached its limit of 64 live workers. End an idle worker to free a slot.".into()}));
            }
            if v.worker_fault {
                return Ok(Some(InputIssue {
                input_id: format!("worker:{}", v.binding.epoch),
                state: IssueState::Held,
                reason: "Worker identity or events did not match. Waiting for a matching worker snapshot.".into(),
            }));
            }
        }
        if let Some(input_id) = self.db.read_with(|tx| machine::unbound(tx, session))? {
            return Ok(Some(InputIssue {
                reason: self
                    .db
                    .read_with(|tx| machine::issue_reason(tx, &input_id))?,
                input_id,
                state: IssueState::Held,
            }));
        }
        if let Some(issue) = self.end_issue(session)? {
            return Ok(Some(issue));
        }
        if self.db.read_with(|tx| match machine::view(tx, session)? {
            Some(v) => super::answers::waiting(tx, &v),
            None => Ok(false),
        })? {
            return Ok(Some(InputIssue{input_id:"approval".into(),state:IssueState::Waiting,reason:"Approval outcome unknown. Waiting for the worker to confirm whether the question is still open.".into()}));
        }
        let Some(row) = self.failure(session)? else {
            if let Some(issue) = self.unsent_issue(session, reg)? {
                return Ok(Some(issue));
            }
            return self.dispatch_error(session);
        };
        Ok(Some(InputIssue {
            input_id: row.input_id,
            state: if matches!(row.item.status, Status::Held(_)) {
                IssueState::Held
            } else {
                IssueState::Waiting
            },
            reason: row
                .reason
                .unwrap_or_else(|| "Review required".into())
                .chars()
                .take(512)
                .collect(),
        }))
    }

    pub(super) fn private_issue(owner: &Principal, summary: &mut Summary) {
        if !owner.signed_in() {
            summary.login_scope = None;
            summary.update = None;
            summary.automatic = None;
            summary.memory_notice = None;
        }
        if let Principal::Agent(_) = owner
            && let Some(issue) = &mut summary.issue
        {
            // CLI callers may see their own Machine start diagnostic, never
            // private Pack evaluation details or unrelated account issues.
            if issue.input_id == "workspace"
                && issue.reason.starts_with(machine_link::UNTRUSTED_WORKSPACE)
                || issue
                    .reason
                    .strip_prefix("Machine start failed. ")
                    .is_some_and(|detail| match &summary.start {
                        Start::Refused(r) => r.reason == detail,
                        Start::Unknown(u) => u.attempt_id == issue.input_id,
                        _ => false,
                    })
            {
                return;
            }
            issue.reason = match issue.state {
                IssueState::Held => "Person review required.",
                IssueState::Waiting => "Waiting for evaluation.",
            }
            .into();
        }
    }

    pub(super) fn held(&self, session: &str) -> Result<bool> {
        self.db.holds(&key(session))
    }
    pub(super) fn blocked(&self, session: &str) -> Result<bool> {
        if self.db.read_with(|tx| manage::resting(tx, session))? {
            return Ok(true);
        }
        // During a person's re-evaluation, resume has reopened the same row.
        // No later command or reservation may pass it before its commit.
        Ok(self.failure(session)?.is_some_and(|r| {
            matches!(
                r.item.input,
                a::Input::WorkerEvent(_) | a::Input::EffectResult(_)
            )
        }))
    }

    pub(super) fn review_exists(&self, session: &str, op: &str) -> Result<bool> {
        self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_reviews WHERE session=? AND operation=?)",
                (session, op),
                |r| r.get(0),
            )?)
        })
    }

    pub(super) async fn reevaluate(&self, owner: &Principal, q: &Reevaluate) -> Result<Response> {
        ensure!(matches!(owner, Principal::Person(_)), "person required");
        let session = &q.session;
        let actor = key(session);
        ensure!(
            !self.registration(session)?.owner.automated(),
            "automation cannot be retried"
        );
        let principal = serde_json::to_vec(owner)?;
        let receipt = Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            stopping: None,
            operation: q.operation.clone(),
            session: session.clone(),
            start: None,
        });
        let prior = self.db.read_with(|tx| {
            let found=tx.query_row(
                "SELECT input_id,principal FROM service_reviews WHERE session=? AND operation=?",
                (session,&q.operation),
                |r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))
            ).optional()?;
            Ok(found)
        })?;
        if let Some((id, by)) = prior {
            ensure!(id == q.input_id && by == principal, "operation conflict");
            if id.starts_with("recover:")
                || id.starts_with(person_send::PREFIX)
                || tree_choice(&id).is_some()
            {
                return Ok(receipt);
            }
            ensure!(
                self.db.item(&actor, &id)?.is_some_and(|i| matches!(
                    i.status,
                    Status::Evaluated(_) | Status::Recorded(..) | Status::Possible(_)
                )),
                "review not completed"
            );
            return Ok(receipt);
        }
        ensure!(!self.db.needs_review(), "review required");
        let record = |tx: &rusqlite::Transaction<'_>| -> Result<()> {
            ensure!(
                !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                    (session, command(&q.operation)),
                    |r| r.get::<_, bool>(0)
                )?,
                "operation conflict"
            );
            tx.execute(
                "INSERT INTO service_reviews VALUES(?,?,?,?)",
                (session, &q.operation, &q.input_id, principal),
            )?;
            Ok(())
        };
        if q.input_id.starts_with(person_send::PREFIX) {
            self.retry_unsent(session, owner, q, record)?;
            return Ok(receipt);
        }
        if let Some((choice, ticket)) = tree_choice(&q.input_id) {
            ensure!(owner.signed_in(), "signed-in person required");
            self.db.write_with(|tx| {
                Self::choose_tree(tx, session, choice, ticket)?;
                record(tx)
            })?;
            self.wake_dispatch();
            return Ok(receipt);
        }
        if let Some(id) = q.input_id.strip_prefix("recover:") {
            let router = self.execution.as_ref().context("execution unavailable")?;
            if let Some(v) = self.db.read_with(|tx| machine::view(tx, session))? {
                ensure!(v.exited, "worker not resolved");
                router
                    .ended(&v)
                    .map_err(|_| anyhow::anyhow!("worker not resolved"))?;
            }
            router.recover_workspace(session, id, |tx| {
                ensure!(
                    machine::view(tx, session)?.is_some_and(|v| v.exited),
                    "worker not resolved"
                );
                record(tx)
            })?;
            self.wake_dispatch();
            return Ok(receipt);
        }
        let row = self.failure(session)?.context("wrong held input")?;
        ensure!(
            row.input_id == q.input_id && matches!(row.item.status, Status::Held(_)),
            "wrong held input"
        );
        let worker = if matches!(row.item.input, a::Input::WorkerEvent(_)) {
            Some(self.db.read_with(|tx| {
                let worker = tx.query_row(
                    "SELECT worker FROM service_runs WHERE session=? AND exited=0",
                    [session],
                    |r| r.get::<_, String>(0),
                )?;
                Ok(worker)
            })?)
        } else {
            None
        };
        // A parked timer was already due. Reuse the committed due time, never
        // a client-supplied clock or the time of another waiting input.
        let now = if let a::Input::Timer(timer) = &row.item.input {
            let latest = self.db.read(&actor, None)?.context("missing timer owner")?;
            let mut rev = latest.expected_rev + 1;
            loop {
                let turn = self
                    .db
                    .read(&actor, Some(rev))?
                    .context("missing timer owner")?;
                if let Some(wake) = turn.proposal.timers.iter().find(|w| &w.timer == timer) {
                    break wake.due_ms;
                }
                ensure!(rev > 1, "missing timer");
                rev -= 1;
            }
        } else {
            0
        };
        // A receipt authorizes one review only. Replaying it must never reopen
        // an input that the replacement Pack has itself refused.
        self.db.write_with(record)?;
        self.db.resume(&actor, &row.input_id)?;
        ensure!(
            self.db
                .next(&actor, now)?
                .is_some_and(|(id, _)| id == row.input_id),
            "pending input changed"
        );
        if let Some(worker) = worker {
            self.follow_limit(session, &worker, now, 1, 0).await?;
        } else {
            self.durable(session, now, None, Some(&row.input_id))
                .await?;
        }
        Ok(receipt)
    }

    /// Sweep once on reopen. Return sessions needing another pass or review.
    pub async fn recover(&self, now: u64) -> Result<Vec<String>> {
        let mut pending = Vec::new();
        if !self.db.needs_review() {
            self.whole("notices", &self.defer_notices());
            self.finish_retirements(&mut pending)?;
        }
        let mut work = BTreeMap::<String, Vec<String>>::new();
        let mut after = String::new();
        loop {
            let actors = self.db.due(now, &after, 32)?;
            if actors.is_empty() {
                break;
            }
            for actor in actors {
                if let Some(session) = actor.strip_prefix("session:")
                    && self.mine(session, "recover")
                {
                    work.entry(session.into()).or_default();
                }
                if let Some(session) = actor
                    .strip_prefix("end:")
                    .or_else(|| actor.strip_prefix("steer:"))
                    .or_else(|| actor.strip_prefix("aside:"))
                    && self.mine(session, "recover")
                    && self.drain_control(&actor, now).is_err()
                {
                    self.dispatch_status(session, true)?;
                    pending.push(session.to_owned());
                }
                after = actor;
            }
        }
        let mut cursor = 0;
        loop {
            let page = self.db.read_with(|tx| {
                Ok(transcript::streams(
                    tx,
                    transcript::Streams::Pending,
                    cursor,
                    32,
                )?)
            })?;
            if page.is_empty() {
                break;
            }
            for entry in page {
                cursor = entry.ordinal;
                if !self.mine(&entry.session, "recover") {
                    continue;
                }
                work.entry(entry.session).or_default().push(entry.epoch);
            }
        }
        let mut jobs = tokio::task::JoinSet::new();
        let mut names = std::collections::HashMap::new();
        for (session, workers) in work {
            let (s, name) = (self.clone(), session.clone());
            let job = jobs.spawn(async move { s.drain(&session, workers, now).await.is_ok() });
            names.insert(job.id(), name);
        }
        while let Some(job) = jobs.join_next_with_id().await {
            let (id, drained) = match job {
                Ok(done) => done,
                // One that panicked is as little drained as one that failed.
                Err(error) => (error.id(), false),
            };
            if !drained && let Some(session) = names.remove(&id) {
                pending.push(session)
            }
        }
        if !self.db.needs_review() {
            self.retire_closed(now, &mut pending).await?;
            self.end_account_workers(&mut pending)?;
            self.continue_ends(&mut pending)?;
            self.recover_steers(now, &mut pending)?;
            let pushed = super::wait::IN_PASS.scope((), self.push_rest()).await;
            self.whole("messages", &pushed);
            let told = super::wait::IN_PASS.scope((), self.call_notices(now)).await;
            self.whole("notices", &told);
        }
        pending.sort();
        pending.dedup();
        Ok(pending)
    }

    pub(super) async fn drain(&self, session: &str, workers: Vec<String>, now: u64) -> Result<()> {
        let actor = key(session);
        ensure!(!self.held(session)?, "session held");
        for worker in workers {
            let stream = transcript::Stream::new(session, &worker)?;
            let target = self.db.read_with(|tx| Ok(stream.position(tx)?.received))?;
            loop {
                let through = self.db.read_with(|tx| Ok(stream.position(tx)?.through))?;
                if through >= target {
                    break;
                }
                if self
                    .db
                    .next(&actor, now)?
                    .is_some_and(|(_, input)| !matches!(input, a::Input::WorkerEvent(_)))
                {
                    self.step(session, now).await?;
                } else {
                    self.follow_limit(session, &worker, now, 1, target).await?;
                    ensure!(
                        self.db.read_with(|tx| Ok(stream.position(tx)?.through))? > through,
                        "no progress"
                    );
                }
            }
        }
        while let Some((_, input)) = self.db.next(&actor, now)? {
            ensure!(
                !matches!(input, a::Input::WorkerEvent(_)),
                "missing transcript"
            );
            self.step(session, now).await?;
        }
        Ok(())
    }
}

#[test]
fn execution_offline_is_visible() -> Result<()> {
    use machine_link::{Execution, Line};
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("ledger"), &dir.path().join("witness"))?;
    let joined = Joined::new(db, Arc::new(Catalog::default()), "scope".into()).with_execution(
        crate::execution::Target {
            service: "service".into(),
            worker: "worker".into(),
            code: "code".into(),
            workspace: "project".into(),
            source_path: "/project".into(),
            executor_digest: format!("sha256:{}", "a".repeat(64)),
            worker_service: None,
        },
    )?;
    let network = joined.execution.as_ref().unwrap();
    let (tx, _rx) = tasks::Signal::pair();
    network
        .online(
            Line {
                machine: "worker".into(),
                generation: 1,
            },
            tx,
        )
        .unwrap();
    let mut launch = machine_wire::StartSession {
        session_id: "n-test".into(),
        ..Default::default()
    };
    assert!(network.place("worker", &mut launch).is_err());
    let reg = Registration {
        delegation: None,
        scope: None,
        owner: Principal::Person("owner".into()),
        provider: "fixture".into(),
        digest: "digest".into(),
        creation: "first".into(),
        idle_restart: false,
    };
    let issue = joined
        .issue("n-test", &reg)?
        .context("missing execution hold")?;
    assert!(matches!(issue.state, IssueState::Held));
    assert!(issue.reason.contains("Code Machine offline"));
    Ok(())
}

#[cfg(test)]
#[tasks::test]
async fn only_a_person_can_dismiss_the_exact_unknown_tool_result() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("ledger"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let joined = Joined::new(db, Arc::new(Catalog::default()), "scope".into()).with_execution(
        crate::execution::Target {
            service: "service".into(),
            worker: "worker".into(),
            code: "code".into(),
            workspace: "project".into(),
            source_path: "/project".into(),
            executor_digest: format!("sha256:{}", "a".repeat(64)),
            worker_service: None,
        },
    )?;
    let person = Principal::Person("owner".into());
    let agent = Principal::Agent("n-other".into());
    let reg = Registration {
        delegation: None,
        scope: None,
        owner: person.clone(),
        provider: "fixture".into(),
        digest: "digest".into(),
        creation: "first".into(),
        idle_restart: false,
    };
    joined.db.write_with(|tx|{
        tx.execute("INSERT INTO service_sessions VALUES('n-test',?)",[serde_json::to_vec(&reg)?])?;
        tx.execute("INSERT INTO execution_pending VALUES('n-test','one','first'),('n-test','two','second')",[])?;
        Ok(())
    })?;
    let issue = joined.issue("n-test", &reg)?.unwrap();
    assert_eq!(issue.input_id, "execution:first");
    assert!(issue.reason.contains("dismiss"));
    let mut q = Dismiss {
        tag: DismissTag::Dismiss,
        session: "n-test".into(),
        operation: "review".into(),
        input_id: issue.input_id,
    };
    assert!(joined.dismiss(&agent, &q).is_err());
    joined.dismiss(&person, &q)?;
    joined.dismiss(&person, &q)?;
    q.operation = "another".into();
    assert!(joined.dismiss(&person, &q).is_err());
    assert_eq!(
        joined.issue("n-test", &reg)?.unwrap().input_id,
        "execution:second"
    );
    let recovery = Reevaluate {
        tag: ReevaluateTag::Reevaluate,
        session: q.session,
        operation: q.operation,
        input_id: "recover:wrong".into(),
    };
    assert!(joined.reevaluate(&agent, &recovery).await.is_err());
    Ok(())
}
