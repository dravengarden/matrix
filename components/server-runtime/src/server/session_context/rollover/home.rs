//! The actor's side of before_dispatch. Only an already admitted prompt can
//! use this, after lifecycle checks and while the policy read lock is held.
use super::{allows_rollover, context_usage_gate, is_command_or_compaction};
use crate::{
    agent_model::Status,
    context_rollover::{Digest, Policy, Rollover},
    core::{SessionMeta, session_continuation::home::Renewal},
    prompt_origin::DeliveryOrigin,
};
use std::time::Duration;

pub struct Dispatch<'a> {
    pub cmid: &'a str,
    pub content: &'a [serde_json::Value],
    pub origin: Option<&'a DeliveryOrigin>,
    pub trigger: &'a DeliveryOrigin,
    pub dispatch_origin: &'a DeliveryOrigin,
}

/// Inputs read under the lifecycle guard. An unknown worker is never dormant.
pub struct Dormant<'a> {
    pub meta: &'a SessionMeta,
    pub revision: u64,
    pub dormant: bool,
    pub managed_child: bool,
    /// Presence of any native fork receipt, including a settled fork.
    pub native_fork: bool,
    pub context: &'a crate::session_context::Context,
    pub advancing: bool,
    pub policy: Option<&'a Policy>,
    pub idle: Duration,
    pub last_seq: u64,
    pub now_ms: i64,
}

impl<'a> Dormant<'a> {
    /// No effect is proposed. The receipt, history marker and binding reset
    /// still have to win the comparison in the session transaction.
    pub fn renewal(&self, prompt: &Dispatch<'a>, digest: Digest) -> Option<Renewal<'a>> {
        let policy = self.policy?;
        let meta = self.meta;
        if !self.dormant
            || meta.status != Status::Exited
            || self.managed_child
            || self.native_fork
            || self.context.pending()
            || self.advancing
            || meta.system
            || meta.closing
            || meta.background_tasks != 0
            || self.last_seq == 0
            || !policy.due(self.idle, meta.context_used)
            || context_usage_gate(meta, policy).is_err()
            || prompt.cmid.is_empty()
            || !allows_rollover(
                prompt.origin,
                prompt.trigger,
                prompt.dispatch_origin,
                prompt.cmid,
            )
            || is_command_or_compaction("", prompt.content)
        {
            return None;
        }
        Some(Renewal {
            session: &meta.id,
            cmid: prompt.cmid,
            native: meta.agent_session_id.as_deref()?,
            revision: self.revision,
            at_ms: self.now_ms,
            rollover: Rollover {
                before: self.last_seq.checked_add(1)?,
                idle_ms: u64::try_from(self.idle.as_millis()).ok()?,
                context_used: meta.context_used,
                digest,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_eligible_dormant_dispatch_can_propose_a_renewal() {
        let hub = crate::core::Hub::new();
        hub.create_local_session(
            "s".into(),
            "claude-code".into(),
            "/tmp".into(),
            "title".into(),
            crate::core::SessionOrigin::Api,
            false,
        );
        let mut meta = hub.session_info("s").unwrap().meta;
        meta.status = Status::Exited;
        meta.agent_session_id = Some("thread".into());
        meta.context_used = 100_000;
        let policy = crate::context_rollover::policy(None, None, &meta.provider);
        let context = crate::session_context::Context::default();
        let mut facts = Dormant {
            meta: &meta,
            revision: 1,
            dormant: true,
            managed_child: false,
            native_fork: false,
            context: &context,
            advancing: false,
            policy: Some(&policy),
            idle: Duration::from_secs(4000),
            last_seq: 10,
            now_ms: 9,
        };
        let mut prompt = Dispatch {
            cmid: "message",
            origin: None,
            trigger: &DeliveryOrigin::Owner,
            dispatch_origin: &DeliveryOrigin::Owner,
            content: &[],
        };
        let renewal = facts.renewal(&prompt, Digest::default()).unwrap();
        assert_eq!(renewal.rollover.before, 11);
        assert_eq!(renewal.native, "thread");
        facts.native_fork = true;
        assert!(facts.renewal(&prompt, Digest::default()).is_none());
        facts.native_fork = false;
        let pending = crate::session_context::Context {
            revision: 1,
            ..Default::default()
        };
        facts.context = &pending;
        assert!(facts.renewal(&prompt, Digest::default()).is_none());
        facts.context = &context;
        assert!(facts.renewal(&prompt, Digest::default()).is_some());
        prompt.dispatch_origin = &DeliveryOrigin::Automation;
        assert!(facts.renewal(&prompt, Digest::default()).is_none());
        prompt.dispatch_origin = &DeliveryOrigin::Owner;
        facts.dormant = false;
        assert!(facts.renewal(&prompt, Digest::default()).is_none());
        facts.dormant = true;
        facts.policy = None;
        assert!(facts.renewal(&prompt, Digest::default()).is_none());
    }
}
