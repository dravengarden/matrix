use super::*;
use a::Outcome;
use ledger::Status;

fn unknown(session: &str, id: &str) -> Unknown {
    Unknown {
        reason: None,
        tag: UnknownTag::Unknown,
        attempt_id: id.into(),
        link: format!("/sessions/{session}"),
    }
}
fn starting(id: &str) -> Start {
    Start::Starting(Starting {
        tag: StartingTag::Starting,
        reason: "Waiting for worker readiness.".into(),
        attempt_id: id.into(),
    })
}
const STOPPED: &str = "stopped, waiting for a person to resume";

pub(super) fn gated_start(gate: StartGate) -> Option<Start> {
    Some(match gate {
        StartGate::CrashUntil(ms) => Start::Pending(Pending {
            tag: PendingTag::Waiting,
            reason: format!(
                "waiting after crashes until {:02}:{:02} UTC",
                ms / 3_600_000 % 24,
                ms / 60_000 % 60
            ),
        }),
        StartGate::Brake => Start::Held(Held {
            tag: HeldTag::Held,
            reason: "Crash brake needs a person to review it.".into(),
        }),
        StartGate::LoginPending | StartGate::LoginLost => Start::Held(Held {
            tag: HeldTag::Held,
            reason: "Waiting for login confirmation before starting.".into(),
        }),
        StartGate::AccountHold => Start::Held(Held {
            tag: HeldTag::Held,
            reason: "Account is on hold.".into(),
        }),
        _ => return None,
    })
}
fn waiting(reason: Wait) -> Visible {
    Visible::Waiting(Waiting {
        tag: WaitingTag::Waiting,
        reason,
    })
}
fn can_read(owner: &Principal, reg: &Registration) -> bool {
    owner == &reg.owner || matches!(owner, Principal::Person(_))
}

fn blank(session: &str, provider: &str, start: Start) -> Summary {
    Summary {
        shown: None,
        review_model: None,
        order: None,
        trash_root: None,
        trash_kept: None,
        trash_kept_reason: None,
        trash_version: None,
        call_asks: None,
        trash_waited_ms: None,
        trash_content: None,
        automation: None,
        automation_state: None,
        login_scope: None,
        update: None,
        agent: None,
        automatic: None,
        memory_notice: None,
        parent: None,
        call: None,
        calls_open: None,
        background: None,
        passive: None,
        task: None,
        broken: None,
        updating: None,
        watching: None,
        split_place: None,
        steer: None,
        wrap: None,
        options: None,
        mode: None,
        trashed_ms: None,
        files: None,
        tree: None,
        folder: None,
        changes: None,
        pulls: None,
        extensions: None,
        installs: None,
        repository: None,
        worktree: None,
        calls: None,
        commands: None,
        muted: None,
        paused: None,
        drafts: None,
        policy_revision: None,
        clear: None,
        again: None,
        holds: None,
        forked: None,
        fork_account: None,
        handoff_version: None,
        continued_from: None,
        handoff_resumed: None,
        title: String::new(),
        created_ms: 0,
        changed_ms: 0,
        last: 0,
        activity: Activity::Idle,
        approvals: 0,
        questions: 0,
        queued: 0,
        context: None,
        project: None,
        worker: None,
        issue: None,
        session: session.into(),
        provider: provider.into(),
        start,
    }
}

impl Joined {
    /// What can be told of a session whose own record cannot be read: that, and
    /// its name. It must neither vanish nor take the list with it.
    fn broken_summary(
        &self,
        session: &str,
        reg: Option<&Registration>,
        order: u64,
    ) -> Result<Summary> {
        let issue = obsolete::broken();
        let start = Start::Held(Held {
            tag: HeldTag::Held,
            reason: issue.reason.clone(),
        });
        let provider = reg.map_or("unknown", |r| r.provider.as_str());
        let mut row = blank(session, provider, start);
        row.order = Some(order);
        row.issue = Some(issue);
        row.project = reg.and_then(|r| r.project()).map(str::to_owned);
        row.title = session.into();
        use rusqlite::OptionalExtension;
        self.db.read_with(|tx| {
            row.trashed_ms = manage::trashed(tx, session)?;
            let known = tx
                .query_row(
                    "SELECT created,changed,title FROM service_activity WHERE session=?",
                    [session],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
                )
                .optional()?;
            if let Some((created, changed, title)) = known {
                (row.created_ms, row.changed_ms) = (created, changed);
                if !title.is_empty() {
                    row.title = title;
                }
            }
            Ok(())
        })?;
        Ok(row)
    }

    fn broken_page(
        &self,
        session: &str,
        reg: Option<&Registration>,
        order: u64,
    ) -> Result<Response> {
        Ok(Response::RecordPage(RecordPage {
            tag: RecordTag::Record,
            summary: self.broken_summary(session, reg, order)?,
            items: Vec::new(),
            next: None,
            stopped_queue: None,
            queue: None,
            pause_mark: None,
        }))
    }

    pub(super) fn summary(&self, session: &str, reg: &Registration) -> Result<Summary> {
        self.read_summary(session, reg, false)
    }

