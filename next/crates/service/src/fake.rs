//! Process-local fixture with no worker or real permission flow. Read views
//! come from accepted text and native attempts even if the Pack is unavailable.
mod attempts;

use crate::{generated::*, http::Backend, problem};
use attempts::{Attempts, Outcome};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Default)]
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
    provider: String,
    fixture: Fixture,
    state: Arc<Mutex<Memory>>,
}

#[derive(Default)]
struct Memory {
    sessions: BTreeMap<Id, Session>,
    attempts: Attempts,
    // At most one create and two accepted operations per prompt per session.
    receipts: BTreeMap<Id, Request>,
    failure: Option<PackFailure>,
}

struct Session {
    id: Id,
    provider: Id,
    start_id: Id,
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
        Self {
            provider,
            fixture,
            state: Arc::default(),
        }
    }

    /// Fixture control only. This has no HTTP route.
    pub fn set_pack_failure(&self, failure: Option<PackFailure>) {
        self.state.lock().expect("fixture lock").failure = failure;
    }
}

impl Backend for Fake {
    async fn execute(&self, request: Request) -> Result<Response, Problem> {
        request.validate()?;
        let mut memory = self
            .state
            .lock()
            .map_err(|_| problem("state", "unavailable", "unknown"))?;
        let Some((operation, session)) = request.key() else {
            return memory.read(&request, self.fixture);
        };
        let creating = matches!(request, Request::Create(_));
        let mut receipt = Accepted {
            start: None,
            tag: AcceptedTag::Accepted,
            operation: operation.into(),
            session: session.into(),
        };
        if let Some(existing) = memory.receipts.get(operation) {
            if existing != &request {
                return Err(problem(
                    "operation",
                    "already used for different input",
                    operation,
                ));
            }
        } else {
            if let Some(failure) = memory.failure {
                return Err(problem("operation", failure.reason(), operation));
            }
            memory.apply(&request, &self.provider, self.fixture)?;
            memory.receipts.insert(receipt.operation.clone(), request);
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
        question: "Deliver this fixture prompt?".into(),
        options: vec!["allow".into(), "deny".into()],
    }
}

impl Session {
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
                    }),
                },
                Stage::Pending => match (&summary.start, memory.failure) {
                    (Start::Unknown(u), _) => waiting(Wait::Unknown(u.clone())),
                    (_, Some(f)) => waiting(Wait::Unavailable(Unavailable {
                        tag: UnavailableTag::Unavailable,
                        reason: f.reason().into(),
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
            tag: RecordTag::Record,
            summary,
            items,
        }
    }
}

impl Memory {
    fn read(&mut self, request: &Request, fixture: Fixture) -> Result<Response, Problem> {
        let session = match request {
            Request::ListSessions(_) => {
                return Ok(Response::Listing(Listing {
                    tag: ListingTag::Listing,
                    sessions: self
                        .sessions
                        .values()
                        .map(|s| s.summary(&self.attempts))
                        .collect(),
                }));
            }
            Request::Lookup(x) => {
                let session = self
                    .sessions
                    .get(&x.session)
                    .ok_or_else(|| missing(&x.session))?;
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
                self.attempts.lookup(&x.operation, fixture);
                return Ok(Response::LookupResult(LookupResult {
                    tag: LookupResultTag::LookupResult,
                    operation: x.operation.clone(),
                    record: session.page(self, false),
                }));
            }
            Request::History(x) => &x.session,
            Request::Reasons(x) => &x.session,
            _ => unreachable!("mutation"),
        };
        let session = self.sessions.get(session).ok_or_else(|| missing(session))?;
        Ok(Response::RecordPage(
            session.page(self, matches!(request, Request::Reasons(_))),
        ))
    }

    fn create(&mut self, x: &Create, provider: &str, fixture: Fixture) -> Result<(), Problem> {
        if x.provider != provider {
            return Err(problem(
                "provider",
                "expected the enabled fixture provider",
                &x.provider,
            ));
        }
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
                id: x.session.clone(),
                provider: x.provider.clone(),
                start_id: x.operation.clone(),
                items,
            },
        );
        Ok(())
    }

    fn apply(
        &mut self,
        request: &Request,
        provider: &str,
        fixture: Fixture,
    ) -> Result<(), Problem> {
        if let Request::Create(x) = request {
            return self.create(x, provider, fixture);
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
