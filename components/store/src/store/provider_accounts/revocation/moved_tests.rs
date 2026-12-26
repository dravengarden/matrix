//! The agents of a session that is with an actor are in the ledger. A revocation takes
//! them from there, and is not over as long as they are unknown.
use std::path::Path;

use super::{
    super::{
        Change, Mutation, MutationResult,
        portable::{PortableCall, Use},
    },
    Plan, retired_revocation_fixture,
    stops::Evidence,
};
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    provider_account::{ProviderAccountId, WorkerExitObservation, WorkerExitRequest},
    session_agent_key::SessionAgentKey,
    session_binding,
    session_details::{Details, rows},
    session_rows::{SessionTables, Tx},
    store::{
        Store, fixtures,
        session_agents::advance::{AgentRef, ExitProof, Target},
    },
};

const OWNER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// The session that names the account.
const NAMED: &str = "retired";
/// Its row names no account, but an agent that has ended had this one.
const OTHER: &str = "other";
const MACHINE: &str = "mach-a";
const KEY: &str = "ssh-ed25519 dGVzdA==";
/// The public key of the X25519 base point.
const SEAL: &str = "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const MARK: &str = r#"{"state":"moved","generation":1}"#;

async fn main_store() -> (tempfile::TempDir, Store, ProviderAccountId) {
    main_store_at("sqlite::memory:").await
}

async fn main_store_at(url: &str) -> (tempfile::TempDir, Store, ProviderAccountId) {
    let (dir, store, account) = retired_revocation_fixture(url, false, false).await;
    let token = store.create_machine_enrollment(MACHINE, "A", 60).await;
    let token = token.unwrap();
    let enrolled = store.consume_machine_enrollment(&token, KEY, SEAL);
    enrolled.await.unwrap();
    let mut other = fixtures::session(OTHER);
    other.owner_user_id = Some(OWNER.to_owned());
    store.insert_session(&other).await.unwrap();
    let place = format!("UPDATE sessions SET machine_id='{MACHINE}'");
    store.execute_for_test(&place).await.unwrap();
    (dir, store, account)
}

/// Its tables are not in a release yet.
fn ledger(dir: &Path, tables: bool) -> Ledger {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut home = HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap();
    home.install_core::<SessionTables>().unwrap();
    if tables {
        let step = |tx: &Tx<'_>| {
            tx.execute_batch(rows::STEP)?;
            Ok(tx.execute_batch(session_binding::rows::STEP)?)
        };
        home.core::<SessionTables, _>(step).unwrap();
    }
    Ledger::start(home)
}

async fn details(store: &Store, session: &str) -> Details {
    store.session_details(session).await.unwrap().unwrap()
}

/// An agent of the actor. The active one has the account of the session.
fn add_agent(details: &mut Details, number: i64, retired: Option<&ProviderAccountId>) {
    let agents = &mut details.rows[0];
    if retired.is_none() {
        agents.clear();
    }
    let mut agent = serde_json::json!({"agent_no": number, "state": "active",
        "exit_evidence": null});
    if let Some(account) = retired {
        let exit = r#"{"tree_exited":true,"stops_settled":true,"admission_released":true}"#;
        agent = serde_json::json!({"agent_no": number, "state": "retired",
            "provider": "claude-code", "provider_account_id": account.as_str(),
            "exit_evidence": exit});
    }
    agents.push(agent.as_object().unwrap().clone());
}

/// Like a move whose last commit is `place`.
async fn give(store: &Store, ledger: &Ledger, session: &str, place: &str, details: &Details) {
    let staged = rows::Staged::new(ledger.cas(), details).unwrap();
    let (id, place) = (session.to_owned(), place.to_owned());
    let write = move |home: &mut HomeWriter| {
        home.core::<SessionTables, _>(|tx| {
            rows::put(tx, &id, staged)?;
            tx.execute("INSERT INTO core_session_owners VALUES(?,'actor',1)", [&id])?;
            tx.execute(
                "INSERT INTO core_session_parts VALUES(?,?,1)",
                [&id, &place],
            )?;
            Ok(())
        })
    };
    let class = crate::actor_ledger::WriteClass::Control;
    ledger.write_async(class, write).await.unwrap();
    mark(store, session).await;
}

async fn mark(store: &Store, session: &str) {
    // With the triggers that a move puts in place.
    store.fence_session_for_test(session).await.unwrap();
    let mark =
        format!("UPDATE settings SET value='{MARK}' WHERE key='session_ledger:session:{session}'");
    store.execute_for_test(&mark).await.unwrap();
}