    fn read_summary(&self, session: &str, reg: &Registration, listing: bool) -> Result<Summary> {
        // Before all that is told of it. A later change makes this number old.
        let seen = self.db.read_with(|tx| content::version(tx, session))?;
        let first = self
            .db
            .read(&key(session), Some(self.run_revision(session)?))?;
        let floor = self.floor_reason(reg);
        let start = match first {
            None => Start::Pending(Pending {
                tag: PendingTag::Waiting,
                reason: "waiting for admission".into(),
            }),
            Some(t) => match t.proposal.effects.first() {
                None => {
                    let input = self.message(session, &command(&reg.creation))?;
                    let gate = &input["admission"];
                    if gate["held"] == true {
                        Start::Held(Held {
                            tag: HeldTag::Held,
                            reason: "Account is on hold.".into(),
                        })
                    } else if gate["spaced"] == false || gate["brake"] == true {
                        Start::Pending(Pending {
                            tag: PendingTag::Waiting,
                            reason: if gate["spaced"] == false {
                                "Waiting for the next permitted start."
                            } else {
                                "Starts are paused."
                            }
                            .into(),
                        })
                    } else {
                        Start::Held(Held {
                            tag: HeldTag::Held,
                            reason: "Start requires review.".into(),
                        })
                    }
                }
                Some(e) if e.kind != "start_worker" => bail!("unexpected start effect"),
                Some(e) => match self.db.attempt(&e.effect_id)? {
                    Some((scope, attempt, _))
                        if scope != self.scope
                            || attempt.session != session
                            || attempt.attempt_id != e.effect_id =>
                    {
                        bail!("foreign start")
                    }
                    Some((_, _, Some(Outcome::Written(_)))) => {
                        self.waiting_turn(session)?.unwrap_or(Start::Ready(Ready {
                            tag: ReadyTag::Ready,
                        }))
                    }
                    Some((_, _, Some(Outcome::NotWritten(n)))) => Start::Refused(Refused {
                        tag: RefusedTag::Refused,
                        reason: self.readable_proof(n.proof),
                    }),
                    Some((_, _, Some(Outcome::Unknown(_))))
                        if self.live_start(session, &e.effect_id) =>
                    {
                        starting(&e.effect_id)
                    }
                    Some((_, _, Some(Outcome::Unknown(_)))) => {
                        Start::Unknown(unknown(session, &e.effect_id))
                    }
                    None if self.call_withdrawn(session)? => Start::Held(Held {
                        tag: HeldTag::Held,
                        reason: "Nothing was sent. A new message starts it.".into(),
                    }),
                    None if floor.is_some() => Start::Held(Held {
                        tag: HeldTag::Held,
                        reason: floor.clone().unwrap_or_default(),
                    }),
                    None => gated_start((self.gate)(session))
                        .or_else(|| self.waiting_start(session, &e.effect_id))
                        .unwrap_or_else(|| starting(&e.effect_id)),
                    Some((_, _, None)) => starting(&e.effect_id),
                },
            },
        };
        let workspace = self.workspace_reason(session, reg)?;
        let mut start = if let Some(reason) = self
            .project_reason(
                session,
                reg,
                matches!(start, Start::Starting(_)) && workspace.is_none(),
            )?
            .or_else(|| {
                workspace.clone().filter(|_| {
                    matches!(
                        start,
                        Start::Starting(_) | Start::Pending(_) | Start::Held(_)
                    )
                })
            }) {
            Start::Held(Held {
                tag: HeldTag::Held,
                reason,
            })
        } else {
            start
        };
        let mut issue = self.issue(session, reg)?;
        if let Some(i) = &issue
            && let Some(detail) = i.reason.strip_prefix("Machine start failed. ")
        {
            match &mut start {
                Start::Refused(r) if i.input_id == r.reason => r.reason = detail.into(),
                Start::Unknown(u) if i.input_id == u.attempt_id => u.reason = Some(detail.into()),
                _ => {}
            }
        }
        // Without an answer of the Machine the proof is only the attempt's ID.
        if let Start::Refused(r) = &mut start
            && r.reason.len() == 64
            && r.reason.bytes().all(|b| b.is_ascii_hexdigit())
        {
            r.reason = "No worker started.".into();
        }
        if issue.is_none() && reg.project().is_some() {
            issue = self.project_issue(session)?;
        }
        if issue.is_none() {
            issue = workspace.map(|reason| InputIssue {
                input_id: "workspace".into(),
                state: IssueState::Held,
                reason,
            });
        }
        let issue = issue.or_else(|| {
            floor.map(|reason| InputIssue {
                input_id: "floor".into(),
                state: IssueState::Held,
                reason,
            })
        });
        let issue = match self.stopping(session)? {
            None => issue,
            Some(now) => Some(match issue {
                Some(i) => InputIssue {
                    reason: format!("{now} {}", i.reason).chars().take(512).collect(),
                    ..i
                },
                None => InputIssue {
                    input_id: "stopping".into(),
                    state: IssueState::Waiting,
                    reason: now,
                },
            }),
        };
        let mut summary = Summary {
            trash_content: seen,
            agent: if self.agent_profiles {
                self.db.read_with(|tx| profiles::binding(tx, session))?
            } else {
                None
            },
            project: reg.project().map(str::to_owned),
            issue,
            ..blank(session, &reg.provider, start)
        };
        self.describe(&mut summary, reg, listing)?;
        self.option_issue(&mut summary)?;
        Ok(summary)
    }

    /// Until the Machine with the files confirms it, no answer and no page may
    /// let a person think that a command has ended.
    pub(super) fn stopping(&self, session: &str) -> Result<Option<String>> {
        if self.execution.is_none() {
            return Ok(None);
        }
        Ok(
            match self
                .db
                .read_with(|tx| crate::execution::stopping(tx, session))?
            {
                Some(crate::execution::Stopped::Asked(machine)) => Some(format!(
                    "Stopping. Machine {machine} has not confirmed yet that the command has ended."
                )),
                _ => None,
            },
        )
    }

    /// For an answer that is given after its commit.
    pub(super) fn told_stopping(&self, session: &str) -> Option<String> {
        self.stopping(session)
            .unwrap_or_else(|_| Some("Stopping. It is not confirmed yet.".into()))
    }

