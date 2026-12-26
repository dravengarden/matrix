//! The SQL tables are the reference: `sequence` pins their answers, and here
//! the actor gets the changes that reached them, on rows it imported.
use std::{
    collections::BTreeMap,
    os::unix::process::ExitStatusExt as _,
    path::{Path, PathBuf},
    process::Stdio,
};

use serde_json::{Value, json};

use super::*;
use crate::{
    actor_runtime::{
        TurnOutcome,
        tests::{Host, open, request},
    },
    ledger_format::{self, LedgerState},
    model::short_id,
    store::{
        ProductUserSession, Store,
        agents::{
            home::{
                Command, Owed,
                change::{AgentWrite, Change, Replaced},
                command, lend_for_test,
                observed::observed,
                rows::Domain,
            },
            replacement::Selection as Selected,
            sequence::{self, OWNERS, Sequence},
        },
        policy_profiles::registry::{Selection, adoption_digest},
        portolan::authorization::{Purpose, Request, authorized},
        preferences::faults::{KILL_AT, failing_at},
    },
};

mod restored;
pub(in crate::server) mod served;

/// The directory a child process works in.
const DIR: &str = "MATRIX_TEST_CATALOG_DIR";
const FORMAT: u32 = ledger_format::CATALOG_MOVE;

/// The empty database that `just test-postgres` made for this process, or a
/// file.
fn main_store(dir: &Path) -> String {
    std::env::var("MATRIX_TEST_POSTGRES_URL")
        .unwrap_or_else(|_| format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display()))
}

async fn store(dir: &Path) -> Store {
    let url = main_store(dir);
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

fn state(dir: &Path) -> PathBuf {
    dir.join("state")
}

/// What the host records once no older release can be activated.
fn floor(dir: &Path, format: u32) -> PathBuf {
    let path = dir.join("floor.json");
    let text = json!({"schema":1,"machine":"test","readerSchema":format});
    std::fs::write(&path, text.to_string()).unwrap();
    path
}

async fn home(dir: &Path) -> Host {
    std::fs::create_dir_all(state(dir)).unwrap();
    let host = open(&state(dir)).await.unwrap();
    host.with_rust_actor(CatalogActor)
}

/// The ledger gets the rows, and the main Store goes on with its own.
async fn lend(store: &Store, host: &Host) {
    lend_for_test(store, host.ledger()).await.unwrap();
}

/// The move of a later release.
async fn move_there(store: &Store, host: &Host, dir: &Path) -> Result<()> {
    store
        .move_catalog_for_test(&state(dir), host.ledger(), &floor(dir, FORMAT))
        .await
}

fn db(dir: &Path) -> Connection {
    Connection::open(state(dir).join("home.sqlite3")).unwrap()
}

fn ledger_rows(dir: &Path) -> Domain {
    Domain::read(&db(dir)).unwrap()
}

/// Count, digest and time of the import.
fn moved(dir: &Path) -> Vec<(i64, String, i64)> {
    let db = db(dir);
    let Ok(mut query) = db.prepare("SELECT rows,digest,at_ms FROM core_catalog_moved") else {
        return Vec::new();
    };
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

async fn ask(host: &Host, owner: &str, op: &str, command: &Command) -> Result<Reply> {
    let actor = format!("{PREFIX}{owner}");
    let turn = crate::actor_runtime::Turn {
        component: Some(CatalogActor::COMPONENT),
        input: serde_json::to_value(Order::Write(Box::new(Write {
            id: op.into(),
            command: command.clone(),
            owed: Owed::default(),
        })))?,
        ..request(host.ledger().epoch(), &actor, op, 0)
    };
    let TurnOutcome { reply, .. } = host.turn_reply(&turn, None).await?;
    Ok(serde_json::from_value(reply.context("no answer")?)?)
}

fn refused(reply: Reply) -> String {
    match reply {
        Reply::Refused(text) => text,
        other => panic!("{other:?}"),
    }
}

/// Refusals from other tables, which the caller keeps: the journal, the
/// approval of a plan, accounts, sessions and folders.
fn outside(line: &str) -> bool {
    [
        "stale_base",
        "capture required",
        "missing step-up challenge",
        "account policy changed",
        "missing authorization",
    ]
    .iter()
    .any(|text| line.contains(&format!("error {text}")))
}

/// The caller checks the folders of a replacement.
fn names_a_missing_folder(change: &Change) -> bool {
    matches!(change, Change::Replace(it) if it.selected.folders.iter().any(|id| id == "missing"))
}

fn folder_uses(dir: &Path, agent: &str) -> bool {
    let db = Connection::open(dir.join("main.sqlite")).unwrap();
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_folders WHERE json_extract(defaults_json,'$.default_agent_id')=?)",
        [agent],
        |row| row.get(0),
    )
    .unwrap()
}

