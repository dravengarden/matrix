//! Scoped to the applying future, never inherited by another request or task.
use super::super::ProductUserSession;
use anyhow::{Result, ensure};
use std::sync::Arc;
pub struct Request {
    pub session: ProductUserSession,
    pub current: Box<dyn Fn() -> bool + Send + Sync>,
    pub digest: String,
    pub proof: Option<String>,
    pub registry_revision: Option<i64>,
}
tokio::task_local! { static REQUEST:Arc<Request>; }
pub async fn authorized<T>(request: Request, work: impl Future<Output = T>) -> T {
    REQUEST.scope(Arc::new(request), work).await
}
pub(super) fn request() -> Option<Arc<Request>> {
    REQUEST.try_with(Arc::clone).ok()
}
impl Request {
    pub(super) fn check(&self, owner: &str, privileged: bool) -> Result<()> {
        ensure!(
            self.session.user_id == owner
                && self.session.revoked_at_ms.is_none()
                && self.session.expires_at_ms > chrono::Utc::now().timestamp_millis()
                && (!privileged || self.proof.is_some())
                && (self.current)(),
            "authorization changed"
        );
        Ok(())
    }
}
