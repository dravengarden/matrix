//! Process-local fixture with no worker or real permission flow. Read views
//! come from accepted text and native attempts even if the Pack is unavailable.
mod attempts;

use crate::{
    generated::*,
    http::{Backend, Caller},
    problem,
};
use attempts::{Attempts, Outcome};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

/// Immutable stand-in for a digest-resolved artifact admitted by the host.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fixture {
    #[default]
    Normal,
    LostStart,
    LostStartFound,
    LostWrite,
    LostWriteFound,
}

#[derive(Clone, Copy)]
pub enum PackFailure {
    Failed,
    Timeout,
    Limit,
    Unreadable,
}

impl PackFailure {
    fn reason(self) -> &'static str {
        match self {
            Self::Failed => "pack failed",
            Self::Timeout => "pack timed out",
            Self::Limit => "pack reached its limit",
            Self::Unreadable => "pack state unreadable",
        }
    }
}

#[derive(Clone)]
pub struct Fake {
    state: Arc<Mutex<Memory>>,
}

#[derive(Default)]
struct Memory {
    sessions: BTreeMap<Id, Session>,
    attempts: Attempts,
    // A resume requires a new stop. Both are bounded by the prompt count.
    receipts: BTreeMap<Id, (Caller, Request)>,
    plugins: BTreeMap<Id, Plugin>,
}

struct Plugin {
    current: Fixture,
    retained: BTreeSet<Fixture>,
    failure: Option<PackFailure>,
}

struct Session {
    owner: Caller,
    id: Id,
    provider: Id,
    start_id: Id,
    start_plugin: Fixture,
    turn: Option<(usize, Fixture)>,
    items: Vec<Item>,
    stopped: bool,
}

struct Item {
    rank: usize,
    prompt: Id,
    text: String,
    stage: Stage,
}

enum Stage {
    Pending,
    Kept(&'static str),
    Attempt(Id),
}

impl Fake {
    pub fn new(provider: String, fixture: Fixture) -> Self {
        let fake = Self {
            state: Arc::default(),
        };
        fake.install(&provider, fixture);
        fake
    }

    /// Host controls for tests only. No HTTP command can install or select a version.
    pub fn install(&self, provider: &str, version: Fixture) {
        let mut memory = self.state.lock().expect("fixture lock");
        let plugin = memory
            .plugins
            .entry(provider.into())
            .or_insert_with(|| Plugin {
                current: version,
                retained: BTreeSet::new(),
                failure: None,
            });
        plugin.retained.insert(version);
        plugin.current = version;
    }

    pub fn remove(&self, provider: &str) {
        self.state
            .lock()
            .expect("fixture lock")
            .plugins
            .remove(provider);
    }

