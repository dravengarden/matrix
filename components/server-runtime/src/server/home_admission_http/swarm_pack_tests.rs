//! Swarm over its real Pack. The workers are fakes: nothing here starts a
//! session or prompts an agent.
use super::*;
use crate::actor_runtime::{EffectHandler, EffectHandlers, EffectReply, EffectRequest};
use crate::runtime_wire::SwarmLaunchPolicy;
use crate::server::capability_exposure::test_support::Fixture;
use crate::server::swarms::{self, COMPONENT, MemberAction};
use futures::future::BoxFuture;

#[derive(Clone, Default)]
struct Workers(Arc<parking_lot::Mutex<Vec<EffectRequest>>>);

impl EffectHandler for Workers {
    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            self.0.lock().push(request);
            Ok(EffectReply {
                outcome: crate::actor_ledger::EffectOutcome::Applied,
                actual_minor: 0,
                result: json!({"worker_id": "sub-1", "session_id": "worker"}),
            })
        })
    }
}

impl Workers {
    fn handlers(&self) -> EffectHandlers {
        ["start_worker", "wake_member", "stop_worker"]
            .iter()
            .fold(EffectHandlers::default(), |all, kind| {
                all.with(COMPONENT, &format!("swarm.{kind}"), self.clone())
            })
    }

