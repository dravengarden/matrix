//! One authenticated text channel per machine. The socket owner feeds frames
//! in order and drops the channel on error. Only controls wait behind an active write.
//! The ledger adapter owns durability and account admission. Successful socket
//! submission alone says nothing about the outcome of a turn.
pub mod black;
mod connection;

tokio::task_local! {
    static WAIT_PAUSED: std::sync::Arc<std::sync::atomic::AtomicBool>;
}

/// A running snapshot may go out if the line remains open. Shutdown must
/// never wait for this pause. Only direct, read-only waits install the flag.
pub async fn pause_wait_reply(until: clock::Instant) {
    let _ = WAIT_PAUSED.try_with(|paused| paused.store(true, std::sync::atomic::Ordering::Release));
    clock::sleep_until(until).await;
    let _ =
        WAIT_PAUSED.try_with(|paused| paused.store(false, std::sync::atomic::Ordering::Release));
}

mod view;
mod wire;

use actor_contract::{AnswerPermission, Attempt, Outcome, Page, Unknown, UnknownTag, WorkerLink};
/// The answer to a request about the checkout of a deleted session.
pub const CLEANUP_PREFIX: &str = "reclaim-";
pub const FLOOR_PREFIX: &str = "matrix.egress_facts.v1:";
pub use connection::vendor;
pub use machine_floor::Vendor;
/// Whether the Machine has a line now.
pub type LineCheck = Arc<dyn Fn() -> bool + Send + Sync>;
pub type FloorCheck = Arc<dyn Fn(Vendor) -> Result<(), String> + Send + Sync>;
pub use connection::execution::{Execution, Line};
pub use connection::{Challenge, Connection, Link, Trust};
pub use view::{Action, Prompt, Receipt, Request, Session, View, question_key};

use account_authority::{Authority, Clock, Signal, Store};
use std::sync::Arc;

/// One text stream. A leased frame is never buffered, and a short write
/// continues the same frame. Only protocol and stop/permission controls use
/// `control`. They may wait in order in a bounded queue behind a slow reader;
/// [`Error::Busy`] means the queue is full and nothing was taken.
/// Dropping the channel must close its transport and release a blocked reader.
/// The link drops it on silence, replacement or explicit disconnection.
pub trait Channel: account_authority::Stream + Send {
    /// True while control frames are buffered for a socket write.
    fn queued(&self) -> bool {
        false
    }
    fn floor(&self, _vendor: Vendor) -> Result<(), String> {
        Err("Missing Machine floor policy".into())
    }
    fn refresh_floor(&mut self) -> Result<Option<std::time::Duration>, Error> {
        Ok(None)
    }
    /// True means the verifier consumed the reply, including failures.
    fn floor_reply(&mut self, _text: &str, _unix_ms: i64) -> bool {
        false
    }
    fn control(&mut self, text: &str) -> Result<(), Error>;
    /// Begins the frame now or not at all. False: no byte of it left, nothing
    /// is kept for later.
    fn attempt(&mut self, _text: &str) -> Result<bool, Error> {
        Ok(false)
    }
}

/// A nonblocking last look at the session admission. Held through the last byte.
pub trait Gate: Send + Sync {
    fn valid(&self) -> bool;
}

/// Evidence from the native committed attempt, never from a caller's payload.
/// The duration comes from the account's effective write policy.
pub struct Admission {
    pub account: String,
    pub provider: String,
    pub provider_account_id: machine_wire::ProviderAccountId,
    pub place: account_authority::Place,
    pub login: u64,
    /// The generations a session may be pinned to. They differ from `login`
    /// only where one sign-in serves several Machines: there a new sign-in
    /// does not end what the one before it started.
    pub first: u64,
    pub credential: u64,
    pub by: account_authority::By,
    pub groups: Option<std::collections::BTreeSet<String>>,
    pub write_ms: u64,
}
impl Admission {
    pub(crate) fn accepts(&self, pinned: u64) -> bool {
        (self.first..=self.credential).contains(&pinned)
    }
}

/// Private transcript input. Only the transcript assigns session numbers to
/// accepted events. Keep the source position alongside them for replay.
pub struct Source<'a> {
    pub session: &'a str,
    pub epoch: &'a str,
    pub position: u64,
    pub raw: &'a str,
    /// None is private, opaque evidence. Never interpret it as a command result.
    pub event: Option<&'a machine_wire::RuntimeEvent>,
}