/// The database's own words, where the actor says which rule it is.
fn constraint(line: &str) -> bool {
    line.contains("error error returned from database")
}

struct Seed {
    stored: usize,
    refused: usize,
}

/// The same random changes for the tables and, once imported, for the actor.
async fn compare(seed: u64, capture: bool) -> Seed {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    if capture {
        sequence::without_damage(&store).await.unwrap();
    }
    // As every start does.
    store.migrate().await.unwrap();
    if capture {
        store
            .start_capture(|_| Ok(()), |_, value| value, None, false)
            .await
            .unwrap();
    }
    let mut sequence = Sequence::new(seed);
    sequence.run(&store, 60).await.unwrap();
    let host = home(dir).await;
    lend(&store, &host).await;
    assert_eq!(store.main_catalog().await.unwrap(), ledger_rows(dir));

    let mut count = Seed {
        stored: 0,
        refused: 0,
    };
    let mut op = 0;
    for _ in 0..300 {
        let history = store.portolan_history().await.unwrap().len();
        let (lines, seen) = observed(sequence.run(&store, 1)).await;
        let line = lines.unwrap().remove(0);
        let folder = seen.iter().any(|seen| names_a_missing_folder(&seen.change));
        if seen.is_empty() || folder || outside(&line) {
            assert!(
                store.main_catalog().await.unwrap() == ledger_rows(dir),
                "seed {seed}: a change that nothing saw: {line}"
            );
            continue;
        }
        let mut documents = Vec::new();
        for change in seen {
            op += 1;
            let owner = change.owner.clone();
            let said = format!("{:?}", change.change);
            let archived = match &change.change {
                Change::Agent(write) => write.id.clone(),
                _ => String::new(),
            };
            let rows = Rows::read(&db(dir), &owner).unwrap();
            let command = change.command(rows.clone());
            if line.contains("error agent_in_use")
                && decide(&owner, &rows, &command).0 != Reply::Refused("agent_in_use".into())
            {
                // No route uses it, so a folder must, which the caller checks.
                assert!(folder_uses(dir, &archived), "seed {seed}: {line}");
                continue;
            }
            match ask(&host, &owner, &op.to_string(), &command).await.unwrap() {
                Reply::Stored(done) => {
                    count.stored += 1;
                    documents.extend(done.documents);
                }
                Reply::Refused(text) => {
                    count.refused += 1;
                    assert!(
                        line.contains(&format!("error {text}")) || constraint(&line),
                        "seed {seed}: refused with {text}: {said}\n{line}"
                    );
                }
                Reply::Settled => panic!("{said}"),
            }
        }
        assert!(
            store.main_catalog().await.unwrap() == ledger_rows(dir),
            "seed {seed}: the rows differ after {line}"
        );
        if capture {
            let history = store.portolan_history().await.unwrap().split_off(history);
            // The folders of a replacement are the caller's.
            let journal: Vec<_> = history
                .into_iter()
                .map(|row| row.projection)
                .filter(|text| {
                    let value: Value = serde_json::from_str(text).unwrap();
                    value["kind"] != "folders"
                })
                .collect();
            assert_eq!(documents, journal, "seed {seed}: {line}");
        }
    }
    count
}

#[tokio::test(flavor = "multi_thread")]
async fn the_actor_answers_like_the_tables_over_random_changes() {
    let (mut stored, mut refused) = (0, 0);
    for seed in 20..28 {
        let count = compare(seed, seed % 2 == 0).await;
        stored += count.stored;
        refused += count.refused;
    }
    println!("{stored} stored, {refused} refused");
    assert!(
        stored > 400 && refused > 100,
        "only {stored} stored and {refused} refused"
    );
}

