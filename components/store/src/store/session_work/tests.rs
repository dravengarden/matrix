use super::*;
use crate::store::fixtures::session;
use std::collections::{BTreeSet, HashSet};

async fn open(url: &str) -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    (store, dir)
}

fn postgres_url() -> String {
    std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()
}

async fn sessions(store: &Store, ids: &[&str]) {
    for id in ids {
        store.insert_session(&session(id)).await.unwrap();
    }
}

async fn exec(store: &Store, statements: &[String]) {
    for statement in statements {
        store
            .execute_for_test(statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error:#}"));
    }
}

pub(crate) fn call(id: &str, parent: &str, child: &str, state: &str) -> String {
    format!(
        "INSERT INTO managed_agent_calls (call_id, parent_session_id, request_id, request_document, \
         child_session_id, state, revision, document, document_sha256) \
         VALUES ('{id}', '{parent}', 'req-{id}', '{{}}', '{child}', '{state}', 1, '{{}}', 'sha')"
    )
}

pub(crate) fn command(id: &str, session: &str, state: &str, cleanup: &str) -> String {
    format!(
        "INSERT INTO background_commands (command_id, session_id, owner_user_id, provider_account_id, \
         target_machine_id, operation_id, args_hash, clear_generation, command_preview, cwd, state, \
         cleanup_state, created_at_ms, deadline_ms, updated_at_ms) \
         VALUES ('{id}', '{session}', 'o', 'a', 'hawk', 'op-{id}', 'h', 0, 'ls', '/tmp', '{state}', \
         '{cleanup}', 1, 2, 1)"
    )
}

pub(crate) fn subagent(id: &str, parent: &str, child: &str, state: &str, cleanup: &str) -> String {
    format!(
        "INSERT INTO subagent_sessions (subagent_id, parent_session_id, child_session_id, operation_id, \
         args_hash, owner_user_id, provider_account_id, runtime_machine_id, target_machine_id, \
         type_name, role, workspace_mode, state, cleanup_state, created_at_ms, updated_at_ms) \
         VALUES ('{id}', '{parent}', '{child}', 'op-{id}', 'h', 'o', 'a', 'hawk', 'hawk', 't', 'r', \
         'share', '{state}', '{cleanup}', 1, 1)"
    )
}

pub(crate) fn watch(sender: &str, target: &str, terminal: Option<&str>) -> String {
    let terminal = terminal.map_or("NULL".to_owned(), |value| format!("'{value}'"));
    format!(
        "INSERT INTO peer_watches (sender, target, prompt, kind, started_at_ms, generation, \
         sender_created_at_ms, target_created_at_ms, terminal) \
         VALUES ('{sender}', '{target}', 'p', 'submit', 1, 'g', 1, 1, {terminal})"
    )
}

pub(crate) fn approval(id: &str, parent: &str, state: &str, extra: &str) -> String {
    let (decision, deferred, dispatch) = match extra {
        "deferred_pending" => ("'once'", "'{}'", "'pending'"),
        "decided" => ("'once'", "NULL", "NULL"),
        _ => ("NULL", "NULL", "NULL"),
    };
    format!(
        "INSERT INTO managed_call_approvals (approval_id, parent_session_id, request_id, scope_kind, \
         scope_value, request_fingerprint, agent, state, decision, deferred_call_json, \
         deferred_dispatch_state, expires_at_ms, created_at_ms, updated_at_ms) \
         VALUES ('{id}', '{parent}', 'req-{id}', 'policy', 'codex', 'fp', 'codex', '{state}', \
         {decision}, {deferred}, {dispatch}, 4000000000000, 1, 1)"
    )
}

pub(crate) fn bg_notice(
    id: &str,
    command: &str,
    parent: &str,
    state: &str,
    reason: Option<&str>,
) -> String {
    let reason = reason.map_or("NULL".to_owned(), |value| format!("'{value}'"));
    format!(
        "INSERT INTO background_command_notices (completion_id, command_id, parent_session_id, \
         clear_generation, state, reason, notice_text, created_at_ms, updated_at_ms) \
         VALUES ('bg-command-notice:{id}', '{command}', '{parent}', 0, '{state}', {reason}, 'done', 1, 1)"
    )
}

pub(crate) fn swarm(id: &str, coordinator: &str, state: &str) -> String {
    format!(
        "INSERT INTO swarms (swarm_id, coordinator_session_id, owner_user_id, provider_account_id, \
         runtime_machine_id, target_machine_id, state, last_activity_at_ms, created_at_ms, updated_at_ms) \
         VALUES ('{id}', '{coordinator}', 'o', 'a', 'hawk', 'hawk', '{state}', 1, 1, 1)"
    )
}

pub(crate) fn member(id: &str, swarm: &str, session: &str, state: &str, cleanup: &str) -> String {
    format!(
        "INSERT INTO swarm_members (member_id, swarm_id, name, session_id, owner_user_id, \
         provider_account_id, runtime_machine_id, target_machine_id, operation_id, args_hash, \
         spawned_by_id, spawned_by_name, depth, workspace_mode, state, cleanup_state, \
         created_at_ms, updated_at_ms) \
         VALUES ('{id}', '{swarm}', '{id}', '{session}', 'o', 'a', 'hawk', 'hawk', 'op-{id}', 'h', \
         'coordinator', 'coordinator', 1, 'share', '{state}', '{cleanup}', 1, 1)"
    )
}

pub(crate) fn swarm_notice(id: &str, swarm: &str, recipient: &str, state: &str) -> String {
    format!(
        "INSERT INTO swarm_notices (completion_id, swarm_id, parent_session_id, target_participant_id, \
         target_seq, clear_generation, state, notice_text, created_at_ms, updated_at_ms) \
         VALUES ('swarm-notice:{id}', '{swarm}', '{recipient}', 'p-{id}', 1, 0, '{state}', 'wake', 1, 1)"
    )
}

type Expected<'a> = (&'a str, &'a str, &'a str, &'a str, bool, bool, bool);

async fn assert_work(store: &Store, session_id: &str, expected: &[Expected<'_>]) {
    let actual: BTreeSet<_> = store
        .session_work(session_id)
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.work_kind,
                row.work_id,
                row.role,
                row.stage,
                row.blocks_trash,
                row.blocks_purge,
                row.pins_restore,
            )
        })
        .collect();
    let expected: BTreeSet<_> = expected
        .iter()
        .map(|(kind, id, role, stage, trash, purge, pins)| {
            (
                (*kind).to_owned(),
                (*id).to_owned(),
                (*role).to_owned(),
                (*stage).to_owned(),
                *trash,
                *purge,
                *pins,
            )
        })
        .collect();
    assert_eq!(actual, expected, "session_work rows for {session_id}");
}

