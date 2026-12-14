//! Freeze the distinction between configured choices and implicit exceptions.
use super::*;
use crate::managed_calls::Request;
use agent_tools::{CallsPolicy, Choice};

pub(super) fn qualify(p: &mut EffectivePolicy, caller: &str) {
    let Some(targets) = &mut p.targets else {
        return;
    };
    let configured = targets.clone();
    let mut grants = BTreeSet::new();
    if !p.denials.contains("calls") {
        for name in agent_tools::CALL_TARGETS
            .into_iter()
            .chain(configured.iter().map(String::as_str))
        {
            let listed = configured.contains(name);
            let own = !agent_tools::target_allowed_for_caller(name, caller);
            let context = agent_tools::context_only(name);
            if listed {
                grants.insert(format!("configured:{name}"));
            }
            if listed || own || context {
                targets.insert(name.into());
                grants.insert(format!("context:{name}"));
                if listed || context || !configured.is_empty() {
                    grants.insert(format!("standard:{name}"));
                }
                if !context
                    && !p.denials.contains("images")
                    && (!own || !p.denials.contains("self_images"))
                {
                    grants.insert(format!("image:{name}"));
                }
            }
        }
    }
    p.call_eligibility = Some(grants);
}

pub(in crate::server) fn allows_call(
    p: &EffectivePolicy,
    caller: &str,
    target: &str,
    request: &Request,
    settings: &CallsPolicy,
) -> bool {
    let kind = if request.purpose.is_image() {
        "image"
    } else if request.context.sessions.is_empty() {
        "standard"
    } else {
        "context"
    };
    if !p.permits_tool("calls.start")
        || p.denials.contains("calls")
        || p.actions.as_ref().is_some_and(|a| !a.contains("calls"))
        || p.delegation == Some(0)
        || p.concurrency == Some(0)
        || p.targets.as_ref().is_some_and(|t| !t.contains(target))
        || p.call_eligibility
            .as_ref()
            .is_some_and(|g| !g.contains(&format!("{kind}:{target}")))
    {
        return false;
    }
    let mut live = settings.clone();
    live.targets.retain(|t| {
        p.call_eligibility
            .as_ref()
            .is_none_or(|g| g.contains(&format!("configured:{}", t.agent)))
            && p.targets.as_ref().is_none_or(|a| a.contains(&t.agent))
    });
    live.images &= !p.denials.contains("images");
    live.self_images &= !p.denials.contains("self_images");
    if request.purpose.is_image() && agent_tools::image_refusal(&live, caller, target).is_some() {
        return false;
    }
    if agent_tools::context_only(target) {
        return agent_tools::choose_context_only(
            &live,
            caller,
            target,
            request,
            !matches!(
                request.conversation,
                crate::managed_calls::Conversation::Fresh {}
            ),
        )
        .is_ok();
    }
    matches!(
        agent_tools::choose(
            &live,
            caller,
            target,
            agent_tools::own_family(&live, request)
        ),
        Choice::Candidates { .. }
    )
}