/// The start fills in what older agents lack. The actor does so with the same
/// rows and IDs.
#[tokio::test(flavor = "multi_thread")]
async fn the_actor_seeds_the_catalog_like_a_start() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    let host = home(dir).await;
    lend(&store, &host).await;
    let before = ledger_rows(dir);

    short_id::seeded(9, store.migrate()).await.unwrap();
    let after = store.main_catalog().await.unwrap();
    assert_ne!(after, before);
    let ids = short_id::seeded(9, async {
        (0..512)
            .map(|_| short_id::mint_m("x")[1..].to_owned())
            .collect::<Vec<_>>()
    })
    .await;
    let mut ids = ids.into_iter();
    for turn in ["first", "second"] {
        for owner in OWNERS {
            let change = Change::Seed { resources: vec![] };
            let rows = Rows::read(&db(dir), owner).unwrap();
            let (mut command, _) = command(owner, rows, change).unwrap();
            for id in &mut command.ids {
                let (prefix, _) = id.split_once('-').unwrap();
                *id = format!("{prefix}{}", ids.next().unwrap());
            }
            assert!(turn == "first" || command.ids.is_empty());
            let op = format!("{turn}-{owner}");
            let reply = ask(&host, owner, &op, &command).await.unwrap();
            assert!(matches!(reply, Reply::Stored(_)), "{reply:?}");
        }
        assert_eq!(ledger_rows(dir), after, "{turn}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_move_waits_for_the_format_and_the_floor() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    let host = home(dir).await;
    let ledger = host.ledger();
    // This release does not write the format, whatever the host records.
    assert!(!ledger_format::WRITES.contains(&FORMAT));
    let refused = store
        .move_catalog(&state(dir), ledger, &floor(dir, u32::MAX))
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "rollback_release_unverified");
    // A later release waits for the host.
    let missing = dir.join("missing.json");
    for path in [missing, floor(dir, FORMAT - 1)] {
        let refused = store
            .move_catalog_for_test(&state(dir), ledger, &path)
            .await
            .unwrap_err();
        assert_eq!(refused.to_string(), "rollback_release_unverified");
    }
    assert!(moved(dir).is_empty());
    assert_eq!(ledger_format::inspect(&state(dir)), LedgerState::Unused);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupted_move_leaves_all_rows_or_none() {
    for (point, stored) in [
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let store = store(dir).await;
        sequence::seed(&store).await.unwrap();
        let before = store.main_catalog().await.unwrap();
        let host = home(dir).await;
        let result = failing_at(point, move_there(&store, &host, dir)).await;
        assert_eq!(result.is_ok(), stored, "{point}: {result:?}");
        assert_eq!(moved(dir).len(), usize::from(stored), "{point}");
        if !stored {
            assert_eq!(ledger_rows(dir), Domain::default(), "{point}");
        }
        move_there(&store, &host, dir).await.unwrap();
        assert_eq!(ledger_rows(dir), before, "{point}");
        let record = moved(dir);
        assert_eq!(record[0].1, before.digest().unwrap());
        // Repeated, it does nothing, and the old rows stay.
        move_there(&store, &host, dir).await.unwrap();
        assert_eq!(store.main_catalog().await.unwrap(), before);
        assert_eq!(ledger_rows(dir), before, "{point}");
        assert_eq!(moved(dir), record, "{point}");
        assert_eq!(
            ledger_format::inspect_as(&state(dir), FORMAT),
            LedgerState::InUse(FORMAT)
        );
    }
}

/// Start a Store and a Home in `dir`, and move.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let store = store(&dir).await;
    // Like a start: it settles a move that was killed.
    store.locate_catalog(Some(state(&dir))).await.unwrap();
    let host = home(&dir).await;
    move_there(&store, &host, &dir).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_move_leaves_all_rows_or_none() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for (point, stored) in [
        ("before the ledger commit", false),
        ("between the first marks", false),
        ("after the mark", false),
        ("after the ledger commit", true),
        ("before the end is noted", true),
        ("between the last marks", true),
        ("after the end is noted", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let first = store(dir).await;
        sequence::seed(&first).await.unwrap();
        first.migrate().await.unwrap();
        let before = first.main_catalog().await.unwrap();
        for kill_at in [point, "never"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&format!("{module}::child"), "--exact", "--ignored"])
                .env(DIR, dir)
                .env(KILL_AT, kill_at)
                .stdout(Stdio::null())
                .status()
                .unwrap();
            let killed = kill_at != "never";
            assert_eq!(status.signal(), killed.then_some(9), "{point}: {status}");
            assert_eq!(status.success(), !killed, "{point}: {status}");
            assert_eq!(first.main_catalog().await.unwrap(), before, "{point}");
            if killed && !stored {
                assert!(moved(dir).is_empty(), "{point}");
                assert_eq!(ledger_rows(dir), Domain::default(), "{point}");
            } else {
                assert_eq!(moved(dir).len(), 1, "{point}");
                assert_eq!(ledger_rows(dir), before, "{point}");
            }
        }
    }
}