    pub fn set_pack_failure(&self, provider: &str, failure: Option<PackFailure>) {
        self.state
            .lock()
            .expect("fixture lock")
            .plugins
            .get_mut(provider)
            .expect("installed fixture")
            .failure = failure;
    }
}

impl Backend for Fake {
    async fn execute(&self, caller: Caller, request: Request) -> Result<Response, Problem> {
        request.validate()?;
        let command = request.key().is_some();
        self.execute_inner(caller, request).map_err(|mut e| {
            // The in-memory fixture returns domain errors before inserting its receipt.
            if command && e.field != "state" && !e.rule.starts_with("not accepted: ") {
                e.rule = format!("not accepted: {}", e.rule);
            }
            e
        })
    }
}
impl Fake {
    fn execute_inner(&self, caller: Caller, request: Request) -> Result<Response, Problem> {
        // The fixture never advertises uploads or extended prompt limits.
        match &request {
            Request::Create(c) => {
                if let Some(t) = &c.first {
                    crate::text("first", t)?;
                }
            }
            Request::Prompt(p) => crate::text("text", &p.text)?,
            _ => {}
        }
        if matches!(&request, Request::Prompt(p) if p.content.is_some()) {
            return Err(problem("content", "not accepted: uploads disabled", ""));
        }
        let mut memory = self
            .state
            .lock()
            .map_err(|_| problem("state", "unavailable", "unknown"))?;
        let Some((operation, session)) = request.key() else {
            return memory.read(&caller, &request);
        };
        if request.is_stored()
            || matches!(&request,Request::Create(c) if c.model.is_some() || c.effort.is_some())
        {
            return Err(problem("option", "not available", ""));
        }
        let creating = matches!(request, Request::Create(_));
        let mut receipt = Accepted {
            stopping: None,
            start: None,
            tag: AcceptedTag::Accepted,
            operation: operation.into(),
            session: session.into(),
        };
        if let Some((by, existing)) = memory.receipts.get(operation) {
            if existing != &request || by != &caller {
                return Err(problem(
                    "operation",
                    "already used for different input",
                    operation,
                ));
            }
        } else {
            if matches!(
                request,
                Request::Approve(_)
                    | Request::Resume(_)
                    | Request::Withdraw(_)
                    | Request::Replace(_)
                    | Request::Reorder(_)
            ) && !matches!(caller, Caller::Person { .. })
            {
                memory.owned(&caller, session)?;
                return Err(problem("caller", "a person must decide", session));
            }
            let provider = match &request {
                Request::Create(x) => &x.provider,
                _ => {
                    let target = memory.owned(&caller, session)?;
                    if target.owner != caller
                        && !matches!(
                            request,
                            Request::Approve(_)
                                | Request::Resume(_)
                                | Request::Withdraw(_)
                                | Request::Replace(_)
                                | Request::Reorder(_)
                        )
                    {
                        return Err(missing(session));
                    }
                    &target.provider
                }
            };
            let plugin = memory.plugins.get(provider).ok_or_else(|| {
                problem(
                    if creating { "provider" } else { "operation" },
                    "plugin removed or unavailable",
                    provider,
                )
            })?;
            let current = plugin.current;
            let pinned = memory
                .sessions
                .get(session)
                .and_then(|s| s.pin(&memory.attempts));
            if let Some(reason) = plugin.unavailable(pinned) {
                return Err(problem("operation", reason, operation));
            }
            memory.apply(&caller, &request, pinned.unwrap_or(current))?;
            memory.advance(session, current);
            memory
                .receipts
                .insert(receipt.operation.clone(), (caller, request));
        }
        if creating {
            receipt.start = Some(memory.sessions[&receipt.session].start(&memory.attempts));
        }
        Ok(Response::Accepted(receipt))
    }
}

fn missing(session: &str) -> Problem {
    problem("session", "expected an existing session", session)
}

fn unknown(session: &str, attempt: &str) -> Unknown {
    Unknown {
        reason: None,
        tag: UnknownTag::Unknown,
        attempt_id: attempt.into(),
        link: format!("/sessions/{session}"),
    }
}

fn waiting(reason: Wait) -> Visible {
    Visible::Waiting(Waiting {
        tag: WaitingTag::Waiting,
        reason,
    })
}

fn approval(request: &str, sequence: u64) -> Approval {
    Approval {
        tag: ApprovalTag::Approval,
        reference: None,
        request: request.into(),
        epoch: 1,
        sequence,
        question: "Deliver this fixture prompt?".into(),
        options: vec!["allow".into(), "deny".into()],
    }
}

impl Plugin {
    fn unavailable(&self, pinned: Option<Fixture>) -> Option<&'static str> {
        if pinned.is_some_and(|version| !self.retained.contains(&version)) {
            return Some("pinned plugin removed");
        }
        self.failure.map(PackFailure::reason)
    }
}

impl Session {
    fn pin(&self, attempts: &Attempts) -> Option<Fixture> {
        if attempts.outcome(&self.start_id) == Outcome::Unknown {
            Some(self.start_plugin)
        } else {
            self.turn.map(|(_, version)| version)
        }
    }

