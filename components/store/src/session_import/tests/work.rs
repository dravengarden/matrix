//! A session with work that the Hub keeps elsewhere does not move: calls,
//! watches, workflows, agents of its own, commands, and what they still have to
//! tell it.
use super::*;
use crate::store::session_export::Rows;
use crate::store::session_work::tests::{
    approval, bg_notice, call, command, member, subagent, swarm, swarm_notice, watch,
};

const OTHER: &str = "other";

/// Every column that names a session with open work. If one goes from here, a
/// session with such work moves, and its actor knows nothing of the work.
const WORK: &[(&str, &str)] = &[
    ("background_command_notices", "parent_session_id"),
    ("background_commands", "session_id"),
    ("managed_agent_calls", "child_session_id"),
    ("managed_agent_calls", "parent_session_id"),
    ("managed_call_approvals", "parent_session_id"),
    ("managed_call_notices", "parent_session_id"),
    ("peer_notices", "parent_session_id"),
    ("peer_watches", "sender"),
    ("peer_watches", "target"),
    ("session_work_leases", "session_id"),
    ("subagent_notices", "parent_session_id"),
    ("subagent_sessions", "child_session_id"),
    ("subagent_sessions", "parent_session_id"),
    ("swarm_members", "session_id"),
    ("swarm_notices", "parent_session_id"),
    ("swarms", "coordinator_session_id"),
    ("workflow_agents", "parent_session_id"),
    ("workflow_agents", "session_id"),
    ("workflow_notices", "parent_session_id"),
    ("workflows", "parent_session_id"),
];

async fn main() -> Main {
    let main = Main::new().await;
    main.store.insert_session(&session(OTHER)).await.unwrap();
    main
}

fn workflow(parent: &str, state: &str, cleanup: &str) -> String {
    format!(
        "INSERT INTO workflows(workflow_id,run_incarnation,parent_session_id,owner_user_id,
             runtime_machine_id,target_machine_id,operation_id,args_hash,description,cwd,state,
             cleanup_state,deadline_ms,created_at_ms,updated_at_ms)
         VALUES('w','i','{parent}','o','host-a','host-a','op','h','d','/tmp','{state}',
             '{cleanup}',2,1,1);"
    )
}

fn workflow_agent(parent: &str, session: &str, state: &str, cleanup: &str) -> String {
    format!(
        "INSERT INTO workflow_agents(agent_id,workflow_id,parent_session_id,session_id,
             owner_user_id,runtime_machine_id,target_machine_id,create_rpc_id,type_name,
             workspace_mode,workspace_path,model,state,cleanup_state,created_at_ms,updated_at_ms)
         VALUES('a','w','{parent}','{session}','o','host-a','host-a','r','t','share','/tmp','m',
             '{state}','{cleanup}',1,1);"
    )
}

/// A notice of work that has ended, with the columns that all notices have.
fn notice(table: &str, state: &str) -> String {
    let (columns, values) = match table {
        "managed_call_notices" => ("call_id", "'c'"),
        "subagent_notices" => (
            "subagent_id,turn_seq,clear_generation,notice_text",
            "'s',1,0,'t'",
        ),
        "workflow_notices" => ("workflow_id,notice_text", "'w','t'"),
        "peer_notices" => ("notice_kind,notice_text", "'single','t'"),
        "approval_notices" => ("approval_id,outcome,notice_text", "'p','declined','t'"),
        other => panic!("{other}"),
    };
    format!(
        "INSERT INTO {table}(completion_id,parent_session_id,state,created_at_ms,updated_at_ms,
             {columns}) VALUES('n','{S}','{state}',1,1,{values});"
    )
}

const TURN: &str = "INSERT INTO subagent_turns(subagent_id,turn_seq,operation_id,args_hash,
     prompt_preview,state,created_at_ms) VALUES('s',1,'o','h','p','completed',1);";