fn login(owner: &str) -> ProductUserSession {
    ProductUserSession {
        token_hash: "0".repeat(64),
        session_id: "login".into(),
        user_id: owner.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        created_at_ms: 1,
        expires_at_ms: 4_000_000_000_000,
        last_seen_at_ms: 1,
        user_agent: None,
        passkey_verified_at_ms: None,
        primary_authenticated_at_ms: 1,
        primary_auth_method: None,
        revoked_at_ms: None,
        revoke_reason: None,
        auth_provider_id: Some("cardea".into()),
        auth_issuer: None,
        auth_subject: None,
        auth_sid: None,
        id_token_ciphertext: None,
    }
}

/// The caller's check of the approval runs first, and the actor stores the
/// adoption for exactly the digest that was approved.
#[tokio::test(flavor = "multi_thread")]
async fn a_wider_adoption_needs_its_approval_in_both_places() {
    use crate::store::{policy_profiles::registry::Resource, skills::Skill};
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    store.migrate().await.unwrap();
    let owner = OWNERS[0];
    let skill = Resource::Skill(Skill {
        catalog_id: "upgrade".into(),
        summary: "text".into(),
        triggers: Default::default(),
        runtimes: ["codex".to_owned()].into(),
        agents: None,
        requires: Default::default(),
    });
    let (skill, revision) = store
        .append_resource_revision(owner, &skill, None, false)
        .await
        .unwrap();
    let agent = store.agent(owner, "agt-old").await.unwrap().unwrap();
    let mut set: Vec<Selection> = store
        .agent_resources(owner, "agt-old", 1)
        .await
        .unwrap()
        .into_iter()
        .map(|bound| bound.selection)
        .collect();
    // The agent did not have this Skill.
    set.push(Selection {
        id: skill,
        revision,
        constraints: None,
    });
    let host = home(dir).await;
    lend(&store, &host).await;
    let before = ledger_rows(dir);
    let mut definition = agent.definition;
    definition.skills.push("upgrade".into());
    let change = Change::Agent(Box::new(AgentWrite {
        id: "agt-old".into(),
        name: agent.name,
        definition,
        edit: Some((1, false)),
        generation_key: None,
        slug: None,
        selections: Some(set.clone()),
        private: vec![],
    }));
    let caller = |change: Change| command(owner, Rows::read(&db(dir), owner).unwrap(), change);
    let with = |digest: String| {
        let request = Request {
            purpose: Purpose::AgentPatch {
                admission_revision: 1,
            },
            session: login(owner),
            digest,
            proof: Some("proof".into()),
            proof_expires_ms: Some(4_000_000_000_000),
            registry_revision: Some(1),
            current: Box::new(|| true),
        };
        let change = change.clone();
        authorized(request, async { caller(change) })
    };
    let digest = adoption_digest(owner, "agt-old", 1, &set);
    let none = caller(change.clone()).unwrap_err().to_string();
    assert_eq!(none, "step_up_required");
    let other = with("other".into()).await.unwrap_err().to_string();
    assert_eq!(other, "step_up_required");
    let (command, _) = with(digest.clone()).await.unwrap();
    assert_eq!(command.approval, Some(digest));

    for (op, approval) in [("none", None), ("other", Some("other".to_owned()))] {
        let forged = Command {
            approval,
            ..command.clone()
        };
        let reply = ask(&host, owner, op, &forged).await.unwrap();
        assert_eq!(refused(reply), "step_up_required");
        assert_eq!(ledger_rows(dir), before);
    }
    let reply = ask(&host, owner, "right", &command).await.unwrap();
    assert!(matches!(reply, Reply::Stored(_)), "{reply:?}");
    assert_ne!(ledger_rows(dir), before);
    // Decided on rows that are gone.
    let reply = ask(&host, owner, "again", &command).await.unwrap();
    assert_eq!(refused(reply), "agent_conflict");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_actor_stores_nothing_without_an_import_or_with_other_ids() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    store.migrate().await.unwrap();
    let owner = OWNERS[0];
    let agent = store.agent(owner, "agt-old").await.unwrap().unwrap();
    let host = home(dir).await;
    host.ledger().install_core::<CatalogTables>().unwrap();
    let change = Change::Agent(Box::new(AgentWrite {
        id: "agt-new".into(),
        name: "New".into(),
        definition: agent.definition,
        edit: None,
        generation_key: None,
        slug: None,
        selections: None,
        private: vec![],
    }));
    let bare = Command {
        change: change.clone(),
        ids: vec![],
        approval: None,
    };
    // An empty ledger is not an empty catalog.
    let error = ask(&host, owner, "early", &bare).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("not in this ledger"),
        "{error:#}"
    );
    assert!(Rows::read(&db(dir), owner).is_err());

    lend(&store, &host).await;
    let before = ledger_rows(dir);
    let reply = ask(&host, owner, "bare", &bare).await.unwrap();
    assert_eq!(refused(reply), "missing ID");
    let rows = Rows::read(&db(dir), owner).unwrap();
    let (right, _) = command(owner, rows, change).unwrap();
    let mut wrong = right.clone();
    wrong.ids[0] = "agt-other".into();
    let reply = ask(&host, owner, "wrong", &wrong).await.unwrap();
    assert_eq!(refused(reply), "unexpected ID");
    assert_eq!(ledger_rows(dir), before);
    let reply = ask(&host, owner, "right", &right).await.unwrap();
    assert!(matches!(reply, Reply::Stored(_)), "{reply:?}");
    // Another owner has rows of his own.
    let reply = ask(&host, OWNERS[1], "other", &right).await.unwrap();
    assert!(matches!(reply, Reply::Stored(_)), "{reply:?}");
}

