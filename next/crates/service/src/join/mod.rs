//! Native intake, followed by Pack decisions and separate, numbered dispatch.
//! Only the fixture transport is enabled until the Machine can prove a start.
mod actor;
mod dispatch;
mod events;
pub use dispatch::Reservation;
mod view;

use crate::{
    generated::*,
    http::{Backend, Caller},
    problem,
};
use a::Ledger;
use actor_contract as a;
use anyhow::{Context, Result, bail, ensure};
use ledger::Journal;
use pack_host::{Catalog, Pinned};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
pub struct Joined {
    db: Journal,
    catalog: Arc<Catalog>,
    scope: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Registration {
    owner: Principal,
    provider: String,
    digest: String,
    creation: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
enum Principal {
    Person(String),
    Agent(String),
}

impl Principal {
    fn sender(&self) -> &'static str {
        match self {
            Self::Person(_) => "person",
            Self::Agent(_) => "agent",
        }
    }
    pub(super) fn by(&self) -> account_authority::By {
        match self {
            Self::Person(_) => account_authority::By::Person,
            Self::Agent(_) => account_authority::By::Program,
        }
    }
}

fn key(session: &str) -> String {
    format!("session:{session}")
}
fn command(id: &str) -> String {
    format!("command:{id}")
}

fn proposal(state: String) -> a::Proposal {
    a::Proposal {
        answer: None,
        state,
        log: vec![],
        messages: vec![],
        effects: vec![],
        timers: vec![],
    }
}

impl Joined {
    /// The fixture routes one host-approved account per journal.
    pub fn new(db: Journal, catalog: Arc<Catalog>, scope: String) -> Self {
        Self { db, catalog, scope }
    }

    fn index<T: serde::de::DeserializeOwned + Default>(&self, actor: &str) -> Result<(u64, T)> {
        match self.db.read(actor, None)? {
            None => Ok((0, T::default())),
            Some(t) => Ok((t.expected_rev + 1, serde_json::from_str(&t.proposal.state)?)),
        }
    }

    fn register(&self) -> Result<(u64, BTreeMap<String, Registration>)> {
        self.index("directory")
    }

    fn provider(&self, reg: &Registration) -> Result<Pinned> {
        let pin = self.catalog.pin(&reg.provider)?;
        ensure!(
            pin.digest() == reg.digest && pin.manifest().machine_program.is_some(),
            "unavailable provider"
        );
        Ok(pin)
    }

    fn accept(&self, caller: Principal, request: &Request) -> Result<Response> {
        let (op, session) = request.key().context("expected command")?;
        let (revision, mut directory) = self.register()?;
        let create = matches!(request, Request::Create(_));
        if let Request::Create(c) = request
            && !directory.contains_key(session)
        {
            ensure!(
                directory.len() < 64 && session.starts_with("n-") && session.len() > 2,
                "invalid session or full"
            );
            let provider = self.catalog.pin(&c.provider)?;
            directory.insert(
                session.into(),
                Registration {
                    owner: caller.clone(),
                    provider: c.provider.clone(),
                    digest: provider.digest().into(),
                    creation: op.into(),
                },
            );
        }
        let reg = directory
            .get(session)
            .filter(|r| {
                r.owner == caller
                    || (matches!(caller, Principal::Person(_))
                        && matches!(
                            request,
                            Request::Approve(_) | Request::Resume(_) | Request::Stop(_)
                        ))
            })
            .context("unknown session")?;
        let by = caller.sender();
        let submit = |text: &str| json!({"id":op,"text":text,"by":by});
        let message = match request {
            Request::Create(c) => {
                ensure!(
                    reg.creation == op && reg.provider == c.provider,
                    "session already exists"
                );
                let mut body = json!({"tag":"create","session":session,"provider":{"id":reg.provider,"enabled":true,"digest":reg.digest},
                    "admission":{"held":false,"spaced":true,"brake":false}});
                if let Some(text) = &c.first {
                    body["first"] = submit(text);
                }
                body
            }
            Request::Prompt(c) => json!({"tag":"submit","prompt":submit(&c.text)}),
            Request::Approve(c) => {
                ensure!(by == "person", "person required");
                json!({"tag":"approve","by":by,"epoch":c.epoch,"sequence":c.sequence,"request":c.request,"option":c.option})
            }
            Request::Resume(_) => {
                ensure!(by == "person", "person required");
                json!({"tag":"resume","by":by})
            }
            Request::Stop(c) => json!({"tag":"stop","prompt":c.prompt}),
            _ => bail!("not a command"),
        };
        let input = a::Message {
            tag: a::MessageTag::Message,
            payload: message.to_string(),
        };
        let actor = key(session);
        let id = command(op);
        if let Some(previous) = self.db.item(&actor, &id)? {
            ensure!(
                previous.input == a::Input::Message(input),
                "operation conflict"
            );
        } else {
            let _pin = self.provider(reg)?;
            let (recipient, rev, state) = if create {
                (
                    "directory".into(),
                    revision,
                    serde_json::to_string(&directory)?,
                )
            } else {
                let recipient = format!("intake:{session}");
                let (rev, mut commands) = self.index::<Vec<String>>(&recipient)?;
                ensure!(commands.len() < 128, "full");
                self.check_action(session, reg, request)?;
                commands.push(op.into());
                (recipient, rev, serde_json::to_string(&commands)?)
            };
            let mut p = proposal(state);
            p.messages.push(a::Outgoing {
                actor,
                input_id: id,
                input,
            });
            let turn = a::Turn {
                actor: recipient,
                expected_rev: rev,
                source_pos: rev + 1,
                input_id: format!("index:{}", rev + 1),
                proposal: p,
            };
            ensure!(
                self.db.clone().commit(turn)? == a::Commit::Committed,
                "concurrent change"
            );
        }
        Ok(Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            session: session.into(),
            operation: op.into(),
            start: if create {
                Some(self.summary(session, reg)?.start)
            } else {
                None
            },
        }))
    }
}

impl Backend for Joined {
    async fn execute(&self, caller: Caller, request: Request) -> Result<Response, Problem> {
        request.validate()?;
        let owner = match caller {
            Caller::Person { subject } => Principal::Person(subject),
            Caller::AgentSession { session } => Principal::Agent(session),
        };
        let service = self.clone();
        let error = || {
            problem(
                "operation",
                "inspect history before acting",
                "unavailable or refused",
            )
        };
        tokio::task::spawn_blocking(move || {
            if request.key().is_some() {
                service.accept(owner, &request)
            } else {
                service.read(&owner, &request)
            }
        })
        .await
        .map_err(|_| error())?
        .map_err(|_| error())
    }
}