    fn unavailable(&self, memory: &Memory) -> Option<&'static str> {
        match memory.plugins.get(&self.provider) {
            Some(plugin) => plugin.unavailable(self.pin(&memory.attempts)),
            None => Some("plugin removed"),
        }
    }

    fn start(&self, attempts: &Attempts) -> Start {
        match attempts.outcome(&self.start_id) {
            Outcome::Unknown => Start::Unknown(unknown(&self.id, &self.start_id)),
            Outcome::Confirmed => Start::Ready(Ready {
                tag: ReadyTag::Ready,
            }),
        }
    }

    fn summary(&self, memory: &Memory) -> Summary {
        let attempts = &memory.attempts;
        let approvals = u64::from(
            !self.stopped
                && self.unavailable(memory).is_none()
                && matches!(self.start(attempts), Start::Ready(_))
                && self
                    .head(attempts)
                    .is_some_and(|i| matches!(self.items[i].stage, Stage::Pending)),
        );
        let pending = self
            .items
            .iter()
            .filter(|item| matches!(item.stage, Stage::Pending))
            .count() as u64;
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
            paused: None,
            drafts: None,
            policy_revision: None,
            clear: None,
            again: None,
            holds: None,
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
            forked: None,
            fork_account: None,
            handoff_version: None,
            continued_from: None,
            handoff_resumed: None,
            title: self
                .items
                .first()
                .map_or(self.id.as_str(), |i| i.text.trim())
                .chars()
                .take(80)
                .collect(),
            created_ms: 0,
            changed_ms: 0,
            last: 0,
            activity: if self.turn.is_some() {
                Activity::Busy
            } else {
                Activity::Idle
            },
            approvals,
            questions: 0,
            queued: pending - approvals,
            context: None,
            project: None,
            worker: None,
            issue: None,
            session: self.id.clone(),
            provider: self.provider.clone(),
            start: self.start(attempts),
        }
    }

    fn head(&self, attempts: &Attempts) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| match &item.stage {
                Stage::Pending => true,
                Stage::Attempt(id) => attempts.outcome(id) == Outcome::Unknown,
                Stage::Kept(_) => false,
            })
            .min_by_key(|(_, item)| item.rank)
            .map(|(i, _)| i)
    }

    fn queue(&self) -> Vec<Id> {
        let mut pending: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter(|(i, item)| {
                matches!(item.stage, Stage::Pending)
                    && (self.stopped || Some(*i) != self.turn.map(|t| t.0))
            })
            .collect();
        pending.sort_by_key(|(_, item)| item.rank);
        pending
            .into_iter()
            .map(|(_, item)| item.prompt.clone())
            .collect()
    }

    fn page(&self, memory: &Memory, reasons: bool) -> RecordPage {
        let summary = self.summary(memory);
        let head = self.head(&memory.attempts);
        let mut items = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            let state = match &item.stage {
                Stage::Kept(reason) => Visible::Kept(Kept {
                    tag: KeptTag::Kept,
                    reason: (*reason).into(),
                }),
                Stage::Attempt(id) => match memory.attempts.outcome(id) {
                    Outcome::Unknown => waiting(Wait::Unknown(unknown(&self.id, id))),
                    Outcome::Confirmed if reasons => continue,
                    Outcome::Confirmed => Visible::Delivered(Delivered {
                        tag: DeliveredTag::Delivered,
                        reply: "fixture reply".into(),
                        reference: None,
                    }),
                },
                Stage::Pending if self.stopped => Visible::Held(Held {
                    tag: HeldTag::Held,
                    reason: "Stopped. A person must resume the queue.".into(),
                }),
                Stage::Pending => match (&summary.start, self.unavailable(memory)) {
                    (Start::Unknown(u), _) => waiting(Wait::Unknown(u.clone())),
                    (_, Some(f)) => waiting(Wait::Unavailable(Unavailable {
                        tag: UnavailableTag::Unavailable,
                        reason: f.into(),
                    })),
                    _ if head == Some(index) => {
                        waiting(Wait::Approval(approval(&item.prompt, index as u64 + 1)))
                    }
                    _ => waiting(Wait::Queued(Queued {
                        tag: QueuedTag::Queued,
                    })),
                },
            };
            items.push(Entry {
                moved: None,
                content: None,
                origin: None,
                from_session: None,
                steers: None,
                prompt: item.prompt.clone(),
                text: item.text.clone(),
                state,
            });
        }
        RecordPage {
            pause_mark: None,
            tag: RecordTag::Record,
            queue: Some(QueueView {
                editing: None,
                prompts: self.queue(),
            }),
            stopped_queue: None,
            next: None,
            summary,
            items,
        }
    }
}