/// Work that has ended, whose notice has the state `told`.
fn ended(told: &str) -> Vec<(&'static str, String)> {
    let gone = |change: String, rest: &str| format!("{change};{rest}");
    vec![
        (
            "managed_call_notice",
            gone(
                call("c", S, OTHER, "completed"),
                &notice("managed_call_notices", told),
            ),
        ),
        (
            "background_command_notice",
            gone(
                command("c", S, "completed", "confirmed"),
                &bg_notice("n", "c", S, told, None),
            ),
        ),
        (
            "subagent_notice",
            gone(
                subagent("s", S, OTHER, "killed", "confirmed"),
                &format!("{TURN}{}", notice("subagent_notices", told)),
            ),
        ),
        (
            "swarm_notice",
            gone(
                swarm("w", OTHER, "closed"),
                &swarm_notice("n", "w", S, told),
            ),
        ),
        (
            "workflow_notice",
            workflow(S, "completed", "confirmed") + &notice("workflow_notices", told),
        ),
        ("peer_notice", notice("peer_notices", told)),
    ]
}

#[tokio::test]
async fn each_kind_of_open_work_refuses_by_its_name() {
    let mut cases = vec![
        ("managed_call", call("c", S, OTHER, "running")),
        ("managed_call", call("c", OTHER, S, "running")),
        ("peer_watch", watch(S, OTHER, None)),
        ("peer_watch", watch(OTHER, S, None)),
        // It has ended, and nobody has told the sender yet. Then the row goes.
        ("peer_watch", watch(S, OTHER, Some("completed"))),
        ("workflow", workflow(S, "running", "unconfirmed")),
        // It has ended, and its processes may still be there.
        ("workflow", workflow(S, "completed", "unconfirmed")),
        (
            "workflow",
            workflow(OTHER, "running", "unconfirmed")
                + &workflow_agent(S, OTHER, "running", "unconfirmed"),
        ),
        (
            "workflow",
            workflow(OTHER, "running", "unconfirmed")
                + &workflow_agent(OTHER, S, "running", "unconfirmed"),
        ),
        (
            "subagent",
            subagent("s", S, OTHER, "running", "unconfirmed"),
        ),
        (
            "subagent",
            subagent("s", OTHER, S, "running", "unconfirmed"),
        ),
        ("swarm", swarm("w", S, "active")),
        (
            "swarm",
            format!(
                "{};{}",
                swarm("w", OTHER, "active"),
                member("m", "w", S, "working", "unconfirmed")
            ),
        ),
        (
            "background_command",
            command("c", S, "running", "unconfirmed"),
        ),
        ("pending_approval", approval("p", S, "waiting", "")),
    ];
    cases.extend(ended("enqueued"));
    for (kind, change) in cases {
        let main = main().await;
        main.sql(&change).await;
        let found = refusals(&main.read().await);
        assert_eq!(found, [Refusal::Work(kind.to_owned())], "{change}");
    }
    // The view does not know of these.
    let decided = approval("p", S, "decided", "decided");
    for (state, wanted) in [("enqueued", &["notice"][..]), ("consumed", &[])] {
        let main = main().await;
        let change = format!("{decided};{}", notice("approval_notices", state));
        main.sql(&change).await;
        assert_eq!(main.refused().await, wanted, "{state}");
    }
}

/// Finished work is a record that stays in the main Store.
#[tokio::test]
async fn finished_work_keeps_no_session() {
    let mut cases = ended("consumed");
    cases.push((
        "workflow_agent",
        workflow(OTHER, "completed", "confirmed")
            + &workflow_agent(OTHER, S, "killed", "confirmed"),
    ));
    for (kind, change) in cases {
        let main = main().await;
        main.sql(&change).await;
        assert_eq!(main.refused().await, Vec::<&str>::new(), "{kind}");
    }
}

#[test]
fn no_table_with_open_work_leaves_the_list_unseen() {
    let mut listed: Vec<_> = TABLES
        .iter()
        .filter(|(_, _, rows)| *rows == Rows::Work)
        .map(|(table, column, _)| (*table, *column))
        .collect();
    listed.sort_unstable();
    assert_eq!(listed, WORK);
}
