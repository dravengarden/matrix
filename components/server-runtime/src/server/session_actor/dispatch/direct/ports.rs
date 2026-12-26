//! The session lane supplies account admission and a connection. The connection
//! owns the final gate. No worker-map guard can be passed to the sender.
use super::{Arc, Connection, Line, LocalCas, PromptRows, Result, Semaphore};
use crate::provider_account::ProviderAccountId;
use crate::remote_runtime::{
    RemoteRuntime,
    handoff::{FinalGate, Handoff, Settled},
};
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

pub trait Transport: Send + Sync {
    fn hand_off(
        &self,
        prompt: Handoff,
        gate: FinalGate,
        stopped: super::handoff::StopCheck,
    ) -> impl Future<Output = Settled> + Send;
}

impl Transport for RemoteRuntime {
    fn hand_off(
        &self,
        prompt: Handoff,
        gate: FinalGate,
        stopped: super::handoff::StopCheck,
    ) -> impl Future<Output = Settled> + Send {
        // The connection checks the worker itself. In particular the gate
        // can consult worker state during admission without re-entering a lock.
        RemoteRuntime::hand_off_with_stop(self, prompt, gate, Some(stopped)).outcome()
    }
}

pub trait Ports: Send + Sync + 'static {
    type SessionIdentity: Identity;
    type AdmittedPrompt: Admitted;
    type Runtime: Transport;

    fn connection(&self) -> &Self::Runtime;

    fn places(&self) -> Arc<Semaphore>;
    /// Ownership changes must take the write side before moving either owner.
    fn ownership(&self, session: &str) -> Arc<RwLock<()>>;
    fn line(&self, session: &str) -> Option<Line>;
    fn prompt_start_seq(&self, db: &Connection, session: &str) -> Result<u64>;
    fn prepare(
        &self,
        here: &PromptRows,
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
}