async fn revoke(store: &Store, account: &ProviderAccountId) -> anyhow::Result<Plan> {
    let mutation = Mutation {
        expected_revision: 1,
        change: Change::BeginRevocation {
            id: account.clone(),
        },
    };
    let done = store.mutate_provider_accounts(OWNER, "revoke", &mutation);
    match done.await? {
        MutationResult::Applied(receipt) => Ok(receipt.revocation.unwrap()),
        other => anyhow::bail!("{other:?}"),
    }
}

/// The sessions with unknown agents. The release before can read the plan as well: it has
/// none but its own fields.
fn unknown(plan: &Plan) -> Vec<&str> {
    let value = serde_json::to_value(plan).unwrap();
    let mut fields = value.as_object().unwrap().keys();
    let old = [
        "logins",
        "grants",
        "sessions",
        "browsers",
        "portable_credentials",
    ];
    assert!(fields.all(|field| old.contains(&field.as_str())), "{value}");
    plan.agents_unknown().collect()
}

fn plan(plan: &Plan) -> Vec<(&str, Vec<u32>)> {
    let targets = plan.sessions.iter().filter(|one| !one.is_unknown());
    targets
        .map(|one| {
            assert_eq!(one.machine_id.as_deref(), Some(MACHINE));
            (one.session_id.as_str(), one.agent_nos.clone())
        })
        .collect()
}

#[tokio::test]
async fn an_agent_that_only_the_ledger_knows_is_in_the_plan_and_is_stopped() {
    for place in ["actor", "leaving"] {
        let (dir, store, account) = main_store().await;
        let ledger = ledger(dir.path(), true);
        store.connect_moved_agents(&ledger);
        // The main Store has agent 1 of this session, and nothing of the account in the
        // other one.
        let mut named = details(&store, NAMED).await;
        add_agent(&mut named, 2, None);
        add_agent(&mut named, 1, Some(&account));
        give(&store, &ledger, NAMED, place, &named).await;
        let mut other = details(&store, OTHER).await;
        add_agent(&mut other, 3, None);
        add_agent(&mut other, 2, Some(&account));
        give(&store, &ledger, OTHER, place, &other).await;

        let begun = revoke(&store, &account).await.unwrap();
        assert_eq!(plan(&begun), [(OTHER, vec![2]), (NAMED, vec![1, 2])]);
        for (session, number) in [(NAMED, 1), (OTHER, 2)] {
            let key = SessionAgentKey::new(session, number);
            let stop = store.provider_account_agent_stop(OWNER, "revoke", &key);
            assert!(stop.await.unwrap().unwrap().retired(), "{session}");
        }
        let key = store.current_revocation_agent_key(&begun.sessions[1], &account);
        assert_eq!(key.await.unwrap(), SessionAgentKey::new(NAMED, 2));

        let evidence = Evidence {
            account_id: account.clone(),
            session_id: NAMED.into(),
            machine_id: MACHINE.into(),
            recipient_fingerprint: crate::digest::hex_sha256(SEAL.as_bytes()),
            tree_exit: None,
        };
        let stop = |number| {
            let key = SessionAgentKey::new(NAMED, number);
            let (store, evidence) = (&store, &evidence);
            async move {
                let sent = store
                    .dispatch_provider_account_agent_stop(
                        OWNER,
                        "revoke",
                        &key,
                        evidence,
                        || Ok(()),
                    )
                    .await;
                let noted = store
                    .record_provider_account_agent_stop(OWNER, "revoke", &key, evidence, || true)
                    .await;
                (sent.is_ok(), noted.is_ok())
            }
        };
        assert_eq!(stop(1).await, (false, false));
        assert_eq!(stop(2).await, (true, true));
    }
}

#[tokio::test]
async fn a_moved_session_without_agents_has_the_one_of_its_row() {
    let (dir, store, account) = main_store().await;
    let ledger = ledger(dir.path(), true);
    store.connect_moved_agents(&ledger);
    let mut named = details(&store, NAMED).await;
    named.rows[0].clear();
    give(&store, &ledger, NAMED, "actor", &named).await;
    let begun = revoke(&store, &account).await.unwrap();
    assert_eq!(plan(&begun), [(NAMED, vec![1])]);
}

/// What a prompt to a session of the account needs.
async fn prompt(store: &Store, account: &ProviderAccountId) -> anyhow::Result<()> {
    let mut meta = fixtures::session(NAMED);
    meta.owner_user_id = Some(OWNER.to_owned());
    meta.provider = "claude-code".into();
    meta.provider_account_id = account.clone();
    meta.machine_id = MACHINE.into();
    meta.provider_version = "1".into();
    meta.provider_generation_digest = "d".into();
    meta.provider_auth_generation = Some(1);
    store
        .with_portable_account(
            OWNER,
            account,
            Use::Existing(&meta),
            PortableCall::Command,
            |_| true,
            || async { Ok(()) },
        )
        .await
}