#[allow(clippy::too_many_lines)] // One ledger walk-through per backend.
async fn view_contract(url: &str) {
    let (store, _dir) = open(url).await;
    sessions(
        &store,
        &["parent", "child", "target", "crashed", "idle-child", "gone"],
    )
    .await;
    exec(
        &store,
        &[
            call("call-live", "parent", "child", "running"),
            call("call-done", "parent", "target", "completed"),
            command("cmd-live", "parent", "running", "pending"),
            command("cmd-cleanup", "parent", "completed", "unconfirmed"),
            command("cmd-done", "parent", "completed", "confirmed"),
            subagent("sub-idle", "parent", "idle-child", "idle", "unconfirmed"),
            watch("parent", "target", None),
            watch("parent", "crashed", None),
            "UPDATE sessions SET status = 'crashed' WHERE id = 'crashed'".to_owned(),
            approval("apr-wait", "parent", "waiting", ""),
            approval("apr-deferred", "parent", "decided", "deferred_pending"),
            approval("apr-decided", "parent", "decided", "decided"),
            "INSERT INTO scheduled_wakeups (session_id, fire_at_ms, prompt) VALUES ('target', 5, 'w')"
                .to_owned(),
            bg_notice("live", "cmd-done", "parent", "enqueued", None),
            bg_notice("fenced", "cmd-cleanup", "parent", "unknown", Some("dispatch_unconfirmed")),
            command("cmd-gone", "gone", "completed", "confirmed"),
            bg_notice("gone", "cmd-gone", "gone", "enqueued", None),
        ],
    )
    .await;
    store.delete_session("gone").await.unwrap();
    assert_work(
        &store,
        "parent",
        &[
            (
                "managed_call",
                "call-live",
                "owner",
                "active",
                true,
                true,
                true,
            ),
            (
                "background_command",
                "cmd-live",
                "owner",
                "active",
                true,
                true,
                true,
            ),
            (
                "background_command",
                "cmd-cleanup",
                "owner",
                "cleanup",
                false,
                true,
                true,
            ),
            (
                "subagent", "sub-idle", "owner", "cleanup", false, true, true,
            ),
            (
                "peer_watch",
                "parent|target|p|g",
                "owner",
                "active",
                true,
                true,
                true,
            ),
            (
                "peer_watch",
                "parent|crashed|p|g",
                "owner",
                "active",
                true,
                true,
                true,
            ),
            (
                "pending_approval",
                "apr-wait",
                "owner",
                "active",
                true,
                true,
                true,
            ),
            (
                "pending_approval",
                "apr-deferred",
                "owner",
                "pre_admission",
                true,
                true,
                true,
            ),
            (
                "background_command_notice",
                "bg-command-notice:live",
                "owner",
                "notice",
                true,
                false,
                true,
            ),
            (
                "background_command_notice",
                "bg-command-notice:fenced",
                "owner",
                "notice",
                false,
                false,
                true,
            ),
        ],
    )
    .await;
    assert_work(
        &store,
        "child",
        &[(
            "managed_call",
            "call-live",
            "participant",
            "active",
            true,
            true,
            true,
        )],
    )
    .await;
    assert_work(
        &store,
        "idle-child",
        &[(
            "subagent",
            "sub-idle",
            "participant",
            "cleanup",
            true,
            true,
            true,
        )],
    )
    .await;
    assert_work(
        &store,
        "target",
        &[
            (
                "peer_watch",
                "parent|target|p|g",
                "participant",
                "active",
                true,
                true,
                true,
            ),
            (
                "scheduled_wakeup",
                "target",
                "owner",
                "active",
                true,
                true,
                true,
            ),
        ],
    )
    .await;
    assert_work(
        &store,
        "crashed",
        &[(
            "peer_watch",
            "parent|crashed|p|g",
            "participant",
            "active",
            false,
            true,
            true,
        )],
    )
    .await;
    // A soft-deleted recipient's own notice neither vetoes purge nor pins.
    assert_work(
        &store,
        "gone",
        &[(
            "background_command_notice",
            "bg-command-notice:gone",
            "owner",
            "notice",
            true,
            false,
            false,
        )],
    )
    .await;
    assert!(store.session_work_blocks_trash("parent").await.unwrap());
    assert!(!store.session_work_blocks_trash("crashed").await.unwrap());

    // Trash consumes the identical predicate: an idle subagent owner with no
    // other work moves, a session holding a live peer watch does not.
    assert_eq!(
        store
            .trash_idle_sessions_with_cascade(&["crashed".into()], &[], &[], 10, None, &[])
            .await
            .unwrap(),
        crate::store::TrashIdleResult::Moved
    );
    assert_eq!(
        store
            .trash_idle_sessions_with_cascade(&["target".into()], &[], &[], 10, None, &[])
            .await
            .unwrap(),
        crate::store::TrashIdleResult::SessionRefused("target".into())
    );
    // The soft-deleted recipient purges with its own enqueued notice.
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
}

