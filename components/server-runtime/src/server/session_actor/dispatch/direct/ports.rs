//! Sender-facing signatures until admission and handoff land. Only tests supply
//! an implementation. No account rules, credential handling or transport here.
use super::*;
use crate::provider_account::ProviderAccountId;
use serde_json::Value;
use tokio::sync::RwLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expected {
    pub session: String,
    pub owner: u64,
    pub part: u64,
    pub binding: i64,
    pub worker: String,
    pub prompt: u64,
}

pub trait Identity: Send + Sync + 'static {
    fn session(&self) -> &str;
    fn provider(&self) -> &str;
    fn account(&self) -> &ProviderAccountId;
}

pub trait Admitted {
    fn is_for(&self, session: &str, prompt: u64, worker: &str) -> bool;
}

#[derive(Debug)]
pub struct Refusal {
    pub reason: String,
    pub passes: bool,
    pub account: bool,
    pub unknown: Option<String>,
}

pub struct Handoff {
    pub session_id: String,
    pub part: u64,
    pub worker_epoch: String,
    pub command_id: String,
    pub turn_id: String,
    pub cmid: Option<String>,
    pub content: Vec<Value>,
    pub provider: String,
    pub account: ProviderAccountId,
}

pub type FinalGate = Box<dyn FnOnce() -> Result<(), String> + Send>;

pub struct Settled {
    pub session_id: String,
    pub part: u64,
    pub worker_epoch: String,
    pub command_id: String,
    pub outcome: Outcome,
}

pub enum Outcome {
    NotWritten(NotWritten),
    Delivered,
    Refused(String),
    Unknown,
}

pub enum NotWritten {
    NotConnected,
    Worker(&'static str),
    Unsupported(&'static str),
    Repeated,
    Gate(String),
    TooLate,
}

pub trait Awaiting: Send {
    fn outcome(self) -> impl Future<Output = Settled> + Send;
}

pub trait Ports: Send + Sync + 'static {
    type SessionIdentity: Identity;
    type AdmittedPrompt: Admitted;
    type Awaiting: Awaiting;
    const ID_PREFIX: &'static str;

    fn places(&self) -> Arc<Semaphore>;
    /// Ownership changes must take the write side before moving either owner.
    fn ownership(&self, session: &str) -> Arc<RwLock<()>>;
    fn line(&self, session: &str) -> Option<Line>;
    fn from_seq(&self, db: &Connection, session: &str) -> Result<u64>;
    fn prepare(
        &self,
        ledger: &Ledger,
        cas: &LocalCas,
        expected: Expected,
    ) -> impl Future<Output = Result<Self::SessionIdentity, Refusal>> + Send;
    fn admit_dispatch(&self, session: &str) -> impl Future<Output = Result<(), Refusal>> + Send;
    fn admit(
        &self,
        db: &Connection,
        cas: &LocalCas,
        expected: &Expected,
        prepared: &Self::SessionIdentity,
    ) -> Result<Self::AdmittedPrompt, Refusal>;
    fn hand_off(&self, prompt: Handoff, gate: FinalGate) -> Self::Awaiting;
}
