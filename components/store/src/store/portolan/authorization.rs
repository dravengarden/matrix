//! Scoped to the applying future, never inherited by another request or task.
use super::super::ProductUserSession;
use anyhow::{Result, ensure};
use std::sync::Arc;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Blueprint,
    Preference,
    Agent,
    AgentPatch { admission_revision: i64 },
}
pub struct Request {
    pub purpose: Purpose,
    pub session: ProductUserSession,
    pub current: Box<dyn Fn() -> bool + Send + Sync>,
    pub digest: String,
    pub proof_expires_ms: Option<i64>,
    pub proof: Option<String>,
    pub registry_revision: Option<i64>,
}
tokio::task_local! { static REQUEST:Arc<Request>; }
pub async fn authorized<T>(request: Request, work: impl Future<Output = T>) -> T {
    REQUEST.scope(Arc::new(request), work).await
}
pub(in crate::store) fn request() -> Option<Arc<Request>> {
    REQUEST.try_with(Arc::clone).ok()
}
impl Request {
    pub(in crate::store) fn check(&self, owner: &str, privileged: bool) -> Result<()> {
        ensure!(
            (self.current)()
                && self.session.user_id == owner
                && self.session.revoked_at_ms.is_none()
                && self.session.expires_at_ms > chrono::Utc::now().timestamp_millis()
                && (!privileged
                    || self.proof.is_some()
                        && self
                            .proof_expires_ms
                            .is_some_and(|expiry| expiry > chrono::Utc::now().timestamp_millis())),
            "authorization changed"
        );
        Ok(())
    }
}