/// What the person saw of the agent, its aliases and its routes must still be
/// so. A repeated operation gives its receipt.
#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_is_refused_after_the_agent_changed() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    store.migrate().await.unwrap();
    let owner = OWNERS[0];
    let agent = store.agent(owner, "agt-old").await.unwrap().unwrap();
    let host = home(dir).await;
    lend(&store, &host).await;
    let route = store.route_revision(owner, "old").await.unwrap();
    let right = Replaced {
        adopt: false,
        source: "agt-old".into(),
        id: "agt-new".into(),
        name: "New".into(),
        slug: "codex-new".into(),
        operation: "replace".into(),
        digest: "digest".into(),
        definition: agent.definition,
        private: vec![],
        staged: vec![],
        selected: Selected {
            routes: vec!["old".into()],
            ..Default::default()
        },
        revision: 1,
        aliases: BTreeMap::new(),
        routes: [("old".to_owned(), route)].into(),
    };
    let change = |change: &Replaced| Change::Replace(Box::new(change.clone()));
    let rows = Rows::read(&db(dir), owner).unwrap();
    let (command, done) = command(owner, rows, change(&right)).unwrap();
    let before = ledger_rows(dir);
    let with = |edit: &dyn Fn(&mut Replaced)| {
        let mut other = right.clone();
        edit(&mut other);
        Command {
            change: change(&other),
            ..command.clone()
        }
    };
    let stale = [
        with(&|it| it.revision = 2),
        with(&|it| it.source = "agt-none".into()),
        with(&|it| it.aliases = [("agt-other".to_owned(), 1)].into()),
        with(&|it| it.routes.clear()),
        with(&|it| it.routes = [("old".to_owned(), route + 1)].into()),
        with(&|it| it.id = "agt-old".into()),
        with(&|it| it.name = "Old".into()),
        with(&|it| it.adopt = true),
    ];
    for (number, command) in stale.iter().enumerate() {
        let op = format!("stale-{number}");
        let reply = ask(&host, owner, &op, command).await.unwrap();
        assert_eq!(refused(reply), "agent_conflict", "{number}");
        assert!(ledger_rows(dir) == before, "{number}");
    }
    let reply = ask(&host, owner, "right", &command).await.unwrap();
    assert_eq!(reply, Reply::Stored(done.clone()));
    let after = ledger_rows(dir);
    assert!(after != before);
    let Reply::Stored(again) = ask(&host, owner, "again", &command).await.unwrap() else {
        panic!("the receipt is gone");
    };
    assert_eq!((again.value, again.documents), (done.value, vec![]));
    let other = with(&|it| it.digest = "other".into());
    let reply = ask(&host, owner, "digest", &other).await.unwrap();
    assert_eq!(refused(reply), "agent_conflict");
    assert!(ledger_rows(dir) == after);
}
