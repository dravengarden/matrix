//! Scoped to the applying future, never inherited by another request or task.
use super::super::ProductUserSession;
use anyhow::{Context as _, Result, ensure};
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
/// Shared while a request relies on a sign-in; alone while one ends.
pub(in crate::store) type Gate = Arc<tokio::sync::RwLock<()>>;
type Kept = tokio::sync::Mutex<Option<tokio::sync::OwnedRwLockReadGuard<()>>>;
/// How long a confirmation waits for a sign-in that is just ending.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);
tokio::task_local! {
    static REQUEST:Arc<Request>;
    static KEPT:Arc<Kept>;
}
pub async fn authorized<T>(request: Request, work: impl Future<Output = T>) -> T {
    let work = REQUEST.scope(Arc::new(request), work);
    KEPT.scope(Arc::default(), work).await
}
pub(in crate::store) fn request() -> Option<Arc<Request>> {
    REQUEST.try_with(Arc::clone).ok()
}
/// Keep every sign-in as it is until this request ends, which is after its
/// commits.
pub(in crate::store) async fn keep_sign_ins(gate: &Gate) -> Result<()> {
    let kept = KEPT.try_with(Arc::clone).context("missing authorization")?;
    let mut kept = kept.lock().await;
    if kept.is_none() {
        let shared = tokio::time::timeout(PATIENCE, Arc::clone(gate).read_owned());
        *kept = Some(shared.await.context("the sign-ins are changing")?);
    }
    Ok(())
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
