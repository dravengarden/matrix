//! Creation side of the delegated-goal watch. The goal is an internal typed
//! request extension, not an HTTP creation-body field or ambient global state.
//! The remote execution creation helper has its own legacy initial-prompt
//! writer; scope the goal to the enclosing creation future until that helper
//! accepts typed initial content itself. Both paths use the same durable queue
//! and exact creation cmid, before the preparation guard is released.

use super::*;
use crate::prompt_origin::RequestCaller;
use crate::runtime_wire::delegation_goal::DelegationGoal;
use agent_client_protocol::v1::schema::ContentBlock;

pub(in crate::server) struct CreationGoal {
    source: String,
    goal: DelegationGoal,
    prompt: String,
    caller: RequestCaller,
}

tokio::task_local! {
    static CURRENT: CreationGoal;
}

impl CreationGoal {
    pub(in crate::server) fn new(
        goal: DelegationGoal,
        req: &NewSessionRequest,
        caller: &RequestCaller,
        inheritance: Option<&SessionCreationInheritance>,
    ) -> Result<Self, &'static str> {
        let inheritance = inheritance
            .filter(|input| input.delegated)
            .ok_or("invalid_argument")?;
        let prompt = req
            .initial_prompt
            .as_ref()
            .filter(|text| !text.trim().is_empty())
            .ok_or("invalid_argument")?;
        if req.provider != "codex"
            || !goal.valid()
            || caller != &RequestCaller::agent(&inheritance.source_session_id)
        {
            return Err("invalid_argument");
        }
        Ok(Self {
            source: inheritance.source_session_id.clone(),
            goal,
            prompt: prompt.clone(),
            caller: caller.clone(),
        })
    }

    pub(in crate::server) async fn scope<F: std::future::Future>(self, create: F) -> F::Output {
        CURRENT.scope(self, create).await
    }

    fn matches(&self, inheritance: Option<&SessionCreationInheritance>) -> bool {
        inheritance.is_some_and(|input| input.delegated && input.source_session_id == self.source)
    }
}

fn current(inheritance: Option<&SessionCreationInheritance>) -> Option<DelegationGoal> {
    CURRENT
        .try_with(|input| input.matches(inheritance).then(|| input.goal.clone()))
        .ok()
        .flatten()
}

pub(in crate::server) fn prompt_blocks(
    prompt: String,
    inheritance: Option<&SessionCreationInheritance>,
) -> Vec<ContentBlock> {
    DelegationGoal::prompt_blocks(prompt, current(inheritance).as_ref())
}

pub(in crate::server) fn queue_initial(
    hub: &Hub,
    session: &str,
    prompt: Option<String>,
    caller: &RequestCaller,
    inheritance: Option<&SessionCreationInheritance>,
) -> Option<String> {
    let cmid = format!("initial:{session}");
    queue_initial_as(hub, session, prompt, cmid, caller, inheritance)
}

/// The same under another message ID.
pub(in crate::server) fn queue_initial_as(
    hub: &Hub,
    session: &str,
    prompt: Option<String>,
    cmid: String,
    caller: &RequestCaller,
    inheritance: Option<&SessionCreationInheritance>,
) -> Option<String> {
    let Some(goal) = current(inheritance) else {
        return session_maintenance::queue_initial_prompt(hub, session, prompt, cmid, caller);
    };
    queue_goal(hub, session, prompt?, cmid, caller, &goal)
}

/// Remote creation calls apply_creation_settings under its preparation hold
/// and subsequently calls the older text-only queue_initial_prompt writer.
/// Queue the exact prompt with its carrier at that existing extension point.
/// The later write uses the same cmid; Hub.requeue_prompt explicitly preserves
/// an already queued row rather than replacing its content or duplicating it.
pub(in crate::server) fn queue_remote(
    hub: &Hub,
    session: &str,
    inheritance: Option<&SessionCreationInheritance>,
) {
    let _ = CURRENT.try_with(|input| {
        if input.matches(inheritance)
            && hub.session_info(session).is_some_and(|info| {
                info.meta.provider == "codex"
                    && info
                        .meta
                        .execution_binding
                        .as_ref()
                        .is_some_and(|binding| !binding.is_colocated())
            })
        {
            queue_goal(
                hub,
                session,
                input.prompt.clone(),
                format!("execution-initial:{session}"),
                &input.caller,
                &input.goal,
            );
        }
    });
}