async fn plan_of(store: &Store) -> Plan {
    let receipt = store.provider_account_receipt(OWNER, "revoke").await;
    receipt.unwrap().unwrap().revocation.unwrap()
}

/// Whether the report says this about `OTHER`.
async fn is_missing(store: &Store, kind: &str) -> bool {
    let readiness = store.provider_revocation_readiness(OWNER, "revoke").await;
    let missing = readiness.unwrap().missing;
    missing
        .iter()
        .any(|one| one.kind == kind && one.target == OTHER)
}

/// The only agent of `NAMED` has ended, with all that it started.
async fn stop_named(store: &Store, account: &ProviderAccountId) {
    let mut evidence = Evidence {
        account_id: account.clone(),
        session_id: NAMED.into(),
        machine_id: MACHINE.into(),
        recipient_fingerprint: crate::digest::hex_sha256(SEAL.as_bytes()),
        tree_exit: None,
    };
    let sent = store.dispatch_provider_account_stop(OWNER, "revoke", &evidence, || Ok(()));
    sent.await.unwrap();
    for exit in [false, true] {
        evidence.tree_exit = exit.then(|| WorkerExitObservation {
            request: WorkerExitRequest {
                agent_no: None,
                stop_command_id: None,
                account_id: account.clone(),
                session_id: NAMED.into(),
            },
            launch_id: uuid::Uuid::new_v4(),
        });
        let noted = store.record_provider_account_stop(OWNER, "revoke", &evidence, || true);
        noted.await.unwrap();
    }
}

#[tokio::test]
async fn a_closed_ledger_stops_the_account_at_once_and_ends_the_revocation_later() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite3").display());
    let start = || async {
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        store
    };
    let (_artifacts, store, account) = main_store_at(&url).await;
    let version = "UPDATE sessions SET provider_version='1', provider_generation_digest='d', \
        provider_auth_generation=1";
    store.execute_for_test(version).await.unwrap();
    let open = ledger(dir, true);
    let mut other = details(&store, OTHER).await;
    add_agent(&mut other, 3, None);
    add_agent(&mut other, 2, Some(&account));
    give(&store, &open, OTHER, "actor", &other).await;
    drop((store, open));

    let store = start().await;
    prompt(&store, &account).await.unwrap();
    let begun = revoke(&store, &account).await.unwrap();
    assert_eq!(plan(&begun), [(NAMED, vec![1])]);
    assert_eq!(unknown(&begun), [OTHER]);
    drop(store);

    // The next process knows it, and still not the agents.
    let store = start().await;
    let refused = prompt(&store, &account).await.unwrap_err();
    assert_eq!(refused.to_string(), "account_unavailable");
    let again = store.provider_accounts(OWNER).await.unwrap();
    let again = again.accounts.iter().find(|one| one.id == account).unwrap();
    assert!(again.revoking && !again.enabled);
    // What is known stops, but it is not the end.
    stop_named(&store, &account).await;
    store.find_revoked_agents(OWNER, "revoke").await.unwrap();
    assert!(is_missing(&store, "session_agents_unreadable").await);
    let complete = || store.complete_provider_revocation(OWNER, "revoke");
    assert!(!complete().await.unwrap());

    let open = ledger(dir, false);
    store.connect_moved_agents(&open);
    store.find_revoked_agents(OWNER, "revoke").await.unwrap();
    assert!(!is_missing(&store, "session_agents_unreadable").await);
    let whole = plan_of(&store).await;
    assert_eq!(plan(&whole), [(OTHER, vec![2]), (NAMED, vec![1])]);
    assert!(complete().await.unwrap());
    prompt(&store, &account).await.unwrap_err();
}