    pub(super) fn open_question(&self, session: &str, id: &str, d: &Value) -> Result<bool> {
        let q = &d["question"];
        Ok((d["closed"].is_null() || d["closed"] == false)
            && (d["answer_id"].is_null() || self.reopen_answer(session, d)?)
            && q["source"]["attempt_id"] == id
            && !self.closed(
                session,
                id,
                q["request"].as_str().unwrap_or_default(),
                q["source"]["sequence"].as_u64().unwrap_or(u64::MAX),
            )?)
    }

    fn visible(
        &self,
        session: &str,
        status: Status,
        state: &Value,
        replies: &mut reply::Replies,
    ) -> Result<Visible> {
        let unavailable = |s: &str| {
            waiting(Wait::Unavailable(Unavailable {
                tag: UnavailableTag::Unavailable,
                reason: s.into(),
            }))
        };
        Ok(match status {
            Status::Waiting | Status::Evaluated(_)
                if state.is_null() || self.catalog.pin("session").is_err() =>
            {
                unavailable("session Pack unavailable")
            }
            Status::Waiting | Status::Evaluated(_) if self.parked(session)? => {
                unavailable("the account is on hold, this prompt runs after its release")
            }
            Status::Waiting | Status::Evaluated(_) if state["cursor"]["stopped"] == true => {
                unavailable(STOPPED)
            }
            Status::Waiting | Status::Evaluated(_) => match self.gap(session) {
                Some(why) => unavailable(why),
                None => waiting(Wait::Queued(Queued {
                    tag: QueuedTag::Queued,
                })),
            },
            Status::Held(reason) => Visible::Held(Held {
                tag: HeldTag::Held,
                reason: reason.trim().chars().take(512).collect(),
            }),
            Status::Possible(attempt) => Visible::Sending(Sending {
                tag: SendingTag::Sending,
                attempt_id: attempt.attempt_id,
            }),
            Status::Recorded(attempt, Outcome::Unknown(_)) => {
                Visible::Unknown(unknown(session, &attempt.attempt_id))
            }
            Status::Recorded(attempt, Outcome::NotWritten(n)) => Visible::Kept(Kept {
                tag: KeptTag::Kept,
                reason: if n.proof == machine::UNDELIVERED || n.proof == attempt.attempt_id {
                    "The worker did not send this prompt. You can decide whether to send it again."
                        .into()
                } else if n.proof == calls::TAKEN_BACK {
                    "Its call ended before this prompt was sent.".into()
                } else {
                    n.proof
                },
            }),
            Status::Recorded(attempt, Outcome::Written(_)) => {
                let id = attempt.attempt_id;
                let ended = self.db.read_with(|tx| {
                    Ok(tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_end WHERE session=? AND attempt=?)",
                        (session, &id),
                        |r| r.get::<_, bool>(0),
                    )?)
                })?;
                if ended {
                    match replies.get(&id, || self.shown_answer(session, &id)) {
                        Ok(Some(reply)) => {
                            return Ok(Visible::Delivered(Delivered {
                                tag: DeliveredTag::Delivered,
                                reply: reply.text,
                                reference: Some(reply.reference),
                            }));
                        }
                        Err(_) => return Ok(Visible::Unknown(unknown(session, &id))),
                        Ok(None) => {}
                    }
                    return Ok(Visible::Ended(Ended {
                        tag: EndedTag::Ended,
                        reason: if self
                            .stop_reason(session, &id)?
                            .is_some_and(|r| events::Ending::of(&r) == events::Ending::Failed)
                        {
                            "sent, turn ended with an error and without a reply"
                        } else {
                            "sent, turn ended without a reply"
                        }
                        .into(),
                    }));
                }
                // A question the worker closed itself must not hide a later one.
                let mut open = None;
                for d in state["decisions"].as_array().into_iter().flatten() {
                    if self.open_question(session, &id, d)? {
                        open = Some(d);
                        break;
                    }
                }
                let approval = match open {
                    Some(d) => match self.approval(
                        session,
                        &id,
                        &d["question"],
                        d["answer_id"].is_string(),
                    ) {
                        Ok(q) => Some(q),
                        Err(_) => {
                            return Ok(Visible::Held(Held {
                                tag: HeldTag::Held,
                                reason: "Question unavailable. Review this turn.".into(),
                            }));
                        }
                    },
                    None => None,
                };
                Visible::Running(Running {
                    tag: RunningTag::Running,
                    approval,
                })
            }
        })
    }

    pub(super) fn prompt_status(&self, session: &str, id: &str) -> Result<Status> {
        let effect: Option<String> = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT attempt FROM service_ops WHERE session=? AND id=?",
                (session, id),
                |row| row.get(0),
            )?)
        })?;
        if let Some(effect) = effect
            && let Some((scope, attempt, result)) = self.db.attempt(&effect)?
        {
            ensure!(
                scope == self.scope && attempt.session == session,
                "wrong scope"
            );
            return Ok(match result {
                Some(o) => Status::Recorded(attempt, o),
                None => Status::Possible(attempt),
            });
        }
        Ok(if self.db.needs_review() {
            Status::Held("review required".into())
        } else {
            Status::Waiting
        })
    }

    fn page(
        &self,
        session: &str,
        reg: &Registration,
        after: u64,
        replies: &mut reply::Replies,
    ) -> Result<RecordPage> {
        // A source can be withdrawn between reading the operation list and
        // attaching steer receipts. Never publish halves of different commits.
        let version = || {
            self.db.read_with(|tx| {
                Ok((
                    pause_mark::read(tx, session)?,
                    tx.query_row(
                        "SELECT coalesce(max(rowid),0),
                    (SELECT count(*) FROM steer_reservations WHERE session=?1)
                    FROM steer_sources WHERE session=?1",
                        [session],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                    )?,
                ))
            })
        };
        let mut before = version()?;
        for _ in 0..3 {
            let mut page = self.read_page(session, reg, after, replies)?;
            let now = version()?;
            if before == now {
                page.pause_mark = Some(now.0);
                return Ok(page);
            }
            before = now;
        }
        bail!(CHANGED)
    }

    fn read_page(
        &self,
        session: &str,
        reg: &Registration,
        after: u64,
        replies: &mut reply::Replies,
    ) -> Result<RecordPage> {
        let mut operations=self.db.read_with(|tx|{
            let mut stmt=tx.prepare(&format!("SELECT o.rowid,o.id,d.id IS NOT NULL FROM service_ops o LEFT JOIN service_dropped d USING(session,id) WHERE o.session=? AND o.rowid>? AND o.id NOT GLOB 'command:notice-retry/*'
             AND NOT EXISTS(SELECT 1 FROM {} c WHERE c.caller=o.session AND c.call=substr(o.id,16) AND o.id GLOB 'command:notice:*' AND c.notice IN ('owed','dropped') AND EXISTS(SELECT 1 FROM service_retired WHERE session=o.session AND item=o.id AND reason='notice-deferred'))
             ORDER BY o.rowid LIMIT 33",calls_notice::OWING))?;
            Ok(stmt.query_map((session,after),|row|Ok((row.get::<_,u64>(0)?,row.get::<_,String>(1)?,row.get::<_,bool>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut next = (operations.len() > 32).then(|| PageCursor {
            position: operations[31].0,
        });
        operations.truncate(32);
        let actor = key(session);
        let mut state = match self.db.read(&actor, None)? {
            Some(t) => serde_json::from_str(&t.proposal.state).unwrap_or(Value::Null),
            None => json!({}),
        };
        self.db
            .read_with(|tx| steer_source::slots(tx, session))?
            .hide(&mut state);
        let summary = match &self.copied {
            None => self.summary(session, reg)?,
            Some(copied) => {
                let mut summary = copied.fact(session)?.page.context("only the main knows")?;
                self.db.read_with(|tx| summary::moving(tx, &mut summary))?;
                summary
            }
        };
        let held = summary
            .issue
            .as_ref()
            .filter(|i| i.state == IssueState::Held)
            .map(|i| i.reason.clone());
        let mut items = Vec::new();
        // Leave space for replies and approval details even on pages with
        // long, heavily escaped prompts. Resume before the first omitted row.
        let mut budget = crate::MAX_RESPONSE / 2;
        for (position, id, dropped) in operations {
            let op = id.strip_prefix("command:").context("invalid operation")?;
            let data = self.message(session, &id)?;
            let Some(uploads::More { text, content }) = self.prompt_body(session, &id, &data)?
            else {
                continue;
            };
            let steers = self.steers(session, op)?;
            let size = serde_json::to_vec(&(&text, &content, &steers))?.len();
            if size > budget && !items.is_empty() {
                next = Some(PageCursor {
                    position: position - 1,
                });
                break;
            }
            budget = budget.saturating_sub(size);
            let origin = if op.starts_with("notice:") {
                self.db
                    .read_with(|tx| calls_notice::origin(tx, session, op))?
            } else {
                None
            };
            let from_session = self
                .db
                .read_with(|tx| control::from_session(tx, session, &id))?;
            if dropped {
                if self
                    .db
                    .read_with(|tx| steer_source::consumed(tx, session, op))?
                {
                    continue;
                }
                let moved = self.db.read_with(|tx| drafts::holds(tx, session, op))?;
                let agent = self.db.read_with(|tx| queue::by_agent(tx, session, &id))?;
                items.push(Entry {
                    moved: Some(moved),
                    content,
                    origin,
                    from_session,
                    steers: None,
                    prompt: op.into(),
                    text,
                    state: Visible::Kept(Kept {
                        tag: KeptTag::Kept,
                        reason: match (moved, agent) {
                            (true, false) => "Moved to drafts by a person.",
                            (false, false) => "Removed from the queue by a person.",
                            (true, true) => "Moved to drafts by an agent.",
                            (false, true) => "Removed from the queue by an agent.",
                        }
                        .into(),
                    }),
                });
                continue;
            }
            let mut status = self.prompt_status(session, &id)?;
            if let Some(reason) = &held
                && matches!(status, Status::Waiting)
            {
                status = Status::Held(reason.clone());
            }
            let paid_return = self.paid_api(reg)
                && origin.is_none()
                && matches!(status, Status::Recorded(_, Outcome::NotWritten(_)));
            let mut visible = match (&summary.start, &status) {
                (_, Status::Waiting) if summary.paused.is_some() => {
                    waiting(Wait::Unavailable(Unavailable {
                        tag: UnavailableTag::Unavailable,
                        reason: "the queue is paused".into(),
                    }))
                }
                (Start::Pending(p), Status::Waiting | Status::Evaluated(_))
                    if state["normal_idle"] == true =>
                {
                    waiting(Wait::Unavailable(Unavailable {
                        tag: UnavailableTag::Unavailable,
                        reason: p.reason.clone(),
                    }))
                }
                (Start::Unknown(_), Status::Waiting) if summary.again.is_some() => {
                    waiting(Wait::Unavailable(Unavailable {
                        tag: UnavailableTag::Unavailable,
                        reason: STOPPED.into(),
                    }))
                }
                (Start::Unknown(_), Status::Waiting)
                    if matches!(
                        summary.provider.as_str(),
                        "codex" | "antigravity" | "claude-code"
                    ) =>
                {
                    Visible::Held(Held {
                        tag: HeldTag::Held,
                        reason: "Worker start unconfirmed. The message is saved. Do not resend."
                            .into(),
                    })
                }
                // It goes out by itself with the next start. Never call it a
                // draft, or a person sends it a second time.
                (Start::Refused(r), Status::Waiting)
                    if matches!(
                        summary.provider.as_str(),
                        "codex" | "antigravity" | "claude-code"
                    ) =>
                {
                    waiting(Wait::Unavailable(Unavailable {
                        tag: UnavailableTag::Unavailable,
                        reason: r.reason.clone(),
                    }))
                }
                (Start::Refused(r), Status::Waiting) => Visible::Kept(Kept {
                    tag: KeptTag::Kept,
                    reason: r.reason.clone(),
                }),
                _ => self.visible(session, status, &state, replies)?,
            };
            // A pending cancellation still needs a way to deny a question.
            // Keep the hold on the summary. The route checks the selected
            // option against the original Machine frame before any write.
            let question_during_cancel =
                matches!(&visible, Visible::Running(r) if r.approval.is_some())
                    && held.is_some()
                    && summary.issue == self.end_issue(session)?
                    && self.db.read_with(|tx| {
                        let Some(v) = machine::view(tx, session)? else {
                            return Ok(false);
                        };
                        Ok(!v.unreachable && !v.exited && tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?
                         AND worker=? AND target=? AND effect GLOB 'cancel:*')",
                        (session,v.binding.epoch,&v.binding.worker,&v.turn),|r|r.get::<_,bool>(0))?)
                    })?;
            // A lost sign-in does not end the turn. It must stay one to stop.
            if let Some(reason) = &held
                && !summary
                    .issue
                    .as_ref()
                    .is_some_and(|i| i.input_id == "floor" || i.input_id.starts_with("login:"))
                && !question_during_cancel
                && matches!(visible, Visible::Running(_))
            {
                visible = Visible::Held(Held {
                    tag: HeldTag::Held,
                    reason: reason.clone(),
                });
            }
            // Both buttons share one receipt across tabs and reloads.
            let mut moved = None;
            if paid_return {
                let decision = format!("paid-{}", delivery::digest(&(session, op))?);
                // Each refused choice is fenced before the next number
                // becomes available. A receipt wins over a later closure.
                let done = self.db.read_with(|tx| {
                    let mut key = decision.clone();
                    for generation in 1_u64.. {
                        if delivery::received(tx, session, &key)? {
                            return Ok(true);
                        }
                        if !delivery::closed(tx, session, &key)? {
                            return Ok(false);
                        }
                        key = format!("{decision}-{generation}");
                    }
                    unreachable!()
                })?;
                moved = done.then_some(true);
                visible = Visible::Kept(Kept {
                    tag: KeptTag::Kept,
                    reason: if done {
                        "Paid prompt handled by a person."
                    } else {
                        "Paid prompt not sent."
                    }
                    .into(),
                });
            }
            items.push(Entry {
                moved,
                content,
                origin,
                from_session,
                steers,
                prompt: op.into(),
                text,
                state: visible,
            });
        }
        // A pause holds everything, so the Stop asks for no decision yet.
        let stopped_queue = if summary.paused.is_none()
            && state["paused_by_stop"] == true
            && state["cursor"]["stopped"] == true
        {
            Some(QueueView {
                editing: None,
                prompts: serde_json::from_value(state["cursor"]["queue"].clone())?,
            })
        } else {
            None
        };
        Ok(RecordPage {
            pause_mark: None,
            queue: serde_json::from_value(state["cursor"]["queue"].clone())
                .ok()
                .map(|prompts| QueueView {
                    prompts,
                    editing: None,
                }),
            stopped_queue,
            next,
            tag: RecordTag::Record,
            summary,
            items,
        })
    }

    // Only unsettled attempts need a text comparison. Do not materialize
    // completed turns and their transcript pages to accept a command.
    fn check_prompt(&self, session: &str, text: &str) -> Result<()> {
        use rusqlite::OptionalExtension;
        // Called only for new prompts and replacements, after receipt lookup.
        let mut after = 0;
        loop {
            let page = self.db.unresolved(after, 64)?;
            if page.is_empty() {
                return Ok(());
            }
            for row in page {
                after = row.cursor;
                if row.attempt.session != session {
                    continue;
                }
                let id = self.db.read_with(|tx| {
                    Ok(tx
                        .query_row(
                            "SELECT id FROM service_ops WHERE session=? AND attempt=? AND NOT EXISTS(SELECT 1 FROM link_targets WHERE id=service_ops.attempt AND reviewed=1)",
                            (session, &row.attempt.attempt_id),
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?)
                })?;
                if let Some(id) = id {
                    let body = self.message(session, &id)?;
                    let original = body["first"]["text"]
                        .as_str()
                        .or_else(|| body["prompt"]["text"].as_str())
                        .context("missing prompt")?;
                    ensure!(
                        self.effective_text(
                            session,
                            &id,
                            self.more(session, &id, original)?
                                .as_ref()
                                .map_or(original, |m| &m.text)
                        )? != text,
                        "unknown attempt"
                    );
                }
            }
        }
    }

    /// `drawing` is a round that an image call of the parent prepared.
    pub(super) fn check_action(&self, session: &str, r: &Request, drawing: bool) -> Result<()> {
        if matches!(r, Request::Replace(_) | Request::Prompt(_)) {
            ensure!(
                drawing || !self.db.read_with(|tx| calls::image_child(tx, session))?,
                "not accepted: start a new picture call from the parent session"
            );
        }
        match r {
            Request::Withdraw(_) | Request::Reorder(_) | Request::Clear(_) => return Ok(()),
            Request::Replace(x) => return self.check_prompt(session, &x.text),
            Request::Prompt(x) => return self.check_prompt(session, &x.text),
            Request::Resume(_) | Request::SendNow(_) => {
                ensure!(
                    !self.db.read_with(|tx| Ok(
                        machine::view(tx, session)?.is_some_and(|v| v.crashed && !v.exited)
                    ))?,
                    "worker not resolved"
                );
                return Ok(());
            }
            Request::Stop(_) | Request::Approve(_) => ensure!(
                self.unreachable_epoch(session)?.is_none(),
                "not accepted: Worker is not reachable. Use End to check whether the worker stopped."
            ),
            _ => bail!("invalid action"),
        }
        let latest = self
            .db
            .read(&key(session), None)?
            .context("missing session")?;
        let state: Value = serde_json::from_str(&latest.proposal.state)?;
        let current = state["cursor"]["current"].as_str().context("not running")?;
        let status = self.prompt_status(session, &command(current))?;
        let Visible::Running(turn) =
            self.visible(session, status, &state, &mut reply::Replies::default())?
        else {
            bail!("not running")
        };
        match r {
            Request::Stop(x) => ensure!(x.prompt == current, "not running"),
            Request::Approve(x) => {
                ensure!(
                    turn.approval.is_some_and(|q| q.epoch == x.epoch
                        && q.sequence == x.sequence
                        && q.request == x.request
                        && q.options.contains(&x.option)),
                    "stale approval"
                );
                // An ID starts over with each worker. The place does not.
                if let Some(shown) = x.position {
                    ensure!(
                        self.db.read_with(|tx| control::delegated::same_question(
                            tx, session, x.sequence, shown
                        ))?,
                        "stale approval"
                    );
                }
                if x.answer.is_some() {
                    self.check_form(session, x, &state)?;
                }
            }
            _ => bail!("invalid action"),
        }
        Ok(())
    }

    pub(super) fn rows(
        &self,
        owner: &Principal,
        directory: Vec<(u64, String, Option<Registration>)>,
    ) -> Result<Vec<Summary>> {
        let mut asleep = if matches!(owner, Principal::Person(_)) {
            self.asleep(directory.iter().map(|(_, session, _)| session.as_str()))?
        } else {
            Default::default()
        };
        directory
            .into_iter()
            .map(|(_, session, reg)| {
                let (_one, order) = self.notices.state(&session);
                if let Some(copied) = &self.copied {
                    let mut row = copied.fact(&session)?.list;
                    self.db.read_with(|tx| summary::moving(tx, &mut row))?;
                    row.order = Some(order);
                    return Ok(row);
                }
                let Some(reg) = reg else {
                    return self.broken_summary(&session, None, order);
                };
                let service = self.reader(&reg);
                let mut summary = match service.read_summary(&session, &reg, owner.signed_in()) {
                    Err(_) if self.unreadable(&session) => {
                        return self.broken_summary(&session, Some(&reg), order);
                    }
                    other => other?,
                };
                summary.order = Some(order);
                if !reg.owner.managed_by(owner) {
                    summary.worktree = None;
                    if let Some(call) = &mut summary.call {
                        call.selection = None;
                        call.preset = None;
                    }
                    summary.repository = None;
                    summary.extensions = None;
                    summary.pulls = None;
                }
                // Resume means something else for a dead worker which still
                // holds its place than for one that has stopped.
                if matches!(owner, Principal::Person(_))
                    && (summary.again.is_some()
                        || matches!(summary.start, Start::Unknown(_))
                        || summary.issue.as_ref().is_some_and(|i| {
                            i.input_id.starts_with("worker:returned:")
                                || i.input_id.starts_with("worker:late:")
                        }))
                {
                    summary.worker = service.shown_worker(&session)?;
                } else if summary.activity == Activity::Idle && summary.queued == 0 {
                    // A sleeping session reads right before anybody opens it.
                    // Work which is still open is for the detail read to judge.
                    summary.worker = asleep.remove(&session);
                }
                service.describe_handoff(owner, &reg, &mut summary)?;
                Self::private_issue(owner, &mut summary);
                Ok(summary)
            })
            .collect()
    }

    fn listing(&self, owner: &Principal, after: u64) -> Result<Response> {
        // A page can start with the most recently created sessions. Mirror
        // rowids to keep the existing increasing, JS-safe keyset cursor.
        const END: u64 = 9_007_199_254_740_991;
        let focus = crate::http::RECENT.try_with(Clone::clone).ok().flatten();
        let recent = focus.is_some();
        let (sql, start, limit) = if recent {
            ("SELECT rowid,session,registration FROM service_sessions WHERE session=?2 AND ?1=9007199254740991
              UNION ALL SELECT * FROM (SELECT rowid,session,registration FROM service_sessions
                WHERE rowid<?1 AND session<>?2 ORDER BY rowid DESC)",
                END.saturating_sub(after),
                if after == 0 { 4 } else { 12 },
            )
        } else {
            (
                "SELECT rowid,session,registration FROM service_sessions WHERE rowid>? ORDER BY rowid",
                after,
                200,
            )
        };
        let mut directory = self.db.read_with(|tx| {
            let mut stmt = tx.prepare_cached(sql)?;
            let mut rows = if let Some(focus) = focus {
                stmt.query((start, focus))?
            } else {
                stmt.query([start])?
            };
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let reg: Option<Registration> =
                    serde_json::from_slice(&row.get::<_, Vec<u8>>(2)?).ok();
                // A person may read every session, so also one of nobody.
                if reg.as_ref().map_or(owner.signed_in(), |reg| {
                    can_read(owner, reg) && (self.selected.is_none() || self.member(reg).is_some())
                }) {
                    out.push((row.get::<_, u64>(0)?, row.get::<_, String>(1)?, reg));
                    if out.len() > limit {
                        break;
                    }
                }
            }
            Ok(out)
        })?;
        let next = (directory.len() > limit).then(|| {
            let id = directory[limit - 1].0;
            PageCursor {
                position: if recent { END - id } else { id },
            }
        });
        directory.truncate(limit);
        let sessions = self.rows(owner, directory)?;
        Ok(Response::Listing(Listing {
            tag: ListingTag::Listing,
            sessions,
            next,
        }))
    }

    /// What only the person who opens it may use. A copy has it from the main.
    pub(super) fn manage(
        &self,
        owner: &Principal,
        reg: &Registration,
        row: &mut Summary,
    ) -> Result<()> {
        if self.copied.is_some() {
            return Ok(());
        }
        let session = row.session.clone();
        if reg.owner == *owner && reg.provider == "codex" && !self.offers.selection.is_empty() {
            row.review_model = route_review::preview(self, &session, reg).ok().flatten();
        }
        row.worker = self.shown_worker(&session)?;
        if row.activity == Activity::Busy {
            row.steer = self.steer_target(&session, reg)?;
            row.wrap = self.wrap_target(&session, reg)?;
        }
        Ok(())
    }

    pub(super) fn read(&self, owner: &Principal, r: &Request) -> Result<Response> {
        self.read_with_replies(owner, r, &mut reply::Replies::default())
    }

    pub(super) fn read_with_replies(
        &self,
        owner: &Principal,
        r: &Request,
        replies: &mut reply::Replies,
    ) -> Result<Response> {
        let session = match r {
            Request::ListSessions(q) => {
                return self.listing(owner, q.after.as_ref().map_or(0, |c| c.position));
            }
            Request::Drafts(q) => return self.drafts(owner, q),
            Request::ReadReply(h) => &h.session,
            Request::History(h) => &h.session,
            Request::Lookup(h) => &h.session,
            Request::Reasons(h) => &h.session,
            _ => bail!("not a read"),
        };
        let history = matches!(r, Request::History(_));
        let reg = match self.find_registration(session) {
            Err(e) if history && owner.signed_in() && e.is::<serde_json::Error>() => {
                let (_one, order) = self.notices.state(session);
                return self.broken_page(session, None, order);
            }
            other => other?,
        }
        .filter(|r| can_read(owner, r))
        .context("missing session")?;
        if let Request::ReadReply(q) = r {
            if let Some(reference) = q
                .reference
                .strip_prefix(&format!("/sessions/{session}/question/"))
            {
                let (seq, attempt) = reference.split_once('/').context("wrong reference")?;
                let (_, page) = self.question_page(session, attempt, seq.parse()?, q.offset)?;
                ensure!(page.reference == q.reference, "wrong reference");
                return Ok(Response::ReplyPage(page));
            }
            let prefix = format!("/sessions/{session}/transcript/");
            let id = q
                .reference
                .strip_prefix(&prefix)
                .context("wrong reference")?;
            return self
                .answer(session, id, q.offset)?
                .map(Response::ReplyPage)
                .context("missing reply");
        }
        let after = match r {
            Request::History(q) => q.after.as_ref().map_or(0, |c| c.position),
            Request::Reasons(q) => q.after.as_ref().map_or(0, |c| c.position),
            Request::Lookup(q) => {
                // Check receipt existence before reading the page. A restored
                // journal awaiting review cannot prove non-acceptance.
                let mut target = command(&q.operation);
                let receipt = self.db.item(&key(session), &target)?;
                if let Some(prompt) = self.steer_prompt(session, &q.operation)? {
                    target = command(&prompt);
                }
                let known = q.operation == reg.creation
                    || self.review_exists(session, &q.operation)?
                    || receipt.is_some()
                    || self
                        .db
                        .attempt(&q.operation)?
                        .is_some_and(|(_, a, _)| a.session == *session);
                if !known {
                    ensure!(!self.db.needs_review(), "review required");
                    bail!("never accepted");
                }
                // An edit does not add a second prompt to history. Anchor
                // lookup at the edited submission, even after later edits.
                if let Some(item) = receipt
                    && let a::Input::Message(m) = item.input
                {
                    let body: Value = serde_json::from_str(&m.payload)?;
                    if matches!(
                        body["tag"].as_str(),
                        Some("replace" | "withdraw" | "send_now")
                    ) {
                        target = command(body["prompt"].as_str().context("missing prompt")?);
                    }
                }
                self.db.read_with(|tx| {
                    Ok(tx.query_row(
                        "SELECT coalesce(min(rowid)-1,0) FROM service_ops
                         WHERE session=? AND (attempt=? OR id=?)",
                        (session, &q.operation, target),
                        |row| row.get(0),
                    )?)
                })?
            }
            _ => 0,
        };
        let (_one, order) = self.notices.state(session);
        let mut page = match self.page(session, &reg, after, replies) {
            Err(_) if history && self.unreadable(session) => {
                return self.broken_page(session, Some(&reg), order);
            }
            other => other?,
        };
        page.summary.order = Some(order);
        if !owner.signed_in() || !matches!(r, Request::History(_)) {
            page.pause_mark = None;
        }
        if matches!(owner, Principal::Person(_)) && matches!(r, Request::History(_)) {
            self.manage(owner, &reg, &mut page.summary)?;
            if self.offers.queue_lease
                && let Some(queue) = page.queue.as_mut()
            {
                queue.editing = self
                    .db
                    .read_with(|tx| queue_lease::current(tx, session, (self.now)()))?;
                if let Some(edit) = &queue.editing {
                    if !queue.prompts.contains(&edit.id) {
                        queue.editing = None;
                    } else if page.summary.paused.is_none() && page.stopped_queue.is_none() {
                        for item in &mut page.items {
                            if queue.prompts.contains(&item.prompt)
                                && (matches!(
                                    &item.state,
                                    Visible::Waiting(Waiting {
                                        reason: Wait::Queued(_),
                                        ..
                                    })
                                ) || matches!(&item.state, Visible::Waiting(Waiting {reason:Wait::Unavailable(w),..}) if w.reason == STOPPED))
                            {
                                item.state = waiting(Wait::Unavailable(Unavailable {
                                    tag: UnavailableTag::Unavailable,
                                    reason: "a queued message is being edited".into(),
                                }));
                            }
                        }
                    }
                }
            }
        }
        if !reg.owner.managed_by(owner) {
            page.summary.worktree = None;
            if let Some(call) = &mut page.summary.call {
                call.selection = None;
                call.preset = None;
            }
            page.summary.repository = None;
            page.summary.extensions = None;
            page.summary.pulls = None;
        }
        self.describe_handoff(owner, &reg, &mut page.summary)?;
        Self::private_issue(owner, &mut page.summary);
        if matches!(owner, Principal::Agent(_)) {
            for entry in &mut page.items {
                if let Visible::Held(h) = &mut entry.state
                    && !page
                        .summary
                        .issue
                        .as_ref()
                        .is_some_and(|i| i.reason == h.reason)
                {
                    h.reason = "Person review required.".into();
                }
            }
        }
        if let Request::Lookup(x) = r {
            return Ok(Response::LookupResult(LookupResult {
                not_written: self
                    .not_written(session, &x.operation)?
                    .map(|proof| self.readable_proof(proof)),
                tag: LookupResultTag::LookupResult,
                operation: x.operation.clone(),
                record: page,
            }));
        }
        if matches!(r, Request::Reasons(_)) {
            page.items
                .retain(|i| !matches!(i.state, Visible::Delivered(_)))
        }
        Ok(Response::RecordPage(page))
    }
}

const ASLEEP: &str = "SELECT r.session,e.target FROM json_each(?1) p
 CROSS JOIN service_runs r ON r.session=p.value
 JOIN service_ends e ON e.session=r.session AND e.epoch=r.epoch AND e.worker=r.worker
 JOIN service_hibernated h ON h.session=r.session AND h.worker=r.worker
 WHERE r.exited=1 AND NOT EXISTS(SELECT 1 FROM service_retired WHERE session=r.session AND pending=1)";

impl Joined {
    /// The sleeping workers of one page of the list, in one query. Asking
    /// for each session would read all open work of the ledger every time.
    fn asleep<'a>(
        &self,
        sessions: impl Iterator<Item = &'a str>,
    ) -> Result<std::collections::HashMap<String, WorkerView>> {
        if self.db.needs_review() {
            return Ok(Default::default());
        }
        let page = serde_json::to_string(&sessions.collect::<Vec<_>>())?;
        self.db.read_with(|tx| {
            let mut stmt = tx.prepare_cached(ASLEEP)?;
            let rows = stmt.query_map([page], |r| {
                Ok((
                    r.get(0)?,
                    WorkerView {
                        attempt_id: r.get(1)?,
                        state: WorkerState::Ended,
                        reason: None,
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    // Use the same target check as End. A prompt ID from the page alone
    // cannot identify a worker. The command checks again inside its commit.
    fn shown_worker(&self, s: &str) -> Result<Option<WorkerView>> {
        let mut worker = self.worker_view(s)?;
        if let Some(worker) = &mut worker
            && worker.state == WorkerState::Ended
            && self.finishing_end(s)?
        {
            worker.state = WorkerState::Ending;
        }
        Ok(worker)
    }

    pub(super) fn worker_view(&self, s: &str) -> Result<Option<WorkerView>> {
        if self.db.needs_review() {
            return Ok(None);
        }
        use rusqlite::OptionalExtension;
        let target = self.end_target(s)?;
        self.db.read_with(|tx| {
            let Some(v) = machine::view(tx, s)? else {
                return Ok(None);
            };
            if v.binding.account != self.scope || v.worker_fault {
                return Ok(None);
            }
            let Some(w) = &v.binding.worker else {
                return Ok(target
                    .filter(|_| v.unreachable && !v.exited)
                    .map(|attempt_id| WorkerView {
                        attempt_id,
                        state: WorkerState::Unknown,
                        reason: None,
                    }));
            };
            let end: Option<String> = tx
                .kept_row(
                    "SELECT target FROM service_ends e JOIN service_runs USING(session,epoch)
                     WHERE session=? AND epoch=? AND e.worker=?",
                    (s, v.binding.epoch, w),
                    |row| row.get(0),
                )
                .optional()?;
            if v.exited {
                let confirmed = tx.kept_row(
                    "SELECT EXISTS(SELECT 1 FROM service_hibernated WHERE session=? AND worker=?)",
                    (s, w),
                    |r| r.get::<_, bool>(0),
                )?;
                if !confirmed && anyway::closed(tx, s, w)? {
                    return Ok(None);
                }
                return Ok(end.map(|attempt_id| WorkerView {
                    attempt_id,
                    state: WorkerState::Ended,
                    reason: None,
                }));
            }
            let Some(id) = end.clone().or(target) else {
                return Ok(None);
            };
            let state = if v.unreachable {
                WorkerState::Unknown
            } else if end.is_some() {
                WorkerState::Ending
            } else {
                WorkerState::Available
            };
            Ok(Some(WorkerView {
                attempt_id: id,
                state,
                reason: None,
            }))
        })
    }
}
