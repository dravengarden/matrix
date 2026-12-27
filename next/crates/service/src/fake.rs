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
    HeldAsDraft,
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
    // At most one create and two accepted operations per prompt per session.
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
}

struct Item {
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
        let mut memory = self
            .state
            .lock()
            .map_err(|_| problem("state", "unavailable", "unknown"))?;
        let Some((operation, session)) = request.key() else {
            return memory.read(&caller, &request);
        };
        if matches!(request, Request::Approve(_) | Request::Resume(_))
            && !matches!(caller, Caller::Person { .. })
        {
            return Err(problem("caller", "not accepted: person required", ""));
        }
        let creating = matches!(request, Request::Create(_));
        let mut receipt = Accepted {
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
            let provider = match &request {
                Request::Create(x) => &x.provider,
                Request::Prompt(_)
                    if memory
                        .sessions
                        .get(session)
                        .is_none_or(|s| s.owner != caller) =>
                {
                    return Err(missing(session));
                }
                _ => &memory.owned(&caller, session)?.provider,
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
        tag: UnknownTag::Unknown,
        attempt_id: attempt.into(),
        link: format!("/previous/sessions/{session}"),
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
        request: request.into(),
        epoch: 1,
        sequence,
        reference: None,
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

    fn summary(&self, attempts: &Attempts) -> Summary {
        Summary {
            issue: None,
            session: self.id.clone(),
            provider: self.provider.clone(),
            start: self.start(attempts),
        }
    }

    fn head(&self, attempts: &Attempts) -> Option<usize> {
        self.items.iter().position(|item| match &item.stage {
            Stage::Pending => true,
            Stage::Attempt(id) => attempts.outcome(id) == Outcome::Unknown,
            Stage::Kept(_) => false,
        })
    }

    fn page(&self, memory: &Memory, reasons: bool) -> RecordPage {
        let summary = self.summary(&memory.attempts);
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
                prompt: item.prompt.clone(),
                text: item.text.clone(),
                state,
            });
        }
        RecordPage {
            next: None,
            tag: RecordTag::Record,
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

    // The fake has no sharing grants. Caller identity is independent of target ID.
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
                    next: None,
                    tag: ListingTag::Listing,
                    sessions: self
                        .sessions
                        .values()
                        .filter(|s| &s.owner == caller || matches!(caller, Caller::Person { .. }))
                        .map(|s| s.summary(&self.attempts))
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
            Request::ReadReply(x) => return Err(missing(&x.session)),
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
        if self.sessions.contains_key(&x.session) || self.sessions.len() >= 64 {
            return Err(problem(
                "session",
                "expected a new ID and fewer than 64 sessions",
                &x.session,
            ));
        }
        let items = x
            .first
            .iter()
            .map(|first| Item {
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
                "start unknown, inspect previous session",
                &start.link,
            ));
        }
        match request {
            Request::Prompt(x) => {
                if s.items.len() >= 32 {
                    return Err(problem(
                        "text",
                        "fixture history full, no prompt accepted",
                        "32",
                    ));
                }
                for item in &s.items {
                    if item.text == x.text
                        && let Stage::Attempt(id) = &item.stage
                        && self.attempts.outcome(id) == Outcome::Unknown
                    {
                        return Err(problem(
                            "text",
                            "unknown, inspect previous session",
                            &unknown(session, id).link,
                        ));
                    }
                }
                s.items.push(Item {
                    prompt: x.operation.clone(),
                    text: x.text.clone(),
                    stage: Stage::Pending,
                });
            }
            Request::EndWorker(_)
            | Request::Dismiss(_)
            | Request::Reevaluate(_)
            | Request::Resume(_) => {
                return Err(problem(
                    "session",
                    "no stopped queue in the basic fixture",
                    session,
                ));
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
            }
            Request::Approve(x) => {
                let refuse = || {
                    problem(
                        "request",
                        "expected the pending request, epoch and sequence",
                        &x.request,
                    )
                };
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
            _ => unreachable!("only prompt, stop and approve edit a session"),
        }
        Ok(())
    }
}