#[tokio::test]
async fn view_matches_per_kind_trash_and_purge_rules() {
    view_contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_view_matches_per_kind_trash_and_purge_rules() {
    view_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
}

async fn closed_swarm_contract(url: &str) {
    let (store, _dir) = open(url).await;
    sessions(&store, &["coord", "member", "gone-member"]).await;
    exec(
        &store,
        &[
            swarm("sw-1", "coord", "closed"),
            member("m-1", "sw-1", "member", "killed", "confirmed"),
            member("m-2", "sw-1", "gone-member", "killed", "confirmed"),
            swarm_notice("live", "sw-1", "member", "enqueued"),
            swarm_notice("dead", "sw-1", "gone-member", "enqueued"),
        ],
    )
    .await;
    store.delete_session("gone-member").await.unwrap();
    store.delete_session("coord").await.unwrap();
    assert_work(
        &store,
        "coord",
        &[("swarm", "sw-1", "owner", "notice", false, true, true)],
    )
    .await;
    // The live member's unsettled wakeup keeps the coordinator (and with it
    // `swarms → swarm_notices`) from cascading away. The deleted member's
    // own notice never blocks its purge.
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    assert!(store.session_work("gone-member").await.unwrap().is_empty());
    assert_work(
        &store,
        "coord",
        &[("swarm", "sw-1", "owner", "notice", false, true, true)],
    )
    .await;
    exec(
        &store,
        &[
            "UPDATE swarm_notices SET state = 'consumed' WHERE completion_id = 'swarm-notice:live'"
                .to_owned(),
        ],
    )
    .await;
    assert_work(&store, "coord", &[]).await;
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
}

#[tokio::test]
async fn closed_swarm_coordinator_purge_waits_for_live_member_notice() {
    closed_swarm_contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_closed_swarm_coordinator_purge_waits_for_live_member_notice() {
    closed_swarm_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
}

async fn restore_pins_contract(url: &str) {
    let (store, _dir) = open(url).await;
    let ids = [
        "owner",
        "participant",
        "waiting",
        "elapsed",
        "noticed",
        "idle",
    ];
    sessions(&store, &ids).await;
    exec(
        &store,
        &[
            call("c", "owner", "participant", "queued"),
            approval("apr-live", "waiting", "waiting", ""),
            approval("apr-old", "elapsed", "waiting", ""),
            "UPDATE managed_call_approvals SET expires_at_ms = 5 WHERE approval_id = 'apr-old'"
                .to_owned(),
            command("cmd", "noticed", "completed", "confirmed"),
            bg_notice(
                "n",
                "cmd",
                "noticed",
                "unknown",
                Some("dispatch_unconfirmed"),
            ),
        ],
    )
    .await;
    let pins = store.load_restore_recovery_pins().await.unwrap();
    let mut from_view = HashSet::new();
    for id in ids {
        if store
            .session_work(id)
            .await
            .unwrap()
            .iter()
            .any(|row| row.pins_restore)
        {
            from_view.insert(id.to_owned());
        }
    }
    assert_eq!(pins, from_view);
    let expected: HashSet<String> = ["owner", "participant", "waiting", "noticed"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(pins, expected);
    // Restore expired the elapsed approval under the canonical lock order.
    let old = store
        .managed_call_approval("elapsed", "apr-old")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old.state, crate::store::ApprovalState::Expired);
    assert_eq!(store.approval_prompt_revision("elapsed").await.unwrap(), 1);
}

#[tokio::test]
async fn restore_pins_match_session_work_view() {
    restore_pins_contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_restore_pins_match_session_work_view() {
    restore_pins_contract(&postgres_url()).await;
}

async fn leases_contract(url: &str) {
    let (store, _dir) = open(url).await;
    sessions(&store, &["open", "trashed"]).await;
    let trash = "UPDATE sessions SET trashed_at_ms = 1 WHERE id = 'trashed'";
    exec(&store, &[trash.to_owned()]).await;
    let take = async |id: &str| store.take_work_lease(id, "automation_run", "r").await;
    for _ in 0..2 {
        assert!(take("open").await.unwrap());
    }
    assert!(!take("trashed").await.unwrap());
    assert!(!take("missing").await.unwrap());
    let row = ("automation_run", "r", "owner", "active", true, true, true);
    assert_work(&store, "open", &[row]).await;
    assert_work(&store, "trashed", &[]).await;

    // What did start holds a session in the Trash as well.
    let work = ["trashed", "missing"].map(|id| (id.to_owned(), "r".to_owned()));
    store
        .reset_work_leases("automation_run", &work)
        .await
        .unwrap();
    assert_work(&store, "open", &[]).await;
    assert_work(&store, "trashed", &[row]).await;
    store
        .end_work_lease("trashed", "automation_run", "r")
        .await
        .unwrap();
    assert_work(&store, "trashed", &[]).await;
}

#[tokio::test]
async fn work_recorded_elsewhere_holds_its_session() {
    leases_contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_work_recorded_elsewhere_holds_its_session() {
    leases_contract(&postgres_url()).await;
}