impl Memory {
    // Queued items acquire a version only when they become the head.
    fn advance(&mut self, id: &str, current: Fixture) {
        let session = self.sessions.get_mut(id).expect("accepted session");
        let head = session.head(&self.attempts);
        if head != session.turn.map(|(index, _)| index) {
            session.turn = head.map(|index| (index, current));
        }
    }

    // A verified person can inspect all sessions and answer their questions.
    fn owned(&self, caller: &Caller, id: &str) -> Result<&Session, Problem> {
        self.sessions
            .get(id)
            .filter(|s| &s.owner == caller || matches!(caller, Caller::Person { .. }))
            .ok_or_else(|| missing(id))
    }

    fn read(&mut self, caller: &Caller, request: &Request) -> Result<Response, Problem> {
        let session = match request {
            Request::ListSessions(_) => {
                return Ok(Response::Listing(Listing {
                    tag: ListingTag::Listing,
                    next: None,
                    sessions: self
                        .sessions
                        .values()
                        .filter(|s| &s.owner == caller || matches!(caller, Caller::Person { .. }))
                        .map(|s| s.summary(self))
                        .collect(),
                }));
            }
            Request::Lookup(x) => {
                let session = self.owned(caller, &x.session)?;
                let owns_attempt = session.start_id == x.operation
                    || session
                        .items
                        .iter()
                        .any(|item| matches!(&item.stage,Stage::Attempt(id) if id == &x.operation));
                if !owns_attempt {
                    return Err(problem(
                        "operation",
                        "expected this session's start or write attempt",
                        &x.operation,
                    ));
                }
                if self.attempts.outcome(&x.operation) == Outcome::Unknown
                    && session.unavailable(self).is_none()
                    && let Some(version) = session.pin(&self.attempts)
                {
                    let current = self.plugins[&session.provider].current;
                    self.attempts.lookup(&x.operation, version);
                    self.advance(&x.session, current);
                }
                let session = &self.sessions[&x.session];
                return Ok(Response::LookupResult(LookupResult {
                    not_written: None,
                    tag: LookupResultTag::LookupResult,
                    operation: x.operation.clone(),
                    record: session.page(self, false),
                }));
            }
            Request::Info(Info { session, .. }) => return Err(missing(session)),
            Request::ReadReply(x) => return Err(missing(&x.session)),
            Request::Drafts(x) => return Err(missing(&x.session)),
            Request::History(x) => &x.session,
            Request::Reasons(x) => &x.session,
            _ => unreachable!("mutation"),
        };
        let session = self.owned(caller, session)?;
        Ok(Response::RecordPage(
            session.page(self, matches!(request, Request::Reasons(_))),
        ))
    }

    fn create(&mut self, caller: &Caller, x: &Create, fixture: Fixture) -> Result<(), Problem> {
        if x.project.is_some() {
            return Err(problem("project", "projects require a Machine", ""));
        }
        if self.sessions.contains_key(&x.session) || self.sessions.len() >= 200 {
            return Err(problem(
                "session",
                "expected a new ID and fewer than 200 sessions",
                &x.session,
            ));
        }
        let items = x
            .first
            .iter()
            .map(|first| Item {
                rank: 0,
                prompt: x.operation.clone(),
                text: first.clone(),
                stage: Stage::Pending,
            })
            .collect();
        self.attempts.start(&x.operation, fixture)?;
        self.sessions.insert(
            x.session.clone(),
            Session {
                owner: caller.clone(),
                id: x.session.clone(),
                provider: x.provider.clone(),
                start_id: x.operation.clone(),
                start_plugin: fixture,
                turn: None,
                stopped: false,
                items,
            },
        );
        Ok(())
    }

