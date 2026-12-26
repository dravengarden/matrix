//! Additional state on the same authorized subscription as the session rows.
//! Each publishing domain supplies its version with its complete snapshot.
use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde_json::Value;
use std::time::Duration;

use super::{Batch, Outbound, Position, ProductPrincipal, View};
use crate::{core::SessionAttention, machine_protocol::MachineSummary, store::Store};

pub(in crate::server) mod activity;
#[cfg(test)]
mod tests;

/// Last committed notification per owner and last settings publication.
/// Inputs from the publishing domains, never from a client.
#[derive(Default)]
pub(in crate::server) struct Notices {
    pub scope: String,
    pub receipt: u64,
    pub accounts: BTreeMap<String, u64>,
    pub settings: u64,
    pub pending: BTreeMap<String, Pending>,
}

/// Committed attention and last published approval, including explicit clears. Calling
/// Approvals::shown during a read would prune requests and change the TTL.
#[derive(Clone, PartialEq)]
pub(in crate::server) struct Pending {
    pub revision: u64,
    pub owner: Option<String>,
    pub provider: String,
    pub approval: Option<Value>,
    pub attention: SessionAttention,
}

pub(super) fn wake(frame: &Outbound) -> bool {
    matches!(
        frame,
        Outbound::Usage { .. }
            | Outbound::Machines { .. }
            | Outbound::AccountUsageChanged { .. }
            | Outbound::CallApproval { .. }
            | Outbound::Settings { .. }
    ) || matches!(frame, Outbound::SyncPatch { state, .. } if state.starts_with("mobile-review:"))
}

pub(in crate::server) struct Public {
    usage_version: u64,
    usage: Value,
    revision: u64,
    machines: Vec<MachineSummary>,
}

impl Public {
    /// Take the same published values as the two broadcast producers.
    /// UsageService::snapshot can schedule a refresh, so never call it here.
    pub(in crate::server) fn published(
        usage_version: u64,
        usage: &crate::usage::UsageSnapshot,
        revision: u64,
        machines: Vec<MachineSummary>,
    ) -> Result<Self> {
        Ok(Self {
            usage_version,
            usage: serde_json::to_value(usage)?,
            revision,
            machines,
        })
    }
}

#[derive(Clone)]
struct Session {
    owner: Option<String>,
    provider: String,
    pending: Option<Pending>,
    review: Outbound,
}

pub(super) struct Projection {
    public: Public,
    account: (String, u64),
    settings: u64,
    sessions: BTreeMap<String, Session>,
}

impl View {
    /// The caller supplies notification versions after the corresponding
    /// writes complete. No command, account data or admin setting is replayed.
    pub(in crate::server) async fn read_global(
        &mut self,
        principal: &ProductPrincipal,
        after: Option<Position>,
        store: &Store,
        public: Public,
        notices: &Notices,
    ) -> Result<Batch> {
        ensure!(principal == &self.principal, "client identity changed");
        use matrix_server_auth::server::principal_can_see_session_meta;
        // The caller already took public and notices. A frame drained here
        // may be newer. Keep a wakeup through errors and cancellation too.
        let previous = self.global_retry.replace(Duration::ZERO);
        ensure!(self.scope == notices.scope, "wrong publication scope");
        let raced = self.drain();
        let documents = store.committed_reviews().await?;
        let mut next = self.capture().await?;
        ensure!(
            next.receipt == notices.receipt,
            "publication and ledger differ"
        );
        let prior = self
            .current
            .as_ref()
            .and_then(|(_, snapshot)| snapshot.global.as_ref());
        let mut sessions = BTreeMap::new();
        let mut waiting = false;
        for (id, owner, value) in documents {
            let Some(meta) = self.hub.session_row(&id) else {
                continue;
            };
            if !principal_can_see_session_meta(principal, &meta)
                || meta.owner_user_id != owner
                || self.hub.is_left_out(&id)
            {
                continue;
            }
            let pending = notices.pending.get(&id);
            if pending.is_some_and(|p| p.owner != owner || p.provider != meta.provider) {
                continue;
            }
            let Some(review) = self.hub.committed_review(&id, &value) else {
                // The Hub can run ahead of SQLite. Keep only a previously
                // verified publication for the same visible identity.
                waiting = true;
                if let Some(old) = prior.and_then(|p| p.sessions.get(&id))
                    && old.owner == owner
                    && old.provider == meta.provider
                {
                    sessions.insert(id, old.clone());
                }
                continue;
            };
            sessions.insert(
                id,
                Session {
                    owner,
                    provider: meta.provider,
                    pending: pending.cloned(),
                    review,
                },
            );
        }
        for meta in &mut next.list {
            // Left-out rows and not-yet-inserted sessions still have a place
            // in the list. Never fall back to live, uncommitted attention.
            let session = sessions.get(&meta.id);
            if session.is_some_and(|s| s.owner != meta.owner_user_id || s.provider != meta.provider)
            {
                sessions.remove(&meta.id);
            }
            if !sessions.contains_key(&meta.id) && !self.hub.is_left_out(&meta.id) {
                waiting = true;
            }
            meta.attention = sessions
                .get(&meta.id)
                .and_then(|s| s.pending.as_ref())
                .map(|p| p.attention.clone())
                .unwrap_or_default();
        }
        let user = &principal.user_id;
        next.global = Some(Projection {
            public,
            account: (
                user.clone(),
                notices.accounts.get(user).copied().unwrap_or_default(),
            ),
            settings: notices.settings,
            sessions,
        });
        let batch = self.publish(next, after)?;
        // Review writes can finish silently. Back off when a write never
        // arrives, while still waking immediately on unrelated publications.
        self.global_retry = if raced {
            Some(Duration::ZERO)
        } else if waiting {
            Some(
                (previous.unwrap_or_default() * 2)
                    .clamp(Duration::from_millis(100), Duration::from_secs(30)),
            )
        } else {
            None
        };
        Ok(batch)
    }
}

