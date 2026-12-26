//! The agents of a session that is with an actor are in the ledger. A revocation takes
//! them from there, or does not happen.
use std::path::Path;

use super::{
    super::{Change, Mutation, MutationResult, Registry},
    Plan, retired_revocation_fixture,
    stops::Evidence,
};
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    provider_account::ProviderAccountId,
    session_agent_key::SessionAgentKey,
    session_binding,
    session_details::{Details, rows},
    session_rows::{SessionTables, Tx},
    store::{Store, fixtures},
};

const OWNER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// The session that names the account.
const NAMED: &str = "retired";
/// Its row names no account, but an agent that has ended had this one.
const OTHER: &str = "other";
const MACHINE: &str = "mach-a";
const KEY: &str = "ssh-ed25519 dGVzdA==";
const MARK: &str = r#"{"state":"moved","generation":1}"#;

async fn main_store() -> (tempfile::TempDir, Store, ProviderAccountId) {
    let (dir, store, account) = retired_revocation_fixture("sqlite::memory:", false, false).await;
    let token = store.create_machine_enrollment(MACHINE, "A", 60).await;
    let token = token.unwrap();
    let enrolled = store.consume_machine_enrollment(&token, KEY, "test-key");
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
    let mark = format!(
        "INSERT INTO settings(key,value) VALUES('session_ledger:session:{session}','{MARK}')"
    );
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

fn plan(plan: &Plan) -> Vec<(&str, Vec<u32>)> {
    let targets = plan.sessions.iter();
    targets
        .map(|one| {
            assert_eq!(one.machine_id.as_deref(), Some(MACHINE));
            (one.session_id.as_str(), one.agent_nos.clone())
        })
        .collect()
}

/// Nothing of the revocation is stored, so it can be tried again.
async fn nothing_began(store: &Store) {
    let registry: Registry = store.provider_accounts(OWNER).await.unwrap();
    assert_eq!(registry.revision, 1);
    assert!(registry.accounts.iter().all(|account| !account.revoking));
    let receipt = store.provider_account_receipt(OWNER, "revoke").await;
    assert!(receipt.unwrap().is_none());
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
        assert_eq!(plan(&begun), [(NAMED, vec![1, 2]), (OTHER, vec![2])]);
        for (session, number) in [(NAMED, 1), (OTHER, 2)] {
            let key = SessionAgentKey::new(session, number);
            let stop = store.provider_account_agent_stop(OWNER, "revoke", &key);
            assert!(stop.await.unwrap().unwrap().retired(), "{session}");
        }
        let key = store.current_revocation_agent_key(&begun.sessions[0], &account);
        assert_eq!(key.await.unwrap(), SessionAgentKey::new(NAMED, 2));

        let evidence = Evidence {
            account_id: account.clone(),
            session_id: NAMED.into(),
            machine_id: MACHINE.into(),
            recipient_fingerprint: crate::digest::hex_sha256(b"test-key"),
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

#[tokio::test]
async fn nothing_is_revoked_while_the_agents_of_a_session_are_unknown() {
    let (dir, store, account) = main_store().await;
    let ledger = ledger(dir.path(), true);
    let mut other = details(&store, OTHER).await;
    add_agent(&mut other, 3, None);
    add_agent(&mut other, 2, Some(&account));
    give(&store, &ledger, OTHER, "actor", &other).await;
    // The ledger is not open.
    revoke(&store, &account).await.unwrap_err();
    nothing_began(&store).await;
    store.connect_moved_agents(&ledger);

    let change = |statement: &'static str| {
        let ledger = &ledger;
        async move {
            let write = move |home: &mut HomeWriter| {
                home.core::<SessionTables, _>(|tx| Ok(tx.execute_batch(statement)?))
            };
            let class = crate::actor_ledger::WriteClass::Control;
            ledger.write_async(class, write).await.unwrap();
        }
    };
    // An agent whose row is damaged, and one session that the ledger has lost.
    change("UPDATE core_session_details SET body='{}' WHERE part='agent' AND key='2'").await;
    revoke(&store, &account).await.unwrap_err();
    nothing_began(&store).await;
    change(
        "DELETE FROM core_session_details; DELETE FROM core_session_parts;
         DELETE FROM core_session_owners",
    )
    .await;
    revoke(&store, &account).await.unwrap_err();
    nothing_began(&store).await;

    let unmark = "DELETE FROM settings WHERE key GLOB 'session_ledger:session:*'";
    store.execute_for_test(unmark).await.unwrap();
    give(&store, &ledger, OTHER, "actor", &other).await;
    let begun = revoke(&store, &account).await.unwrap();
    assert_eq!(plan(&begun), [(NAMED, vec![1]), (OTHER, vec![2])]);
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
            mark(&store, NAMED).await;
        }
        let begun = revoke(&store, &account).await.unwrap();
        assert_eq!(plan(&begun), [(NAMED, vec![1])]);
        let key = SessionAgentKey::new(NAMED, 1);
        let stop = store.provider_account_agent_stop(OWNER, "revoke", &key);
        assert!(stop.await.unwrap().unwrap().retired());
    }
}