    fn apply(
        &mut self,
        caller: &Caller,
        request: &Request,
        fixture: Fixture,
    ) -> Result<(), Problem> {
        if let Request::Create(x) = request {
            return self.create(caller, x, fixture);
        }
        let (_, session) = request.key().expect("mutation");
        let s = self
            .sessions
            .get_mut(session)
            .ok_or_else(|| missing(session))?;
        if let Start::Unknown(start) = s.start(&self.attempts) {
            return Err(problem(
                "session",
                "start unknown, inspect this session",
                &start.link,
            ));
        }
        match request {
            Request::Prompt(x) => {
                if x.after_stop.is_some() {
                    return Err(problem(
                        "after_stop",
                        "Queue decisions require the joined service.",
                        "unsupported",
                    ));
                }
                if s.items.len() >= 32 {
                    return Err(problem(
                        "text",
                        "fixture history full, no prompt accepted",
                        "32",
                    ));
                }
                s.items.push(Item {
                    rank: s.items.len(),
                    prompt: x.operation.clone(),
                    text: x.text.clone(),
                    stage: Stage::Pending,
                });
            }
            Request::EndAnyway(_)
            | Request::ClearConversation(_)
            | Request::SaveDraft(_)
            | Request::DropDraft(_)
            | Request::SendNow(_)
            | Request::Clear(_)
            | Request::Pause(_)
            | Request::Steer(_)
            | Request::EndWorker(_)
            | Request::Dismiss(_)
            | Request::Reevaluate(_) => {
                return Err(problem("operation", "requires joined service", session));
            }
            Request::Resume(_) => {
                if !s.stopped {
                    return Err(problem("session", "queue is not stopped", session));
                }
                s.stopped = false;
            }
            Request::Withdraw(_) | Request::Replace(_) | Request::Reorder(_) => {
                let order = request
                    .edited_order(s.queue())
                    .ok_or_else(|| problem("prompt", "queue changed", session))?;
                for (index, item) in s.items.iter_mut().enumerate() {
                    match request {
                        Request::Withdraw(x) if x.prompt == item.prompt => {
                            item.stage = Stage::Kept("Withdrawn by a person.")
                        }
                        Request::Replace(x) if x.prompt == item.prompt => {
                            item.text.clone_from(&x.text)
                        }
                        Request::Reorder(_) => {
                            if let Some(rank) = order.iter().position(|p| p == &item.prompt) {
                                item.rank = rank + usize::from(!s.stopped);
                            } else if Some(index) == s.turn.map(|t| t.0) {
                                item.rank = 0;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Request::Stop(x) => {
                let item = s
                    .items
                    .iter_mut()
                    .find(|item| item.prompt == x.prompt && matches!(item.stage, Stage::Pending))
                    .ok_or_else(|| {
                        problem(
                            "prompt",
                            "expected a pending prompt in this session",
                            &x.prompt,
                        )
                    })?;
                item.stage = Stage::Kept("stopped");
                s.stopped = true;
            }
            Request::Approve(x) => {
                let refuse = || {
                    problem(
                        "request",
                        "expected the pending request, epoch and sequence",
                        &x.request,
                    )
                };
                if s.stopped {
                    return Err(refuse());
                }
                if x.answer.is_some() {
                    return Err(problem("answer", "this request takes no answer", ""));
                }
                let index = s.head(&self.attempts).ok_or_else(refuse)?;
                let item = &mut s.items[index];
                let a = approval(&item.prompt, index as u64 + 1);
                if !matches!(item.stage, Stage::Pending)
                    || a.request != x.request
                    || a.epoch != x.epoch
                    || a.sequence != x.sequence
                {
                    return Err(refuse());
                }
                item.stage = match x.option.as_str() {
                    "deny" => Stage::Kept("denied"),
                    "allow" => {
                        self.attempts.write(&x.operation, fixture)?;
                        Stage::Attempt(x.operation.clone())
                    }
                    _ => return Err(problem("option", "expected allow or deny", &x.option)),
                };
            }
            _ => unreachable!("expected a session mutation"),
        }
        Ok(())
    }
}