/// Stored by the ledger with the evidence, in commit order for this Machine.
/// Remove only after the authority has accepted this exact report.
pub type PendingReport = (String, account_authority::Report);

/// Run the Journal decision under the current Machine connection lock.
pub enum InventoryCheck {
    Finished,
    Waiting,
}
/// The callback checks durable prerequisites before renewal, then rechecks
/// and commits only with a fresh, authenticated inventory under the lock.
pub type CheckGone =
    Arc<dyn Fn(&str, &str, bool, &mut dyn FnMut(bool) -> bool) -> InventoryCheck + Send + Sync>;

/// Intake check only. Dispatch still validates the worker under the line lock.
/// None asks only about the authenticated line for a new session.
/// Ends when it is dropped. See `Ledger::unsent`.
pub type Hold = Box<dyn Send>;
pub type CheckReady = Arc<dyn Fn(Option<&str>) -> bool + Send + Sync>;

/// Native adapter over the one attempts table and the transcript. Each
/// mutation must compare the supplied binding and position in its transaction.
/// A recorded outcome and its actor inbox entry always commit together.
pub trait Ledger: Send {
    fn prompt_trace(
        &self,
        _session: &Session,
        _attempt: &str,
    ) -> Option<machine_wire::TraceCarrier> {
        None
    }
    /// Exact package, key account and Machine checked again at launch.
    fn deepseek_gateway(&self, _launch: &machine_wire::StartSession) -> bool {
        false
    }
    fn observe_subagents(&self, _session: &Session) -> bool {
        false
    }
    fn windows(&self, _binding: &Session, _id: &str, _report: &str) {}
    fn independent_subscription(&self, _account: &machine_wire::ProviderAccountId) -> bool {
        false
    }
    /// The vault of the service holds the credential of this account.
    fn one_sign_in(&self, _provider: &str, _account: &machine_wire::ProviderAccountId) -> bool {
        false
    }
    /// The vault holds this account, with or without a place on this Machine. A
    /// Machine without one still gets the wipe of its copy, and nothing else.
    fn vaulted(&self, _provider: &str, _account: &machine_wire::ProviderAccountId) -> bool {
        false
    }
    /// The Machine replaced the worker of `view` because of the vault. With a
    /// position its exit follows there. Without one the replacement was seen.
    fn rolled(&self, _view: &View, _exit: Option<u64>) -> Result<(), Error> {
        Ok(())
    }
    fn side_result(
        &self,
        _session: &str,
        _worker: &str,
        _id: &str,
        _event: &machine_wire::SideEvent,
    ) -> Result<(), Error> {
        Ok(())
    }
    fn calls_allowed(&self, _session: &Session) -> bool {
        false
    }
    /// Transport for the authenticated Machine, shared across its accounts.
    fn execution(&self) -> Option<Arc<dyn Execution>>;
    /// Required placement for the committed account, independent of whether
    /// the supplied launch happens to contain a binding.
    fn session_execution(&self, session: &Session) -> Result<Option<Arc<dyn Execution>>, Error>;
    fn place(&self, machine: &str, launch: &mut machine_wire::StartSession) -> Result<(), Error>;
    type Guard: Gate;
    type Accounts: Store;
    type Time: Clock;
    fn plugin_vendor(&self, session: &str) -> Result<Option<Vendor>, Error>;
    fn register_ready(&self, _check: CheckReady) {}
    fn register_check(&self, _check: CheckGone) {}
    fn late(&self, _session: &str, _epoch: &str, _text: &str) -> Result<bool, Error> {
        Ok(false)
    }
    /// A fresh live snapshot on reconnect or a pre-stop refusal of an idle End.
    fn idle_returned(&self, _view: &View, _refused: Option<&str>) -> Result<(), Error> {
        Ok(())
    }
    fn hibernated(&self, _view: &View, _last: u64) -> Result<(), Error> {
        Ok(())
    }
    /// Positive evidence for every stale request in a caught-up worker snapshot.
    /// It reads each event of this worker once, in short reads. While a
    /// prompt waits for its first byte, the answer of its preparation stands,
    /// so no frame makes the link ask again.
    fn questions_ended(&self, view: &View, requests: &[String]) -> Result<bool, Error>;
    /// A display count only. Never used for admission or retirement.
    fn background(&self, _binding: &Session, _worker: &str, _count: Option<u32>) {}
    /// Diagnostic only. Includes repeated, unchanged, caught-up snapshots.
    fn worker_activity(&self, _view: &View, _working: bool) -> Result<(), Error> {
        Ok(())
    }
    fn inventory(&self, _workers: &[machine_wire::WorkerSnapshot]) -> Result<(), Error> {
        Ok(())
    }
    /// The first snapshot of a worker the inventory of this line did not name,
    /// or named without its state.
    fn rejoined(&self, worker: &machine_wire::WorkerSnapshot) -> Result<(), Error>;
    fn authority(&self) -> Arc<Authority<Self::Accounts, Self::Time>>;
    /// All accounts placed here, including ones with no current worker.
    fn accounts(&self, machine: &str) -> Result<Vec<String>, Error>;
    /// Check the current policy without spending a number. The lease still
    /// decides immediately before the write.
    fn preflight(
        &self,
        _account: &str,
        _attempt: &account_authority::Attempt,
    ) -> Result<(), Error> {
        Ok(())
    }
    /// Persist the highest advertised position, including gaps across restart.
    fn observe(&mut self, _view: &View, _position: u64) -> Result<(), Error> {
        Ok(())
    }
    /// The thread that the first worker of this session copies.
    fn native_fork(&self, _session: &str) -> Result<Option<machine_wire::NativeFork>, Error> {
        Ok(None)
    }
    fn initial_options(
        &self,
        _session: &str,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, Error> {
        Ok(None)
    }
    fn before_prompt(
        &self,
        _request: &Request,
        _view: &View,
    ) -> Result<Option<(Self::Guard, machine_wire::CoreCommand)>, Error> {
        Ok(None)
    }
    fn admission(&self, request: &Request) -> Result<Admission, Error>;
    /// Classify against the pinned program rules. Check the source and
    /// placement, never interpret an arbitrary error string as authority.
    fn refusals(
        &self,
        machine: &str,
        frame: &machine_wire::MachineFrame,
    ) -> Result<Vec<(String, Signal)>, Error>;
    fn line_closed(&self) -> Result<(), Error> {
        Ok(())
    }
    fn pending_report(&self) -> Result<Option<PendingReport>, Error>;
    fn reported(&mut self, report: &PendingReport) -> Result<(), Error>;
    fn bind(
        &mut self,
        next: &View,
        prior: Option<&View>,
        report: Option<PendingReport>,
    ) -> Result<(), Error>;
    fn view(&self, session: &str) -> Result<Option<View>, Error>;
    /// Nothing more is taken from the worker of this session, since its own
    /// record cannot be read. A person must be able to see that.
    fn unreadable(&self, _session: &str) {}
    fn receipt(&self, id: &str) -> Result<Option<Receipt>, Error>;
    /// Ask again what the claim of this prompt or steer asked. None when it may not
    /// leave any more, or when its attempt has an outcome. This runs at each
    /// look before the first byte, so it may not read the history of a session.
    /// Nothing may be accepted from this answer on until the hold that comes with
    /// it is dropped: an End or a Stop is either seen here, or comes after the
    /// first byte. Who has the hold asks the ledger nothing and waits for no lock.
    fn unsent(&self, request: &Request) -> Result<Option<(View, Hold)>, Error>;
    /// The unique latest claimed start in this binding, including a ready worker.
    fn start_for(&self, binding: &Session) -> Result<Option<Receipt>, Error>;
    /// Sessions of this line whose launch got no answer that names a worker.
    /// Only those a fresh look at the Machine may settle.
    fn lost_starts(&self) -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }
    /// Sessions of this line with the idle End that was sent for their worker
    /// and that nobody has confirmed.
    fn idle_ends(&self) -> Result<Vec<(String, String)>, Error> {
        Ok(Vec::new())
    }
    /// Validate the committed payload, epoch, open attempts and permission
    /// uniqueness. Only a fresh exclusive claim can return a write guard.
    fn claim(&mut self, req: &Request, view: &View) -> Result<Self::Guard, Error>;
    fn settle(
        &mut self,
        attempt: &Attempt,
        outcome: &Outcome,
        proof: &str,
        report: Option<PendingReport>,
    ) -> Result<(), Error>;
    /// The service must authenticate and record an explicit person's decision
    /// for this exact unknown prompt or start. Preserve its outcome and prevent resend.
    fn confirm_review(&mut self, attempt: &Attempt, report: PendingReport) -> Result<(), Error>;
    /// Private evidence log. Never print the raw frame.
    fn keep(&mut self, raw: &str) -> Result<(), Error>;
    fn duplicate(&self, source: &Source<'_>) -> Result<bool, Error>;
    /// Append one event to the transcript, advancing its position and any
    /// matching attempt and inbox in the same transaction before ACK.
    fn commit_with(
        &mut self,
        source: Source<'_>,
        prior: &View,
        next: &View,
        written: Option<&Attempt>,
        report: Option<PendingReport>,
    ) -> Result<(), Error>;
    fn page(&self, session: &str, cursor: &str) -> Result<Page, Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Closed,
    Protocol,
    Untrusted,
    Stale,
    Conflict,
    Busy,
    /// The adapter proved the claim did not commit.
    Unclaimed,
    /// This call exclusively acquired the claim but returned no send guard.
    /// Never use this for an ambiguous commit or a previously claimed ID.
    ClaimedUnsent,
    Limit,
    Storage,
    Account,
    Cursor,
    UnknownFrame,
}

fn valid<T: serde::Serialize + serde::de::DeserializeOwned>(input: &T) -> bool {
    serde_json::to_vec(input).is_ok_and(|bytes| actor_contract::decode::<T>(&bytes).is_ok())
}

fn unknown() -> Outcome {
    Outcome::Unknown(Unknown {
        tag: UnknownTag::Unknown,
    })
}

impl<L: Ledger> Link<L> {
    pub async fn write_prompt(&self, attempt: &Attempt, prompt: Prompt) -> Outcome {
        self.deliver(attempt, Action::Prompt(prompt)).await
    }
    /// Provision a session from the service's checked placement. The numeric
    /// attempt epoch and the worker's opaque epoch are distinct.
    pub fn bind(&self, session: Session) -> Result<(), Error> {
        self.with(|inner| {
            let vendor = inner.required(&session.launch)?;
            if (session.worker.is_none() || vendor == Some(Vendor::Anthropic))
                && inner.floor(vendor).is_err()
            {
                return Err(Error::Untrusted);
            }
            let mut session = session;
            inner.ledger.place(&inner.machine, &mut session.launch)?;
            inner.bind(session)
        })
    }
    /// A person verified that this exact worker is gone after an empty inventory.
    /// Absence alone never ends a binding.
    pub fn confirm_gone(&self, binding: &Session) -> Result<(), Error> {
        self.with(|inner| inner.confirm_gone(binding))
    }
    /// Called only by the native owner after explicit review of the named prompt or start.
    pub fn confirm_review(&self, attempt: &Attempt) -> Result<(), Error> {
        self.with(|inner| inner.confirm_review(attempt))
    }
    fn perform(&self, attempt: &Attempt, action: Action) -> Outcome {
        if !valid(attempt) {
            return unknown();
        }
        let request = Request {
            attempt: attempt.clone(),
            action,
        };
        self.with(|inner| inner.control(&request))
            .unwrap_or_else(|_| unknown())
    }
    pub fn hibernate(&self, attempt: &Attempt) -> Outcome {
        self.perform(attempt, Action::Hibernate)
    }
    pub async fn aside(
        &self,
        a: &Attempt,
        worker: String,
        question: String,
        history: Vec<machine_wire::SideExchange>,
    ) -> Outcome {
        self.deliver(
            a,
            Action::Aside {
                worker,
                question,
                history,
            },
        )
        .await
    }
    pub async fn wrap_hint(&self, a: &Attempt, worker: String, turn: String) -> Outcome {
        self.deliver(a, Action::Wrap { worker, turn }).await
    }
    pub async fn steer(&self, a: &Attempt, worker: &str, turn: &str, text: &str) -> Outcome {
        self.deliver_steer(a, worker, turn, text, false).await
    }
    pub async fn deliver_steer(
        &self,
        a: &Attempt,
        worker: &str,
        turn: &str,
        text: &str,
        checkpoint: bool,
    ) -> Outcome {
        self.deliver(
            a,
            Action::Steer {
                checkpoint,
                worker: worker.into(),
                turn: turn.into(),
                text: text.into(),
            },
        )
        .await
    }
    pub fn stop_session(&self, attempt: &Attempt) -> Outcome {
        self.perform(attempt, Action::StopSession)
    }
}

impl<L: Ledger> WorkerLink for Link<L> {
    type Error = Error;
    async fn start(&self, attempt: &Attempt) -> Outcome {
        self.deliver(attempt, Action::Start).await
    }
    async fn write(&self, attempt: &Attempt, content: &str) -> Outcome {
        self.deliver(attempt, Action::Prompt(content.into())).await
    }
    async fn stop(&self, attempt: &Attempt) -> Outcome {
        self.perform(attempt, Action::Cancel)
    }
    async fn answer(&self, answer: &AnswerPermission) -> Outcome {
        if !valid(answer) {
            return unknown();
        }
        self.perform(
            &answer.attempt,
            Action::Permission {
                answer: answer.answer_id.clone(),
                request: answer.request_id.clone(),
                option: answer.answer.as_ref().map_or_else(
                    || answer.option_id.clone(),
                    |content| format!("{}:{content}", answer.option_id),
                ),
            },
        )
    }
    async fn lookup(&self, id: &str) -> Outcome {
        self.with(|inner| inner.lookup(id))
            .unwrap_or_else(|_| unknown())
    }
    async fn follow(&self, session: &str, cursor: &str) -> Result<Page, Error> {
        self.with(|inner| inner.ledger.page(session, cursor))
    }
}

/// Protocol 81 rejects the exact EnsureSession cwd before calling the broker.
pub const UNTRUSTED_WORKSPACE: &str = "session workspace is outside this Machine's trusted roots: ";
/// Followed by the generation that the launch asked for.
pub const NO_WORKER_PROGRAM: &str = "no worker executable registered for generation ";

/// Only gateway actions that can resume without repeating an effect.
/// Keep this closed list aligned with managed_calls/host/resume.rs.
pub fn gateway_read(raw: &serde_json::Value) -> bool {
    match raw["kind"].as_str() {
        Some("agent_status" | "agent_read" | "inspect" | "wait" | "result" | "observe") => true,
        Some("agent_invoke") if raw["peer_wait_ms"].is_null() => matches!(
            raw["action"].as_str(),
            Some(
                "calls.list"
                    | "calls.capabilities"
                    | "calls.inspect"
                    | "calls.get"
                    | "calls.observe"
                    | "calls.wait"
                    | "api.help"
                    | "control.list"
                    | "control.describe"
                    | "control.read"
                    | "models.resolve"
                    | "session.info"
                    | "session.usage"
                    | "session.queue"
                    | "session.drafts"
                    | "session.message"
                    | "session.events"
                    | "session.history"
                    | "session.event"
                    | "session.search"
                    | "sessions.list"
                    | "sessions.info"
                    | "sessions.usage"
                    | "sessions.queue"
                    | "sessions.drafts"
                    | "sessions.message"
                    | "sessions.events"
                    | "sessions.history"
                    | "sessions.event"
                    | "sessions.search"
                    | "documents.list"
                    | "documents.read"
                    | "docs.list"
                    | "docs.read"
                    | "machines.list"
                    | "machines.read"
                    | "usage.list"
                    | "usage.read"
                    | "usage.diagnostics"
                    | "configuration.schema"
                    | "configuration.read"
            )
        ),
        _ => false,
    }
}

#[test]
fn only_reads_may_cross_a_release_hold() {
    use serde_json::json;
    for kind in [
        "agent_status",
        "agent_read",
        "inspect",
        "wait",
        "observe",
        "result",
    ] {
        assert!(gateway_read(&json!({"kind":kind})));
    }
    for (action, read) in [
        ("calls.wait", true),
        ("sessions.info", true),
        ("calls.start", false),
        ("calls.result", false),
        ("calls.cancel", false),
        ("other", false),
    ] {
        assert_eq!(
            gateway_read(&json!({"kind":"agent_invoke","action":action})),
            read
        );
        assert!(!gateway_read(
            &json!({"kind":"agent_invoke","action":action,"peer_wait_ms":10})
        ));
    }
    assert!(!gateway_read(&json!({"kind":"cancel"})));
}
