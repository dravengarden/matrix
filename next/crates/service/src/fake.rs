//! Process-local fixture. No worker, storage or real permission flow.
//! Each head waits for an explicit fake choice. The prompt ID names its only request.
use crate::{generated::*, http::Backend, problem};
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Clone, Copy, Default)]
pub enum Fixture {
    #[default]
    Normal,
    LostStart,
    LostWrite,
}

pub struct Fake {
    provider: String,
    fixture: Fixture,
    state: Mutex<Memory>,
}

#[derive(Default)]
struct Memory {
    pages: BTreeMap<Id, RecordPage>,
    // At most one create and two accepted operations per prompt per page.
    receipts: BTreeMap<Id, Request>,
}

impl Fake {
    pub fn new(provider: String, fixture: Fixture) -> Self {
        Self {
            provider,
            fixture,
            state: Mutex::default(),
        }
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
            return memory.read(&request);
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
            memory.apply(&request, &self.provider, self.fixture)?;
            memory.receipts.insert(receipt.operation.clone(), request);
        }
        if creating {
            receipt.start = Some(memory.pages[&receipt.session].summary.start.clone());
        }
        Ok(Response::Accepted(receipt))
    }
}

fn missing(session: &str) -> Problem {
    problem("session", "expected an existing session", session)
}

fn unknown(session: &str) -> Unknown {
    Unknown {
        tag: UnknownTag::Unknown,
        link: format!("/previous/sessions/{session}"),
    }
}

fn waiting(reason: Wait) -> Visible {
    Visible::Waiting(Waiting {
        tag: WaitingTag::Waiting,
        reason,
    })
}

fn approval(request: &str, sequence: u64) -> Visible {
    waiting(Wait::Approval(Approval {
        tag: ApprovalTag::Approval,
        request: request.into(),
        epoch: 1,
        sequence,
        question: "Deliver this fixture prompt?".into(),
        options: vec!["allow".into(), "deny".into()],
    }))
}

fn kept(reason: &str) -> Visible {
    Visible::Kept(Kept {
        tag: KeptTag::Kept,
        reason: reason.into(),
    })
}

impl Memory {
    fn read(&self, request: &Request) -> Result<Response, Problem> {
        let session = match request {
            Request::ListSessions(_) => {
                return Ok(Response::Listing(Listing {
                    tag: ListingTag::Listing,
                    sessions: self.pages.values().map(|p| p.summary.clone()).collect(),
                }));
            }
            Request::History(x) => &x.session,
            Request::Reasons(x) => &x.session,
            _ => unreachable!("a mutation always has a key"),
        };
        let mut page = self
            .pages
            .get(session)
            .ok_or_else(|| missing(session))?
            .clone();
        if matches!(request, Request::Reasons(_)) {
            page.items
                .retain(|e| !matches!(e.state, Visible::Delivered(_)));
        }
        Ok(Response::RecordPage(page))
    }

    fn apply(
        &mut self,
        request: &Request,
        provider: &str,
        fixture: Fixture,
    ) -> Result<(), Problem> {
        if let Request::Create(x) = request {
            if x.provider != provider {
                return Err(problem(
                    "provider",
                    "expected the enabled fixture provider",
                    &x.provider,
                ));
            }
            if self.pages.contains_key(&x.session) || self.pages.len() >= 64 {
                return Err(problem(
                    "session",
                    "expected a new ID and fewer than 64 sessions",
                    &x.session,
                ));
            }
            let start = match fixture {
                Fixture::LostStart => Start::Unknown(unknown(&x.session)),
                _ => Start::Ready(Ready {
                    tag: ReadyTag::Ready,
                }),
            };
            let mut page = RecordPage {
                tag: RecordTag::Record,
                summary: Summary {
                    session: x.session.clone(),
                    provider: x.provider.clone(),
                    start,
                },
                items: Vec::new(),
            };
            if let Some(first) = &x.first {
                let state = match &page.summary.start {
                    Start::Unknown(u) => waiting(Wait::Unknown(u.clone())),
                    Start::Ready(_) => approval(&x.operation, 1),
                };
                page.items.push(Entry {
                    prompt: x.operation.clone(),
                    text: first.clone(),
                    state,
                });
            }
            self.pages.insert(x.session.clone(), page);
            return Ok(());
        }
        let (_, session) = request.key().expect("mutation");
        let page = self
            .pages
            .get_mut(session)
            .ok_or_else(|| missing(session))?;
        if let Start::Unknown(start) = &page.summary.start {
            return Err(problem(
                "session",
                "start unknown, inspect previous session",
                &start.link,
            ));
        }
        match request {
            Request::Prompt(x) => {
                if page.items.len() >= 32 {
                    return Err(problem(
                        "text",
                        "fixture history full, no prompt accepted",
                        "32",
                    ));
                }
                page.items.push(Entry {
                    prompt: x.operation.clone(),
                    text: x.text.clone(),
                    state: waiting(Wait::Queued(Queued {
                        tag: QueuedTag::Queued,
                    })),
                });
            }
            Request::Stop(x) => {
                let entry = page
                    .items
                    .iter_mut()
                    .find(|e| e.prompt == x.prompt)
                    .ok_or_else(|| {
                        problem("prompt", "unknown prompt in this session", &x.prompt)
                    })?;
                if !matches!(
                    entry.state,
                    Visible::Waiting(Waiting {
                        reason: Wait::Queued(_) | Wait::Approval(_),
                        ..
                    })
                ) {
                    return Err(problem(
                        "prompt",
                        "cannot stop a settled or uncertain item",
                        &x.prompt,
                    ));
                }
                entry.state = kept("stopped");
            }
            Request::Approve(x) => {
                let entry = page.items.iter_mut().find(|e| matches!(&e.state,
                    Visible::Waiting(Waiting { reason: Wait::Approval(a), .. }) if a.request == x.request && a.epoch == x.epoch && a.sequence == x.sequence
                )).ok_or_else(|| problem("request", "expected a pending request in this session", &x.request))?;
                entry.state = match x.option.as_str() {
                    "deny" => kept("denied"),
                    "allow" if matches!(fixture, Fixture::LostWrite) => {
                        waiting(Wait::Unknown(unknown(session)))
                    }
                    "allow" => Visible::Delivered(Delivered {
                        tag: DeliveredTag::Delivered,
                        reply: "fixture reply".into(),
                    }),
                    _ => return Err(problem("option", "expected allow or deny", &x.option)),
                };
            }
            _ => unreachable!("only prompt, stop and approve edit a page"),
        }
        // Unknown blocks later requests just like an outstanding approval.
        if let Some((index, head)) = page
            .items
            .iter_mut()
            .enumerate()
            .find(|(_, e)| matches!(e.state, Visible::Waiting(_)))
            && matches!(
                head.state,
                Visible::Waiting(Waiting {
                    reason: Wait::Queued(_),
                    ..
                })
            )
        {
            head.state = approval(&head.prompt, index as u64 + 1);
        }
        Ok(())
    }
}
