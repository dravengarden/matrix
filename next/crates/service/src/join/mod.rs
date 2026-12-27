//! Native intake, followed by Pack decisions and separate, numbered dispatch.
mod account;
pub use account::{PrivatePlacement, account_policy, account_refusal};
mod actor;
mod dispatch;
mod machine;
pub use machine::{MachineJournal, MachineRoute};
mod events;
mod recovery;
mod reply;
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

/// Trusted admission snapshot for intake. The writer separately checks authority.
#[derive(Clone, Copy)]
pub enum StartGate {
    Open,
    Held,
    Spacing,
    Brake,
}

#[derive(Clone)]
pub struct Joined {
    db: Journal,
    catalog: Arc<Catalog>,
    scope: String,
    gate: Arc<dyn Fn(&str) -> StartGate + Send + Sync>,
    clock: fn() -> u64,
    recovered: Option<Arc<tokio::sync::Notify>>,
    dispatch: Arc<tokio::sync::Notify>,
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

struct Intake {
    input: a::Input,
    registration: Registration,
    caller: Principal,
    id: String,
    create: bool,
}

impl Joined {
    /// The fixture routes one host-approved account per journal.
    pub fn new(db: Journal, catalog: Arc<Catalog>, scope: String) -> Self {
        let service = Self {
            dispatch: Arc::default(),
            clock: || 0,
            recovered: None,
            db,
            catalog,
            scope,
            gate: Arc::new(|_| StartGate::Open),
        };
        service.check_pending();
        service
    }
    pub(crate) fn with_clock(mut self, clock: fn() -> u64) -> Self {
        self.clock = clock;
        self.recovered = Some(Arc::default());
        self
    }
    pub(crate) fn provider_id(&self, session: &str) -> Result<String> {
        Ok(self.registration(session)?.provider)
    }
    pub(crate) fn recovered(&self) {
        if let Some(done) = &self.recovered {
            done.notify_waiters();
        }
    }
    // A command can arrive while the actor still owes the preceding result.
    // Wait before intake, never resubmit the command or skip the head.
    async fn wait_for_input(&self, actor: &str) -> Result<()> {
        let Some(done) = &self.recovered else {
            return Ok(());
        };
        self.wake();
        let drain = async {
            loop {
                let next = done.notified();
                if self.db.next(actor, (self.clock)())?.is_none() {
                    return Ok::<_, anyhow::Error>(());
                }
                next.await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(1), drain).await??;
        Ok(())
    }
    pub(crate) fn wake(&self) {
        self.dispatch.notify_one();
    }
    pub fn with_admission(
        mut self,
        gate: impl Fn(&str) -> StartGate + Send + Sync + 'static,
    ) -> Self {
        self.gate = Arc::new(gate);
        self
    }

    fn register(&self) -> Result<BTreeMap<String, Registration>> {
        self.db.read_with(|tx| {
            let mut stmt = tx.prepare(
                "SELECT session, registration FROM service_sessions ORDER BY rowid LIMIT 65",
            )?;
            let mut rows = stmt.query([])?;
            let mut directory = BTreeMap::new();
            while let Some(r) = rows.next()? {
                directory.insert(r.get(0)?, serde_json::from_slice(&r.get::<_, Vec<u8>>(1)?)?);
            }
            ensure!(directory.len() <= 64, "session limit");
            Ok(directory)
        })
    }

    fn provider(&self, reg: &Registration) -> Result<Pinned> {
        let pin = self.catalog.pin(&reg.provider)?;
        ensure!(
            pin.digest() == reg.digest && pin.manifest().machine_program.is_some(),
            "unavailable provider"
        );
        Ok(pin)
    }

    async fn accept(&self, caller: Principal, request: &Request) -> Result<Response> {
        let (op, session) = request.key().context("expected command")?;
        let mut directory = self.register()?;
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
                let admission = if self.db.item(&key(session), &command(op))?.is_some() {
                    self.message(session, &command(op))?["admission"].clone()
                } else {
                    let gate = (self.gate)(session);
                    json!({"held":matches!(gate,StartGate::Held),"spaced":!matches!(gate,StartGate::Spacing),"brake":matches!(gate,StartGate::Brake)})
                };
                let mut body = json!({"tag":"create","session":session,"provider":{"id":reg.provider,"enabled":true,"digest":reg.digest},
                    "admission":admission});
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
            let recorded: Vec<u8> = self.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT principal FROM service_ops WHERE session=? AND id=?",
                    (session, &id),
                    |row| row.get(0),
                )?)
            })?;
            ensure!(
                previous.input == a::Input::Message(input)
                    && serde_json::from_slice::<Principal>(&recorded)? == caller,
                "operation conflict"
            );
        } else {
            ensure!(!self.review_exists(session, op)?, "operation conflict");
            if !create {
                ensure!(!self.blocked(session)?, "session held");
                self.wait_for_input(&actor).await?;
                self.check_action(session, reg, request)?;
            }
            let intake = Intake {
                input: a::Input::Message(input),
                registration: reg.clone(),
                caller,
                id,
                create,
            };
            let result = self
                .run_input(session, (self.clock)(), None, Some(intake))
                .await?;
            ensure!(result == a::Commit::Committed, "concurrent change");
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
        let result = if let Request::Reevaluate(q) = &request {
            self.reevaluate(&owner, q).await
        } else if request.key().is_some() {
            self.accept(owner, &request).await
        } else {
            self.read(&owner, &request)
        };
        result.map_err(|err| {
            let reason = err.to_string();
            let reason = reason
                .strip_prefix("not accepted: ")
                .unwrap_or(match reason.as_str() {
                    "person required"
                    | "session held"
                    | "wrong held input"
                    | "unknown session"
                    | "operation conflict"
                    | "history full"
                    | "stale approval"
                    | "not running"
                    | "unknown attempt"
                    | "session already exists"
                    | "invalid session or full"
                    | "unavailable provider" => &reason,
                    _ => "unavailable, inspect history before acting",
                });
            let rule = if request.key().is_some() && !reason.starts_with("unavailable,") {
                format!("not accepted: {reason}")
            } else {
                reason.to_owned()
            };
            problem("operation", &rule.chars().take(256).collect::<String>(), "")
        })
    }
}

/// Only exact, known conversation failures are local. Unknown provider
/// signals go to the authority for its configured hold policy.
pub fn account_signal(name: &str) -> Option<account_authority::Signal> {
    match name {
        "contextWindowExceeded"
        | "badRequest"
        | "toolError"
        | "toolFailure"
        | "sandboxError"
        | "sandboxFailure" => None,
        _ => Some(account_authority::Signal {
            name: name.into(),
            group: None,
            login: None,
            for_ms: None,
        }),
    }
}