    fn payload(&self, at: usize) -> Option<Value> {
        self.0.lock().get(at).map(|request| request.payload.clone())
    }
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..500 {
        if done().await {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

async fn member(state: &crate::server::AppState) -> Value {
    let status = swarms::swarm_status(state, "lead").await.unwrap();
    status.members.last().cloned().unwrap_or_default()
}

/// How many open swarms hold the coordinator's session.
async fn held(state: &crate::server::AppState) -> usize {
    let work = state.store.as_ref().unwrap().session_work("lead").await;
    let work = work.unwrap();
    assert!(work.iter().all(|row| {
        row.work_kind == "swarm" && row.blocks_trash && row.blocks_purge && row.pins_restore
    }));
    work.len()
}

async fn fixture() -> Fixture {
    let fixture = Fixture::new(Arc::new(crate::server::peer_notices::tests::UnusedAgentApi)).await;
    fixture.add("lead", "antigravity", true).await;
    fixture.add("worker", "antigravity", true).await;
    fixture
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swarm_adds_posts_claims_finishes_and_survives_a_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut pack: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/actor-sdk-v1/swarm/swarm.pack.json"
    ))?;
    assert_eq!(pack["component_id"], COMPONENT);
    pack["host_id"] = json!("home");
    let mut cfg: Value = serde_json::from_slice(&settings(tmp.path(), &[&pack]))?;
    cfg["pack_runtime"]["component_id"] = json!(COMPONENT);
    let bytes = serde_json::to_vec(&cfg)?;

    let opened = start(&bytes).await?;
    http(&opened, DEPLOY, request(&pack, None), StatusCode::OK).await;
    let first = fixture().await;
    let state = &first.state;
    assert_eq!(
        swarms::swarm_status(state, "lead").await.unwrap_err().code,
        "swarm_unavailable"
    );
    swarms::install(state, &opened.service).await;
    let workers = Workers::default();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    opened
        .service
        .start_actors(workers.handlers(), stopped)
        .await;

    let lead = state.hub.session_info("lead").unwrap().meta;
    let add = |name: &str| {
        serde_json::from_value(json!({"name": name, "brief": "Inspect", "tasks": ["Look"]}))
    };
    let added = swarms::add_members(state, "lead", lead.clone(), "add", add("alpha")?);
    let added = added.await.unwrap();
    let again = swarms::add_members(state, "lead", lead, "add", add("alpha")?);
    let again = again.await.unwrap();
    assert_eq!(again["replayed"], true);
    assert_eq!(again["members"][0]["name"], "alpha-1");
    until("the worker", async || {
        member(state).await["session_id"] == "worker"
    })
    .await;
    let started = workers.payload(0).unwrap();
    assert_eq!(started["kind"], "swarm.start_worker");
    assert_eq!(started["write"], false, "inherit is read-only");

    // The workers are fakes without rows, so only the open swarm holds it, once.
    assert_eq!(held(state).await, 1);

    let status = swarms::swarm_status(state, "lead").await.unwrap();
    let policy = SwarmLaunchPolicy {
        swarm_id: status.swarm.unwrap()["swarm_id"].as_str().unwrap().into(),
        coordinator_session_id: "lead".into(),
        member_id: added["members"][0]["member_id"].as_str().unwrap().into(),
        member_name: "alpha-1".into(),
        depth: 1,
        enable_write_tools: false,
        enable_mcp_tools: false,
    };
    state.hub.set_swarm_identity("worker", policy);

    let post = |body: &str| serde_json::from_value(json!({"body": body}));
    let posted = swarms::swarm_post(state, "lead", Some("post"), false, post("@alpha-1 go")?);
    assert_eq!(posted.await.unwrap()["message"]["seq"], 1);
    until("the wake", async || workers.payload(1).is_some()).await;
    let wake = workers.payload(1).unwrap();
    assert!(wake["text"].as_str().unwrap().contains("@alpha-1 go"));

    let read = swarms::swarm_read(state, "worker", Some("read"), Default::default()).await;
    assert_eq!(read.unwrap()["messages"][0]["body"], "@alpha-1 go");
    let claimed = swarms::swarm_claim(state, "worker", "claim", None).await;
    let task = claimed.unwrap()["task"]["task_id"].clone();
    let task = task.as_str().unwrap();
    let theft = swarms::swarm_complete_task(state, "lead", "steal", task, "").await;
    assert_eq!(theft.unwrap_err().code, "task_not_claimed_by_caller");
    let done = swarms::swarm_complete_task(state, "worker", "done", task, "Found it").await;
    assert_eq!(done.unwrap()["task"]["status"], "completed");
    let refused = swarms::close_swarm(state, "worker", None).await;
    assert_eq!(refused.unwrap_err().code, "permission_denied");
    stop.send_replace(true);
    opened.shutdown().await?;
    drop(opened);

    // The swarm outlives the Controller. This time the real effects run, and
    // the subagent path refuses a coordinator without a worktree of its own.
    let opened = start(&bytes).await?;
    let second = fixture().await;
    let state = &second.state;
    // Its main Store lacks the lease of the open swarm and has an old one.
    let store = state.store.as_ref().unwrap();
    assert!(store.take_work_lease("worker", "swarm", "gone").await?);
    assert_eq!(held(state).await, 0);
    let effects = swarms::install(state, &opened.service).await;
    assert_eq!(held(state).await, 1);
    assert!(store.session_work("worker").await?.is_empty());
    let (stop, stopped) = tokio::sync::watch::channel(false);
    opened.service.start_actors(effects, stopped).await;
    let status = swarms::swarm_status(state, "lead").await.unwrap();
    assert_eq!(status.tasks[0]["result_summary"], "Found it");
    let lead = state.hub.session_info("lead").unwrap().meta;
    let added = swarms::add_members(state, "lead", lead.clone(), "beta", add("beta")?).await;
    added.unwrap();
    assert_eq!(held(state).await, 1, "no second swarm opened");
    until("the refusal", async || {
        member(state).await["state"] == "failed"
    })
    .await;
    assert!(member(state).await["last_error"].is_string());
    let killed = swarms::change_member(state, "lead", None, "alpha-1", MemberAction::Kill).await;
    killed.unwrap();
    let closed = swarms::close_swarm(state, "lead", Some("close")).await;
    assert_eq!(closed.unwrap()["swarm"]["state"], "closed");
    assert_eq!(held(state).await, 0);

    // A new swarm holds it again, but none opens in a trashed session.
    let trashed = "UPDATE sessions SET trashed_at_ms = 1 WHERE id = 'lead'";
    store.execute_for_test(trashed).await?;
    let opened_late = swarms::add_members(state, "lead", lead.clone(), "late", add("late")?).await;
    assert_eq!(opened_late.unwrap_err().code, "session_not_found");
    let status = swarms::swarm_status(state, "lead").await.unwrap();
    assert_eq!(status.swarm.unwrap()["state"], "closed");
    let back = "UPDATE sessions SET trashed_at_ms = NULL WHERE id = 'lead'";
    store.execute_for_test(back).await?;
    swarms::add_members(state, "lead", lead, "next", add("next")?)
        .await
        .unwrap();
    assert_eq!(held(state).await, 1);
    stop.send_replace(true);
    opened.shutdown().await
}