fn queue_goal(
    hub: &Hub,
    session: &str,
    prompt: String,
    cmid: String,
    caller: &RequestCaller,
    goal: &DelegationGoal,
) -> Option<String> {
    if prompt.trim().is_empty() {
        return None;
    }
    let block =
        serde_json::to_value(goal.initial_block(prompt.clone())).expect("goal content serializes");
    let origin = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
    hub.requeue_prompt(
        session,
        prompt,
        vec![block],
        Some(cmid.clone()),
        Some(origin.clone()),
        Some(origin),
    );
    session_maintenance::wait(hub, session, crate::core::wait_reason::WORKSPACE);
    Some(cmid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::register;

    fn input(
        brief: &str,
        goal: DelegationGoal,
    ) -> (CreationGoal, SessionCreationInheritance, RequestCaller) {
        let req: NewSessionRequest =
            serde_json::from_value(json!({"provider":"codex","initial_prompt":brief})).unwrap();
        let inheritance = SessionCreationInheritance {
            source_session_id: "planner".into(),
            delegated: true,
        };
        let caller = RequestCaller::agent("planner");
        let scoped = CreationGoal::new(goal, &req, &caller, Some(&inheritance)).unwrap();
        (scoped, inheritance, caller)
    }

    #[tokio::test]
    async fn delegation_goal_survives_both_machine_creation_paths_and_the_legacy_remote_writer() {
        let hub = Hub::new();
        register(&hub, "local", "codex", false);
        register(&hub, "remote", "codex", true);
        let goal = DelegationGoal {
            objective: "Ship only the brief".into(),
            token_budget: Some(5000),
        };
        let brief = "x".repeat(64 * 1024);
        let (local, local_inheritance, local_caller) = input(&brief, goal.clone());
        let (remote, remote_inheritance, remote_caller) = input(&brief, goal.clone());
        local
            .scope(async {
                let cmid = queue_initial(
                    &hub,
                    "local",
                    Some(brief.clone()),
                    &local_caller,
                    Some(&local_inheritance),
                )
                .unwrap();
                assert_eq!(cmid, "initial:local");
            })
            .await;
        remote
            .scope(async {
                queue_remote(&hub, "remote", Some(&remote_inheritance));
                // The real remote handler still queues the same full brief
                // after apply_creation_settings. It must keep the typed carrier.
                let cmid = session_maintenance::queue_initial_prompt(
                    &hub,
                    "remote",
                    Some(brief.clone()),
                    "execution-initial:remote".into(),
                    &remote_caller,
                )
                .unwrap();
                assert_eq!(cmid, "execution-initial:remote");
            })
            .await;
        for (session, cmid) in [
            ("local", "initial:local"),
            ("remote", "execution-initial:remote"),
        ] {
            let (queue, _) = hub.queue_and_drafts(session, |_| true).unwrap();
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].cmid.as_deref(), Some(cmid));
            assert_eq!(queue[0].text, brief);
            let mut blocks =
                client_commands::build_prompt_blocks(&queue[0].text, &queue[0].content).unwrap();
            assert_eq!(DelegationGoal::take(&mut blocks, true), Some(goal.clone()));
            assert_eq!(blocks, vec![ContentBlock::from(brief.clone())]);
        }
        assert_eq!(
            current(Some(&remote_inheritance)),
            None,
            "scope does not outlive its creation"
        );
    }

    #[tokio::test]
    async fn remote_delegation_goal_is_admitted_at_the_creation_settings_boundary() {
        let fixture = super::super::tests::fixture().await;
        fixture.add("planner", "codex", false).await;
        fixture.add("executor", "codex", true).await;
        let state = &fixture.state;
        let goal = DelegationGoal {
            objective: "finish remotely".into(),
            token_budget: Some(1000),
        };
        let (scoped, inheritance, caller) = input("remote brief", goal.clone());
        let principal = ProductPrincipal {
            user_id: crate::server::capability_exposure::test_support::OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        };
        scoped
            .scope(async {
                apply_creation_settings(
                    state,
                    &principal,
                    "executor",
                    None,
                    Default::default(),
                    Some(&inheritance),
                )
                .await
                .unwrap();
                session_maintenance::queue_initial_prompt(
                    &state.hub,
                    "executor",
                    Some("remote brief".into()),
                    "execution-initial:executor".into(),
                    &caller,
                )
                .unwrap();
            })
            .await;
        let (queue, _) = state.hub.queue_and_drafts("executor", |_| true).unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].cmid.as_deref(), Some("execution-initial:executor"));
        let mut blocks =
            client_commands::build_prompt_blocks(&queue[0].text, &queue[0].content).unwrap();
        assert_eq!(DelegationGoal::take(&mut blocks, true), Some(goal));
        assert_eq!(blocks, vec![ContentBlock::from("remote brief")]);
    }

    #[tokio::test]
    async fn concurrent_goal_creation_scopes_do_not_cross_planners() {
        let goal = |objective: &str| DelegationGoal {
            objective: objective.into(),
            token_budget: None,
        };
        let (first, first_inheritance, _) = input("first", goal("first"));
        let mut second_inheritance = SessionCreationInheritance {
            source_session_id: "other".into(),
            delegated: true,
        };
        let req: NewSessionRequest =
            serde_json::from_value(json!({"provider":"codex","initial_prompt":"second"})).unwrap();
        let second = CreationGoal::new(
            goal("second"),
            &req,
            &RequestCaller::agent("other"),
            Some(&second_inheritance),
        )
        .unwrap();
        tokio::join!(
            first.scope(async {
                tokio::task::yield_now().await;
                assert_eq!(current(Some(&first_inheritance)), Some(goal("first")));
                assert_eq!(current(Some(&second_inheritance)), None);
            }),
            second.scope(async {
                tokio::task::yield_now().await;
                assert_eq!(current(Some(&second_inheritance)), Some(goal("second")));
                assert_eq!(current(Some(&first_inheritance)), None);
            }),
        );
        second_inheritance.delegated = false;
        assert!(
            CreationGoal::new(
                goal("rejected"),
                &req,
                &RequestCaller::agent("other"),
                Some(&second_inheritance)
            )
            .is_err()
        );
    }
}
