//! Shared actor boundary. Only a committed attempt may reach a worker.
mod generated;
pub use generated::*;

pub trait Ledger {
    type Error;
    fn commit(&mut self, turn: Turn) -> Result<Commit, Self::Error>;
}

/// An uncertain write permits lookup only. Implementations must never retry it.
pub trait WorkerLink: Send + Sync {
    type Error;
    fn start(&self, attempt: &Attempt) -> impl Future<Output = Outcome> + Send;
    fn write(&self, attempt: &Attempt, content: &str) -> impl Future<Output = Outcome> + Send;
    fn stop(&self, attempt: &Attempt) -> impl Future<Output = Outcome> + Send;
    fn answer(&self, answer: &AnswerPermission) -> impl Future<Output = Outcome> + Send;
    fn lookup(&self, attempt_id: &str) -> impl Future<Output = Outcome> + Send;
    fn follow(
        &self,
        session: &str,
        cursor: &str,
    ) -> impl Future<Output = Result<Page, Self::Error>> + Send;
}