impl Projection {
    pub(super) fn compatible(&self, prior: &Self) -> bool {
        prior.sessions.iter().all(|(id, old)| {
            self.sessions
                .get(id)
                .is_some_and(|now| now.owner == old.owner && now.provider == old.provider)
        })
    }

    pub(super) fn advanced(&self, old: &Self) -> bool {
        self.sessions.iter().any(|(id, session)| {
            session.pending.as_ref() != old.sessions.get(id).and_then(|s| s.pending.as_ref())
        })
    }

    pub(super) fn bootstrap(&self) -> Vec<Outbound> {
        self.frames(None)
    }

    pub(super) fn changes(&self, old: &Self) -> Result<Vec<Outbound>> {
        ensure!(
            self.public.usage_version >= old.public.usage_version
                && self.public.revision >= old.public.revision
                && self.account.1 >= old.account.1
                && self.settings >= old.settings,
            "global revision regressed"
        );
        ensure!(
            self.public.usage_version != old.public.usage_version
                || self.public.usage == old.public.usage,
            "inconsistent usage version"
        );
        ensure!(
            self.public.revision != old.public.revision
                || self.public.machines == old.public.machines,
            "inconsistent Machine revision"
        );
        for (id, session) in &self.sessions {
            let Some(before) = old.sessions.get(id) else {
                continue;
            };
            if before.owner != session.owner || before.provider != session.provider {
                continue;
            }
            ensure!(
                before.pending.is_none() || session.pending.is_some(),
                "missing pending publication"
            );
            if let (Some(a), Some(b)) = (&session.pending, &before.pending) {
                ensure!(
                    a.revision > b.revision || a == b,
                    "stale pending publication"
                );
            }
            if let (
                Outbound::SyncPatch { version, .. },
                Outbound::SyncPatch { version: prior, .. },
            ) = (&session.review, &before.review)
            {
                ensure!(version >= prior, "review revision regressed");
            }
        }
        Ok(self.frames(Some(old)))
    }

    fn frames(&self, old: Option<&Self>) -> Vec<Outbound> {
        let mut frames = Vec::new();
        if old.is_none_or(|o| o.public.usage_version != self.public.usage_version) {
            frames.push(Outbound::Usage {
                snapshot: self.public.usage.clone(),
            });
        }
        if self.account.1 > 0 && old.is_none_or(|o| o.account != self.account) {
            frames.push(Outbound::AccountUsageChanged {
                owner_user_id: self.account.0.clone(),
            });
        }
        if old.is_none_or(|o| o.public.revision != self.public.revision) {
            frames.push(Outbound::Machines {
                revision: self.public.revision,
                machines: self.public.machines.clone(),
                resync: old.is_none(),
            });
        }
        // Cardea selection is internal to admin authentication. Product
        // clients only ever received the empty compatibility tombstone.
        if old.is_none_or(|o| o.settings != self.settings) {
            frames.push(Outbound::Settings {
                settings: Default::default(),
            });
        }
        for (id, current) in &self.sessions {
            let before = old.and_then(|o| o.sessions.get(id));
            let prior = before
                .and_then(|s| s.pending.as_ref())
                .and_then(|p| p.approval.as_ref());
            let approval = current.pending.as_ref().and_then(|p| p.approval.as_ref());
            if prior != approval {
                frames.push(Outbound::CallApproval {
                    session_id: id.clone(),
                    approval: approval.cloned(),
                });
            }
            if let Some(patch) = review_change(&current.review, before) {
                frames.push(patch);
            }
        }
        frames
    }
}

fn review_change(current: &Outbound, before: Option<&Session>) -> Option<Outbound> {
    // The Hub sends no operation IDs in a fresh mobile bootstrap.
    let Some(before) = before else {
        let mut patch = current.clone();
        if let Outbound::SyncPatch { confirmed, .. } = &mut patch {
            confirmed.clear();
        }
        return Some(patch);
    };
    let (
        Outbound::SyncPatch {
            version,
            value,
            confirmed,
            state,
            ..
        },
        Outbound::SyncPatch {
            version: prior,
            confirmed: seen,
            ..
        },
    ) = (current, &before.review)
    else {
        unreachable!("only review patches")
    };
    if version == prior {
        return None;
    }
    if *version != prior.saturating_add(1) {
        return Some(current.clone());
    }
    Some(Outbound::SyncPatch {
        state: state.clone(),
        value: value.clone(),
        version: *version,
        confirmed: confirmed
            .iter()
            .filter(|id| !seen.contains(id))
            .cloned()
            .collect(),
        resync: false,
    })
}