/// Rows that cannot be read, and a ledger that has lost the session.
#[tokio::test]
async fn a_session_with_unknown_agents_keeps_the_revocation_open() {
    for (damage, repair) in [
        (
            "UPDATE core_session_details SET body=json_set(body,'$.agent_no',-2)
             WHERE part='agent' AND key='2'",
            "UPDATE core_session_details SET body=json_set(body,'$.agent_no',2)
             WHERE part='agent' AND key='2'",
        ),
        (
            "UPDATE core_session_details SET body=json_set(body,'$.agent_no',3000000000)
             WHERE part='agent' AND key='2'",
            "UPDATE core_session_details SET body=json_set(body,'$.agent_no',2)
             WHERE part='agent' AND key='2'",
        ),
        (
            "UPDATE core_session_details SET body=body||'x' WHERE part='agent' AND key='2'",
            "UPDATE core_session_details SET body=substr(body,1,length(body)-1)
             WHERE part='agent' AND key='2'",
        ),
        (
            "UPDATE core_session_parts SET session_id='gone';
             UPDATE core_session_owners SET session_id='gone'",
            "UPDATE core_session_parts SET session_id='other';
             UPDATE core_session_owners SET session_id='other'",
        ),
    ] {
        let (dir, store, account) = main_store().await;
        let ledger = ledger(dir.path(), true);
        store.connect_moved_agents(&ledger);
        let mut other = details(&store, OTHER).await;
        add_agent(&mut other, 3, None);
        add_agent(&mut other, 2, Some(&account));
        give(&store, &ledger, OTHER, "actor", &other).await;
        let change = |statement: &'static str| {
            let write = move |home: &mut HomeWriter| {
                home.core::<SessionTables, _>(|tx| Ok(tx.execute_batch(statement)?))
            };
            ledger.write_async(crate::actor_ledger::WriteClass::Control, write)
        };
        change(damage).await.unwrap();
        let begun = revoke(&store, &account).await.unwrap();
        assert_eq!(plan(&begun), [(NAMED, vec![1])]);
        assert_eq!(unknown(&begun), [OTHER]);
        store.find_revoked_agents(OWNER, "revoke").await.unwrap();
        assert!(
            is_missing(&store, "session_agents_unreadable").await,
            "{damage}"
        );
        change(repair).await.unwrap();
        store.find_revoked_agents(OWNER, "revoke").await.unwrap();
        let whole = plan_of(&store).await;
        assert_eq!(plan(&whole), [(OTHER, vec![2]), (NAMED, vec![1])]);
        assert!(!whole.has_unknown_agents());
    }
}

/// The account goes off all the same, and the agents are known when the number is right.
#[tokio::test]
async fn an_agent_here_without_a_valid_number_is_unknown() {
    for (number, state) in [
        ("2147483647", "active"),
        ("3000000000", "active"),
        ("9223372036854775808", "active"),
        ("9223372036854775808", "retired"),
    ] {
        let (_dir, store, account) = main_store().await;
        let set = |number: &str| {
            // The segments of the transcript name the agent.
            format!(
                "BEGIN; PRAGMA defer_foreign_keys=ON;
                 UPDATE session_agents SET agent_no={number},state='{state}'
                 WHERE session_id='{NAMED}';
                 UPDATE session_agent_segments SET agent_no={number} WHERE session_id='{NAMED}';
                 COMMIT"
            )
        };
        store.execute_for_test(&set(number)).await.unwrap();
        let begun = revoke(&store, &account).await.unwrap();
        assert_eq!(unknown(&begun), [NAMED], "{number} {state}");
        let accounts = store.provider_accounts(OWNER).await.unwrap().accounts;
        assert!(accounts.iter().all(|one| !one.enabled && one.revoking));
        store.find_revoked_agents(OWNER, "revoke").await.unwrap();
        assert_eq!(unknown(&plan_of(&store).await), [NAMED], "{number} {state}");
        store.execute_for_test(&set("1")).await.unwrap();
        store.find_revoked_agents(OWNER, "revoke").await.unwrap();
        let whole = plan_of(&store).await;
        assert_eq!(plan(&whole), [(NAMED, vec![1])], "{number} {state}");
        assert!(!whole.has_unknown_agents());
    }
}

/// The ledger can be older than the mark, or a person has to look at the session.
#[tokio::test]
async fn agents_in_a_ledger_that_does_not_fit_the_mark_are_unknown() {
    for other in [
        "UPDATE settings SET value='{\"state\":\"held\",\"reason\":\"look\"}'",
        "UPDATE settings SET value='{\"state\":\"moved\",\"generation\":2}'",
        "DELETE FROM settings",
    ] {
        let (dir, store, account) = main_store().await;
        let ledger = ledger(dir.path(), true);
        store.connect_moved_agents(&ledger);
        let mut details = details(&store, OTHER).await;
        add_agent(&mut details, 3, None);
        give(&store, &ledger, OTHER, "actor", &details).await;
        store.execute_for_test(other).await.unwrap();
        let begun = revoke(&store, &account).await.unwrap();
        assert_eq!(unknown(&begun), [OTHER], "{other}");
        mark(&store, NAMED).await;
        store
            .execute_for_test("DELETE FROM settings")
            .await
            .unwrap();
        mark(&store, OTHER).await;
        store.find_revoked_agents(OWNER, "revoke").await.unwrap();
        assert!(!plan_of(&store).await.has_unknown_agents(), "{other}");
    }
}

