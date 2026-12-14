//! Explicit, short-lived read grants on a validated Blueprint plan.
//! The browser's pending plan owns the only strong reference.
use super::{compiler, mirror::operations::Review};
use crate::core::{Hub, ProductPermissionObservation};
use parking_lot::Mutex;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock, Weak},
    time::Instant,
};
type Key = (String, String, String);
static GRANTS: LazyLock<Mutex<BTreeMap<Key, Weak<Proposal>>>> = LazyLock::new(Default::default);

pub struct Proposal {
    username: String,
    permission: ProductPermissionObservation,
    expires: Instant,
    documents: Vec<Value>,
    digest: String,
}
impl Proposal {
    pub fn current(&self, hub: &Hub) -> bool {
        self.expires > Instant::now() && self.permission.current(hub, &self.username)
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn documents(&self) -> &[Value] {
        &self.documents
    }
}

pub fn grant(
    review: &Review,
    hub: &Hub,
    username: &str,
    permission: ProductPermissionObservation,
    session: &str,
    name: &str,
    expires: Instant,
) -> Option<Arc<Proposal>> {
    let owner = review.proposal_owner();
    let info = hub.session_info(session)?;
    if !compiler::files::slug(name)
        || info.meta.owner_user_id.as_deref() != Some(owner)
        || info.meta.system
        || info.meta.closing
        || permission.role() != crate::admin::AdminRole::Owner
        || !permission.current(hub, username)
    {
        return None;
    }
    let documents = review.proposal_documents()?;
    let proposal = Arc::new(Proposal {
        username: username.into(),
        permission,
        expires,
        documents,
        digest: review.plan().digest.clone(),
    });
    let key = (owner.into(), session.into(), name.into());
    let mut grants = GRANTS.lock();
    grants.retain(|_, v| v.strong_count() > 0);
    if grants
        .get(&key)
        .and_then(Weak::upgrade)
        .is_some_and(|v| v.current(hub))
    {
        return None;
    }
    grants.insert(key, Arc::downgrade(&proposal));
    Some(proposal)
}

pub fn lookup(hub: &Hub, owner: &str, session: &str, name: &str) -> Option<Arc<Proposal>> {
    let key = (owner.into(), session.into(), name.into());
    let proposal = GRANTS.lock().get(&key)?.upgrade()?;
    proposal.current(hub).then_some(proposal)
}