/// The host says that sessions have moved, and the ledger is gone. Any mark can be missing.
#[tokio::test]
async fn the_agents_of_all_sessions_are_unknown_while_every_session_is_held() {
    let (dir, store, account) = main_store().await;
    let floor = dir.path().join("floor.json");
    std::fs::write(&floor, r#"{"schema":1,"reader_schema":9999}"#).unwrap();
    let settle = || store.settle_session_marks(None, Some(&floor));
    settle().await.unwrap();
    assert!(store.every_session_held().is_some());
    let begun = revoke(&store, &account).await.unwrap();
    assert_eq!(unknown(&begun), [OTHER, NAMED]);
    store.find_revoked_agents(OWNER, "revoke").await.unwrap();
    assert_eq!(unknown(&plan_of(&store).await), [OTHER, NAMED]);
    store
        .release_every_session(&"a person".into())
        .await
        .unwrap();
    settle().await.unwrap();
    store.find_revoked_agents(OWNER, "revoke").await.unwrap();
    assert_eq!(plan(&plan_of(&store).await), [(NAMED, vec![1])]);
}

/// A ledger without the parts of sessions says nothing about a session with a mark.
#[tokio::test]
async fn a_mark_counts_also_when_the_ledger_has_no_parts() {
    let (dir, store, account) = main_store().await;
    store.connect_moved_agents(&ledger(dir.path(), false));
    mark(&store, OTHER).await;
    let begun = revoke(&store, &account).await.unwrap();
    assert_eq!(unknown(&begun), [OTHER]);
    assert_eq!(plan(&begun), [(NAMED, vec![1])]);
}

/// The operation that cannot be read is the revocation itself.
#[tokio::test]
async fn no_agent_changes_to_an_account_whose_revocation_is_damaged() {
    let (_dir, store, account) = main_store().await;
    revoke(&store, &account).await.unwrap();
    let damage = "UPDATE provider_account_operations SET result='{' WHERE operation_id='revoke'";
    store.execute_for_test(damage).await.unwrap();
    let from = fixtures::session(OTHER);
    let from = AgentRef {
        agent_no: 1,
        provider: from.provider,
        provider_account_id: from.provider_account_id.as_str().into(),
    };
    let to = AgentRef {
        agent_no: 2,
        provider: "claude-code".into(),
        provider_account_id: account.as_str().into(),
    };
    let key = SessionAgentKey::new(OTHER, 1);
    let refused = store.plan_agent_advance(&key, "change", &from, &to).await;
    let refused = refused.unwrap_err().to_string();
    assert_eq!(refused, "account revocation unreadable");
}

/// Commands and subagents count as well as agents, each on its own Machine.
#[tokio::test]
async fn a_machine_is_busy_with_whatever_runs_there() {
    use crate::store::session_work::tests as work;
    let (_dir, store, account) = main_store().await;
    revoke(&store, &account).await.unwrap();
    let account = account.as_str();
    for change in [
        work::command("one", OTHER, "running", "unconfirmed"),
        work::subagent("two", OTHER, "child", "running", "unconfirmed"),
        format!(
            "UPDATE background_commands SET provider_account_id='{account}',
             owner_user_id='{OWNER}', target_machine_id='far'"
        ),
        format!(
            "UPDATE subagent_sessions SET provider_account_id='{account}',
             owner_user_id='{OWNER}', runtime_machine_id='near', target_machine_id='tools'"
        ),
    ] {
        store.execute_for_test(&change).await.unwrap();
    }
    let receipt = store.provider_account_receipt(OWNER, "revoke").await;
    let receipt = receipt.unwrap().unwrap();
    let busy = store
        .busy_machines(OWNER, "revoke", &receipt)
        .await
        .unwrap();
    for (machine, reason) in [
        (MACHINE, Some("browser_waits_for_session_agent")),
        ("far", Some("browser_waits_for_background_command")),
        ("near", Some("browser_waits_for_subagent")),
        ("tools", Some("browser_waits_for_subagent")),
        ("free", None),
    ] {
        assert_eq!(busy.reason(machine), reason, "{machine}");
    }
}

/// The stop of the whole session is of one agent, and proves the end of no other one.
#[tokio::test]
async fn the_end_of_one_agent_does_not_free_the_machine_of_another() {
    let (_dir, store, account) = main_store().await;
    revoke(&store, &account).await.unwrap();
    stop_named(&store, &account).await;
    let busy = async |numbers: &str| {
        let change = format!(
            "UPDATE provider_account_operations SET result=json_set(result,
             '$.revocation.sessions',json('[{{\"session_id\":\"{NAMED}\",
             \"agent_nos\":{numbers},\"machine_id\":\"{MACHINE}\"}}]'))
             WHERE operation_id='revoke'"
        );
        store.execute_for_test(&change).await.unwrap();
        let receipt = store.provider_account_receipt(OWNER, "revoke").await;
        let receipt = receipt.unwrap().unwrap();
        let busy = store.busy_machines(OWNER, "revoke", &receipt).await;
        busy.unwrap().reason(MACHINE).is_some()
    };
    // An older release has noted the end of agent 1 only for the session.
    let weaker = "UPDATE provider_account_agent_stops SET
        value=json_set(value,'$.evidence.tree_exit',NULL)";
    store.execute_for_test(weaker).await.unwrap();
    assert!(!busy("[1]").await);
    let second = "INSERT INTO provider_account_agent_stops SELECT owner_user_id,operation_id,
        session_id,2,value FROM provider_account_agent_stops";
    store.execute_for_test(second).await.unwrap();
    assert!(busy("[1,2]").await);
    // The session was noted for agent 2 after that.
    let later = "UPDATE provider_account_stops SET
        value=json_set(value,'$.tree_exit.request.agent_no',2)";
    store.execute_for_test(later).await.unwrap();
    assert!(busy("[1]").await);
    let complete = store.complete_provider_revocation(OWNER, "revoke");
    assert!(!complete.await.unwrap());
}

/// A child counts as ended when its Machine took the stop. Its process can still be ending,
/// so the account waits for the proof of its exit, also when the child is deleted.
#[tokio::test]
async fn a_child_that_took_its_stop_still_needs_the_proof_of_its_exit() {
    use crate::store::session_work::tests as work;
    let (_dir, store, account) = main_store().await;
    let child = work::subagent("two", OTHER, NAMED, "killed", "confirmed");
    store.execute_for_test(&child).await.unwrap();
    let id = account.as_str();
    let of_account = format!("UPDATE subagent_sessions SET provider_account_id='{id}'");
    store.execute_for_test(&of_account).await.unwrap();
    store.delete_session(NAMED).await.unwrap();
    revoke(&store, &account).await.unwrap();
    let busy = async || {
        let receipt = store.provider_account_receipt(OWNER, "revoke").await;
        let receipt = receipt.unwrap().unwrap();
        let busy = store.busy_machines(OWNER, "revoke", &receipt).await;
        busy.unwrap().reason(MACHINE)
    };
    let waits = Some("browser_waits_for_session_agent");
    assert_eq!(busy().await, waits);
    stop_named(&store, &account).await;
    assert_eq!(busy().await, None);
    for without_proof in [
        "UPDATE provider_account_agent_stops SET value=json_set(value,'$.evidence.tree_exit',NULL)",
        "UPDATE provider_account_stops SET value=json_set(value,'$.tree_exit',NULL)",
    ] {
        store.execute_for_test(without_proof).await.unwrap();
    }
    assert_eq!(busy().await, waits);
    let readiness = store.provider_revocation_readiness(OWNER, "revoke").await;
    let missing = readiness.unwrap().missing;
    let mut kinds = missing.iter().filter(|one| one.target == NAMED);
    assert!(kinds.any(|one| one.kind == "session_process_tree_exit"));
    let complete = store.complete_provider_revocation(OWNER, "revoke");
    assert!(!complete.await.unwrap());
}

#[tokio::test]
async fn subagents_that_cannot_be_read_hold_every_machine_and_are_named() {
    let (_dir, store, account) = main_store().await;
    revoke(&store, &account).await.unwrap();
    let gone = "ALTER TABLE subagent_sessions RENAME TO gone";
    store.execute_for_test(gone).await.unwrap();
    let receipt = store.provider_account_receipt(OWNER, "revoke").await;
    let receipt = receipt.unwrap().unwrap();
    let busy = store.busy_machines(OWNER, "revoke", &receipt).await;
    let reason = Some("browser_waits_for_unknown_subagents");
    assert_eq!(busy.unwrap().reason("free"), reason);
    let readiness = store.provider_revocation_readiness(OWNER, "revoke").await;
    let missing = readiness.unwrap().missing;
    assert!(missing.iter().any(|one| one.kind == "subagents_unreadable"));
}

/// The account stays off, and the report says why it does not end.
#[tokio::test]
async fn a_deleted_session_with_unknown_agents_is_named() {
    let (_dir, store, account) = main_store().await;
    mark(&store, OTHER).await;
    revoke(&store, &account).await.unwrap();
    let delete = "DELETE FROM settings; DELETE FROM sessions WHERE id='other'";
    store.execute_for_test(delete).await.unwrap();
    store.find_revoked_agents(OWNER, "revoke").await.unwrap();
    assert_eq!(unknown(&plan_of(&store).await), [OTHER]);
    assert!(is_missing(&store, "session_deleted_with_unknown_agents").await);
    let complete = store.complete_provider_revocation(OWNER, "revoke");
    assert!(!complete.await.unwrap());
}

#[tokio::test]
async fn a_plan_that_cannot_be_read_does_not_hold_up_the_others() {
    let (_dir, store, account) = main_store().await;
    revoke(&store, &account).await.unwrap();
    // The recovery finds it first.
    let newer =
        "INSERT INTO provider_account_operations(owner_user_id,operation_id,request_hash,result)
        SELECT owner_user_id,'a-newer-one',request_hash,json_set(result,'$.revocation.newer',1,
        '$.account_id','22222222-2222-4222-8222-222222222222')
        FROM provider_account_operations WHERE operation_id='revoke'";
    store.execute_for_test(newer).await.unwrap();
    let broken =
        "INSERT INTO provider_account_operations(owner_user_id,operation_id,request_hash,result)
        SELECT owner_user_id,'a-broken-one',request_hash,'{' FROM provider_account_operations
        WHERE operation_id='revoke'";
    store.execute_for_test(broken).await.unwrap();
    // It is of another owner, whose registry is damaged too.
    for damaged in [
        "INSERT INTO provider_account_registries(owner_user_id,revision,value)
         VALUES('a-damaged-owner',1,'{')",
        "INSERT INTO provider_account_operations(owner_user_id,operation_id,request_hash,result)
         SELECT 'a-damaged-owner',operation_id,request_hash,result
         FROM provider_account_operations WHERE operation_id='revoke'",
    ] {
        store.execute_for_test(damaged).await.unwrap();
    }
    // Text that is no text, a value that is no text, and a name that is none.
    for (operation, result) in [
        ("'a-bad-text'", "CAST(CAST(result AS BLOB)||x'ff' AS TEXT)"),
        (
            "'a-bad-string'",
            "replace(result,'\"account_id\":\"','\"account_id\":\"'||CAST(x'ff' AS TEXT))",
        ),
        ("'a-blob'", "x'ff00'"),
        (
            "CAST(x'61ff' AS TEXT)",
            "json_set(result,'$.account_id','33333333-3333-4333-8333-333333333333')",
        ),
    ] {
        let damaged = format!(
            "INSERT INTO provider_account_operations(owner_user_id,operation_id,request_hash,\
             result) SELECT owner_user_id,{operation},request_hash,{result} \
             FROM provider_account_operations WHERE operation_id='revoke'"
        );
        store.execute_for_test(&damaged).await.unwrap();
    }
    let page = store.provider_account_revocations(None).await.unwrap();
    let operations: Vec<_> = page.operations.iter().map(|one| &one.operation).collect();
    assert_eq!(operations, ["revoke"]);
    let ended = store.completed_provider_account_revocations(OWNER).await;
    assert!(ended.unwrap().is_empty());
    let found = store.provider_account_revocation(OWNER, &account).await;
    let (operation, _) = found.unwrap().unwrap();
    assert_eq!(operation, "revoke");
}

#[tokio::test]
async fn names_that_cannot_be_read_do_not_hide_the_revocations_after_them() {
    let (_dir, store, account) = main_store().await;
    revoke(&store, &account).await.unwrap();
    // More than a page of them, and the healthy one is written last.
    for row in 0..40 {
        let damaged = format!(
            "INSERT INTO provider_account_operations(owner_user_id,operation_id,request_hash,\
             result) SELECT owner_user_id,CAST(x'61ff{row:02x}' AS {}),request_hash,result \
             FROM provider_account_operations WHERE operation_id='revoke'",
            if row % 2 == 0 { "TEXT" } else { "BLOB" },
        );
        store.execute_for_test(&damaged).await.unwrap();
    }
    let last = "UPDATE provider_account_operations SET rowid=1000 WHERE operation_id='revoke'";
    store.execute_for_test(last).await.unwrap();
    let (mut next, mut found) = (None, Vec::new());
    for _ in 0..3 {
        let page = store.provider_account_revocations(next).await.unwrap();
        found.extend(page.operations.into_iter().map(|one| one.operation));
        next = page.next;
        if next.is_none() {
            break;
        }
    }
    assert_eq!(found, ["revoke"]);
    assert_eq!(next, None);
}

/// `OTHER` is about to get an agent of the account. It stops first, and the revocation
/// ends after the change has ended.
#[tokio::test]
async fn a_pending_change_to_the_account_stops_it_at_once_and_ends_the_revocation_later() {
    for asked in [false, true] {
        let (_dir, store, account) = main_store().await;
        let key = SessionAgentKey::new(OTHER, 1);
        let from = fixtures::session(OTHER);
        let from = AgentRef {
            agent_no: 1,
            provider: from.provider,
            provider_account_id: from.provider_account_id.as_str().into(),
        };
        let to = AgentRef {
            agent_no: 2,
            provider: "claude-code".into(),
            provider_account_id: account.as_str().into(),
        };
        store
            .plan_agent_advance(&key, "change", &from, &to)
            .await
            .unwrap();
        let phase = |from, to, proof| {
            let (store, key) = (&store, &key);
            async move {
                store
                    .phase_agent_advance(key, "change", from, to, proof)
                    .await
            }
        };
        if asked {
            phase("planned", "stop_requested", None).await.unwrap();
        }
        // Of another account, by a newer release.
        let newer = "INSERT INTO provider_account_operations(owner_user_id,operation_id,\
            request_hash,result) SELECT owner_user_id,'newer',request_hash,json_set(result,\
            '$.account_id','22222222-2222-4222-8222-222222222222','$.revocation',\
            json('{\"newer\":1}')) FROM provider_account_operations WHERE operation_id='create'";
        store.execute_for_test(newer).await.unwrap();
        let broken = "INSERT INTO provider_account_operations(owner_user_id,operation_id,\
            request_hash,result) VALUES('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','broken','h','{')";
        store.execute_for_test(broken).await.unwrap();

        let begun = revoke(&store, &account).await.unwrap();
        assert_eq!(plan(&begun), [(NAMED, vec![1])]);
        assert_eq!(unknown(&begun), [OTHER]);
        let accounts = store.provider_accounts(OWNER).await.unwrap().accounts;
        assert!(accounts.iter().all(|one| !one.enabled && one.revoking));
        stop_named(&store, &account).await;
        store.find_revoked_agents(OWNER, "revoke").await.unwrap();
        assert!(is_missing(&store, "session_agent_change_pending").await);
        let complete = || store.complete_provider_revocation(OWNER, "revoke");
        assert!(!complete().await.unwrap());

        let expected = if asked {
            // The Machine may have its new agent already. That one has to stop.
            let proof = ExitProof {
                tree_exited: true,
                stops_settled: true,
                admission_released: true,
            };
            let advanced = phase("stop_requested", "machine_advanced", Some(&proof));
            advanced.await.unwrap();
            let target = Target {
                identity: to,
                version: "1".into(),
                digest: "d".into(),
                auth_generation: Some(1),
                behavior: None,
                preferences: serde_json::json!({}),
                binding: None,
                native: None,
            };
            let committed = store.commit_agent_advance(&key, "change", &target);
            committed.await.unwrap();
            vec![(OTHER, vec![2]), (NAMED, vec![1])]
        } else {
            // Nothing was asked of the Machine, so nothing is.
            phase("planned", "stop_requested", None).await.unwrap_err();
            phase("planned", "aborted", None).await.unwrap();
            vec![(NAMED, vec![1])]
        };
        store.find_revoked_agents(OWNER, "revoke").await.unwrap();
        let whole = plan_of(&store).await;
        assert_eq!(plan(&whole), expected);
        assert!(!whole.has_unknown_agents());
        assert_eq!(complete().await.unwrap(), !asked);
    }
}

/// With the Hub, and with an actor that has only the queue, as today.
#[tokio::test]
async fn a_session_whose_agents_are_here_gives_the_same_plan() {
    for (tables, connected, marked) in [
        (false, false, false),
        (true, true, false),
        (false, true, true),
    ] {
        let (dir, store, account) = main_store().await;
        fixtures::advance_agent(&store, NAMED, 2, "codex", "default", None).await;
        let ledger = ledger(dir.path(), tables);
        if connected {
            store.connect_moved_agents(&ledger);
        }
        if marked {
            let write = |home: &mut HomeWriter| {
                home.core::<SessionTables, _>(|tx| {
                    let owner = "INSERT INTO core_session_owners VALUES(?,'actor',1)";
                    Ok(tx.execute(owner, [NAMED])?)
                })
            };
            let class = crate::actor_ledger::WriteClass::Control;
            ledger.write_async(class, write).await.unwrap();
            mark(&store, NAMED).await;
        }
        let begun = revoke(&store, &account).await.unwrap();
        assert_eq!(plan(&begun), [(NAMED, vec![1])]);
        let key = SessionAgentKey::new(NAMED, 1);
        let stop = store.provider_account_agent_stop(OWNER, "revoke", &key);
        assert!(stop.await.unwrap().unwrap().retired());
    }
}

/// A key that an unknown agent may still use is not noted as erased.
#[tokio::test]
async fn no_portable_key_is_gone_while_the_agents_of_a_session_are_unknown() {
    let (_dir, store, account) = main_store().await;
    let portable = "UPDATE provider_account_registries SET \
        value=json_set(value,'$.accounts[0].portable_credentials',json('true'))";
    store.execute_for_test(portable).await.unwrap();
    mark(&store, OTHER).await;
    let begun = revoke(&store, &account).await.unwrap();
    assert!(begun.portable_credentials);
    assert_eq!(unknown(&begun), [OTHER]);
    let wipe = || store.record_portable_local_wipe(OWNER, "revoke", 1);
    let refused = wipe().await.unwrap_err();
    assert_eq!(refused.to_string(), "session_agents_unknown");
    let known = "UPDATE provider_account_operations SET \
        result=json_set(result,'$.revocation.sessions',json('[]'))";
    store.execute_for_test(known).await.unwrap();
    assert_eq!(wipe().await.unwrap().generation, 1);
}
