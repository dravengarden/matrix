use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::ledger_format::{self, LedgerState};
use crate::server::{
    capability_exposure::test_support::{OWNER_ID, register},
    doc_translation,
    home_admission_http::startup::{
        Disconnect, OpenedHomeAdmission, netmap_fixture, open_from_config_json, open_with_sessions,
    },
    peer_notices,
    session_context::rollover,
    session_trash, superagent,
};
use crate::store::preferences::{
    PreferenceChange, PreferenceResult,
    faults::failing_at,
    sequence::{self, Sequence},
    skills::SkillsPreferences,
};

mod pins;
mod restart;

const OWNER_KEY: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEYMV9VFi39S4cMH4XRVUja1BSVlK3Mbzk8ZDfRkLeLMECyUBdXRVhXRpCu9oKkQY05oA99a4VuwUtGA8M244fVg";

pub(in crate::server) async fn store(dir: &Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

pub(in crate::server) fn state(dir: &Path) -> PathBuf {
    dir.join("state")
}

/// What the host records once no older release can be activated.
fn floor(dir: &Path) -> PathBuf {
    let path = dir.join("floor.json");
    std::fs::write(&path, r#"{"schema":1,"machine":"test","readerSchema":2}"#).unwrap();
    path
}

pub(in crate::server) async fn open(dir: &Path) -> OpenedHomeAdmission {
    open_with(dir, None).await
}

/// With a Hub, the Home runs the actors of its sessions.
pub(in crate::server) async fn open_with(
    dir: &Path,
    sessions: Option<crate::core::Hub>,
) -> OpenedHomeAdmission {
    let config = json!({
        "schema": "dravengarden.matrix.home-admission/v1", "home_id": "home",
        "state_dir": state(dir), "daily_budget_cap_minor": 10, "owner_keys": [OWNER_KEY],
        "netmap_verifier_keys": [netmap_fixture::pin()],
    });
    let config = serde_json::to_vec(&config).unwrap();
    // Its keys need most of a stack in a debug build. A task starts on an empty
    // one, also when the test is deep in its own calls.
    let opened = async move {
        let disconnect: Disconnect = Arc::new(|_| Ok(()));
        match sessions {
            Some(hub) => open_with_sessions(&config, disconnect, hub).await,
            None => open_from_config_json(&config, disconnect).await,
        }
    };
    tokio::spawn(opened).await.unwrap().unwrap()
}

/// A start on a host that has recorded no floor: nothing moves by itself,
/// whatever this release puts in use.
async fn locate(store: &Store, dir: &Path) {
    store
        .locate_preferences(Some(state(dir)), None)
        .await
        .unwrap();
}

/// The move of a later release, which writes ledger format 2.
async fn move_to(store: &Store, home: &OpenedHomeAdmission, dir: &Path) -> Result<()> {
    let ledger = home.service.ledger().await.unwrap();
    store
        .move_preferences_for_test(&state(dir), &ledger, &floor(dir), commands(&home.service))
        .await
}

async fn connect(store: &Store, home: &OpenedHomeAdmission) {
    let ledger = home.service.ledger().await.unwrap();
    store
        .connect_preferences(&ledger, commands(&home.service))
        .await
        .unwrap();
}

pub(in crate::server) fn rows(path: &Path, query: &str) -> Vec<Vec<String>> {
    let db = Connection::open(path).unwrap();
    let mut query = db.prepare(query).unwrap();
    let columns = query.column_count();
    query
        .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn old_rows(dir: &Path) -> [Vec<Vec<String>>; 2] {
    let path = dir.join("main.sqlite");
    [
        rows(&path, "SELECT * FROM user_preferences ORDER BY 1,2"),
        rows(
            &path,
            "SELECT * FROM user_preference_operations ORDER BY 1,2",
        ),
    ]
}

fn ledger_rows(dir: &Path) -> [Vec<Vec<String>>; 2] {
    let path = state(dir).join("home.sqlite3");
    [
        rows(
            &path,
            "SELECT * FROM core_preferences_documents ORDER BY 1,2",
        ),
        rows(
            &path,
            "SELECT * FROM core_preferences_operations ORDER BY 1,2",
        ),
    ]
}

fn owed(dir: &Path) -> usize {
    let path = state(dir).join("home.sqlite3");
    rows(&path, "SELECT operation FROM core_preferences_owed").len()
}

fn mark(dir: &Path) -> Vec<Vec<String>> {
    rows(
        &dir.join("main.sqlite"),
        "SELECT CAST(revision AS TEXT) FROM user_preference_owners
         WHERE owner_user_id='matrix.preferences'",
    )
}

fn change(scope: &str, expected_revision: i64, changes: Value) -> PreferenceChange {
    PreferenceChange {
        scope: scope.into(),
        expected_revision,
        changes,
    }
}

/// The digests pinned in `sequence` hold the SQL tables to their old answers;
/// this holds the actor to the SQL tables.
#[tokio::test(flavor = "multi_thread")]
async fn the_actor_answers_like_the_tables_over_random_changes() {
    let mut stored = 0;
    for seed in 10..18 {
        let capture = seed % 2 == 0;
        let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (old, new) = (store(old_dir.path()).await, store(new_dir.path()).await);
        for store in [&old, &new] {
            sequence::seed(store, !capture).await.unwrap();
            if capture {
                store
                    .start_capture(|_| Ok(()), |_, value| value, None, false)
                    .await
                    .unwrap();
            }
        }
        locate(&new, new_dir.path()).await;
        let home = open(new_dir.path()).await;
        // Some changes are older than the move, so their receipts move too.
        let (mut for_old, mut for_new) = (Sequence::new(seed), Sequence::new(seed));
        assert_eq!(
            for_old.run(&old, 60).await.unwrap(),
            for_new.run(&new, 60).await.unwrap()
        );
        let frozen = old_rows(new_dir.path());
        move_to(&new, &home, new_dir.path()).await.unwrap();
        assert_eq!(
            sequence::contents(&old).await.unwrap(),
            sequence::contents(&new).await.unwrap()
        );
        let expected = for_old.run(&old, 300).await.unwrap();
        let found = for_new.run(&new, 300).await.unwrap();
        for (expected, found) in expected.iter().zip(&found) {
            assert_eq!(expected, found, "seed {seed}");
        }
        assert_eq!(
            sequence::contents(&old).await.unwrap(),
            sequence::contents(&new).await.unwrap()
        );
        stored += found
            .iter()
            .filter(|line| line.contains(": applied"))
            .count();
        assert_eq!(old_rows(old_dir.path()), ledger_rows(new_dir.path()));
        assert_eq!(
            old_rows(new_dir.path()),
            frozen,
            "the old rows are untouched"
        );
        assert_eq!(owed(new_dir.path()), 0);
    }
    assert!(stored > 200, "only {stored} changes");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_moves_before_older_releases_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store, true).await.unwrap();
    locate(&store, dir).await;
    let home = open(dir).await;
    connect(&store, &home).await;
    assert!(mark(dir).is_empty());
    let ledger = home.service.ledger().await.unwrap();
    for text in ["", r#"{"schema":1,"readerSchema":1}"#] {
        let path = dir.join("other-floor.json");
        std::fs::write(&path, text).unwrap();
        let refused = store
            .move_preferences_for_test(&state(dir), &ledger, &path, commands(&home.service))
            .await
            .unwrap_err();
        assert_eq!(refused.to_string(), "rollback_release_unverified");
        assert!(mark(dir).is_empty());
    }
    let applied = store
        .update_preferences(
            OWNER_ID,
            "after",
            &change("about", 0, json!({"usage_order":["a"]})),
        )
        .await
        .unwrap();
    assert!(matches!(applied, PreferenceResult::Applied(_)));
}

/// The whole switch is one entry in `WRITES`, once the host has the floor.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_moves_exactly_what_this_release_puts_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let first = store(dir).await;
    sequence::seed(&first, true).await.unwrap();
    let before = sequence::contents(&first).await.unwrap();
    drop(first);
    for _ in 0..2 {
        let store = store(dir).await;
        store
            .locate_preferences(Some(state(dir)), Some(floor(dir)))
            .await
            .unwrap();
        let home = open(dir).await;
        connect(&store, &home).await;
        let switched = ledger_format::WRITES.contains(&ledger_format::PREFERENCES);
        assert_eq!(!mark(dir).is_empty(), switched);
        let used = if switched {
            LedgerState::InUse(ledger_format::PREFERENCES)
        } else {
            LedgerState::Unused
        };
        assert_eq!(ledger_format::inspect(&state(dir)), used);
        assert_eq!(sequence::contents(&store).await.unwrap(), before);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupted_move_is_undone_or_finished_by_what_the_ledger_has() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let first = store(dir).await;
    sequence::seed(&first, true).await.unwrap();
    locate(&first, dir).await;
    let home = open(dir).await;
    let before = sequence::contents(&first).await.unwrap();
    let rows_before = old_rows(dir);

    let failed = failing_at("before the ledger commit", move_to(&first, &home, dir)).await;
    assert!(failed.is_err());
    assert!(mark(dir).is_empty());
    assert_eq!(sequence::contents(&first).await.unwrap(), before);

    // The process ended there instead: the next start finds only the mark.
    first
        .execute_for_test("INSERT INTO user_preference_owners VALUES('matrix.preferences',1)")
        .await
        .unwrap();
    assert!(first.preferences(OWNER_ID, "about").await.is_err());
    let next = store(dir).await;
    locate(&next, dir).await;
    assert!(mark(dir).is_empty());
    assert_eq!(sequence::contents(&next).await.unwrap(), before);

    // A lost answer of the ledger does not undo its commit.
    failing_at("after the ledger commit", move_to(&next, &home, dir))
        .await
        .unwrap();
    assert_eq!(mark(dir), [["2"]]);
    assert_eq!(sequence::contents(&next).await.unwrap(), before);
    // Moving again changes nothing.
    move_to(&next, &home, dir).await.unwrap();

    // The mark is missing or behind, as after a crash or an older backup.
    for statement in [
        "UPDATE user_preference_owners SET revision=1 WHERE owner_user_id='matrix.preferences'",
        "DELETE FROM user_preference_owners WHERE owner_user_id='matrix.preferences'",
    ] {
        next.execute_for_test(statement).await.unwrap();
        let restarted = store(dir).await;
        locate(&restarted, dir).await;
        assert_eq!(mark(dir), [["2"]]);
        assert_eq!(sequence::contents(&restarted).await.unwrap(), before);
    }
    assert_eq!(old_rows(dir), rows_before);
    assert_eq!(ledger_rows(dir), rows_before);
}

/// Only the ledger of the move can say how it ended. Without it the mark stays, and
/// neither the old rows nor empty ones answer.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_move_without_its_ledger_leaves_the_preferences_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    // A new installation has neither a ledger nor a mark.
    let first = store(dir).await;
    locate(&first, dir).await;
    assert!(!state(dir).exists());
    sequence::seed(&first, true).await.unwrap();
    let home = open(dir).await;
    move_to(&first, &home, dir).await.unwrap();
    let before = sequence::contents(&first).await.unwrap();
    first
        .execute_for_test(
            "UPDATE user_preference_owners SET revision=1 WHERE owner_user_id='matrix.preferences'",
        )
        .await
        .unwrap();
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    drop((first, home));
    super::super::library::tests::gone(&runtime).await;

    let (ledger, away) = (state(dir), dir.join("away"));
    std::fs::rename(&ledger, &away).unwrap();
    let refused = async || {
        let next = store(dir).await;
        locate(&next, dir).await;
        let error = next.preferences(OWNER_ID, "about").await.unwrap_err();
        assert!(
            format!("{error:#}").starts_with("preferences unavailable: "),
            "{error:#}"
        );
        let edit = change("about", 0, json!({"usage_order":["a"]}));
        assert!(
            next.update_preferences(OWNER_ID, "new", &edit)
                .await
                .is_err()
        );
        assert_eq!(mark(dir), [["1"]]);
        next
    };
    let next = refused().await;
    // The Home creates an empty ledger there, and the Store looks again.
    let home = open(dir).await;
    connect(&next, &home).await;
    assert!(next.preferences(OWNER_ID, "about").await.is_err());
    assert_eq!(mark(dir), [["1"]]);
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    drop((next, home));
    super::super::library::tests::gone(&runtime).await;
    drop(refused().await);
    std::fs::write(ledger.join("home.sqlite3"), b"damaged".repeat(1000)).unwrap();
    drop(refused().await);

    std::fs::remove_dir_all(&ledger).unwrap();
    std::fs::rename(&away, &ledger).unwrap();
    let next = store(dir).await;
    locate(&next, dir).await;
    assert_eq!(mark(dir), [["2"]]);
    assert_eq!(sequence::contents(&next).await.unwrap(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_domain_is_read_before_the_home_opens_and_written_after() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let first = store(dir).await;
    sequence::seed(&first, true).await.unwrap();
    locate(&first, dir).await;
    let home = open(dir).await;
    move_to(&first, &home, dir).await.unwrap();
    let edit = change("about", 0, json!({"usage_order":["a"]}));
    let applied = first
        .update_preferences(OWNER_ID, "edit", &edit)
        .await
        .unwrap();
    let before = sequence::contents(&first).await.unwrap();
    drop((home, first));

    let next = store(dir).await;
    // Without this step the rows left behind must not answer.
    assert!(next.preferences(OWNER_ID, "about").await.is_err());
    assert!(next.superagent_owners().await.is_err());
    assert!(next.preference_receipt(OWNER_ID, "edit").await.is_err());
    assert!(
        next.update_preferences(OWNER_ID, "edit", &edit)
            .await
            .is_err()
    );
    locate(&next, dir).await;
    assert_eq!(sequence::contents(&next).await.unwrap(), before);
    let more = change("about", 1, json!({"usage_order":["b"]}));
    assert!(
        next.update_preferences(OWNER_ID, "more", &more)
            .await
            .is_err()
    );
    // A receipt needs no write.
    assert_eq!(
        next.update_preferences(OWNER_ID, "edit", &edit)
            .await
            .unwrap(),
        applied
    );
    let home = open(dir).await;
    connect(&next, &home).await;
    assert!(matches!(
        next.update_preferences(OWNER_ID, "more", &more).await.unwrap(),
        PreferenceResult::Applied(value) if value.revision == 2
    ));
}

/// The ledger has the change, and the main Store not yet its approval and its
/// audit row.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_cut_off_between_both_databases_is_completed_once() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let first = store(dir).await;
    sequence::seed(&first, false).await.unwrap();
    first
        .start_capture(|_| Ok(()), |_, value| value, None, false)
        .await
        .unwrap();
    let history = first.portolan_history().await.unwrap().len();
    locate(&first, dir).await;
    let home = open(dir).await;
    move_to(&first, &home, dir).await.unwrap();
    let owner = sequence::OWNERS[0];
    let wider = change("trash", 0, json!({"retention_days":1}));
    let cut = failing_at(
        "before the main commit",
        first.approved_preferences_for_test(owner, "wider", &wider),
    )
    .await;
    assert!(cut.is_err());
    assert_eq!(owed(dir), 1);
    assert_eq!(first.portolan_history().await.unwrap().len(), history);
    let read = |store: Store| async move {
        let value = store.preferences(owner, "trash").await.unwrap().unwrap();
        value.values["retention_days"].clone()
    };
    assert_eq!(read(first.clone()).await, 1);
    drop((home, first));

    // Portolan compares its history with the preferences at start.
    let next = store(dir).await;
    locate(&next, dir).await;
    next.start_capture(|_| Ok(()), |_, value| value, None, false)
        .await
        .unwrap();
    assert_eq!(next.portolan_history().await.unwrap().len(), history + 1);
    let home = open(dir).await;
    connect(&next, &home).await;
    assert_eq!(owed(dir), 0);
    assert_eq!(next.portolan_history().await.unwrap().len(), history + 1);
    let approvals = "SELECT operation_id FROM portolan_approvals";
    assert_eq!(rows(&dir.join("main.sqlite"), approvals), [["wider"]]);

    // Within one process the next write completes it.
    let narrower = change("trash", 1, json!({"retention_days":2}));
    let wider = change("trash", 2, json!({"retention_days":1}));
    next.update_preferences(owner, "narrower", &narrower)
        .await
        .unwrap();
    let cut = failing_at(
        "before the main commit",
        next.approved_preferences_for_test(owner, "wider-2", &wider),
    )
    .await;
    assert!(cut.is_err());
    let repeated = next
        .approved_preferences_for_test(owner, "wider-2", &wider)
        .await
        .unwrap();
    // Another confirmation is another request, as with the tables.
    assert_eq!(repeated, PreferenceResult::Invalid("operation_reused"));
    assert_eq!(owed(dir), 0);
    assert_eq!(rows(&dir.join("main.sqlite"), approvals).len(), 2);
    assert_eq!(read(next).await, 1);
}

/// A caller that goes away in the middle leaves the change done or not done,
/// and the next write sees which.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_request_leaves_no_half_change() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    sequence::seed(&store, false).await.unwrap();
    locate(&store, dir).await;
    let home = open(dir).await;
    move_to(&store, &home, dir).await.unwrap();
    let owner = sequence::OWNERS[0];
    for step in 0..40_u64 {
        let current = store.preferences(owner, "trash").await.unwrap().unwrap();
        let days = 1 + (current.values["retention_days"].as_i64().unwrap() + 7) % 300;
        let edit = change("trash", current.revision, json!({"retention_days": days}));
        let operation = format!("dropped-{step}");
        let _ = tokio::time::timeout(
            std::time::Duration::from_micros(step * 250),
            store.approved_preferences_for_test(owner, &operation, &edit),
        )
        .await;
    }
    // A turn whose caller has gone may still be committing.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let current = store.preferences(owner, "about").await.unwrap().unwrap();
    let last = change("about", current.revision, json!({"usage_order":["z"]}));
    let last = store
        .update_preferences(owner, "last", &last)
        .await
        .unwrap();
    assert!(matches!(last, PreferenceResult::Applied(_)));
    assert_eq!(owed(dir), 0);
    let changes = rows(
        &state(dir).join("home.sqlite3"),
        "SELECT operation FROM core_preferences_operations WHERE operation LIKE 'dropped-%' ORDER BY 1",
    );
    let approvals = rows(
        &dir.join("main.sqlite"),
        "SELECT operation_id FROM portolan_approvals WHERE operation_id LIKE 'dropped-%' ORDER BY 1",
    );
    let revision = store
        .preferences(owner, "trash")
        .await
        .unwrap()
        .unwrap()
        .revision;
    assert_eq!(usize::try_from(revision).unwrap(), changes.len());
    // Lowering the retention needed an approval; each one has its change.
    assert!(approvals.iter().all(|approval| changes.contains(approval)));
}

/// The Session supervisor writes without receipts, and forgets sessions.
#[tokio::test(flavor = "multi_thread")]
async fn supervisor_choices_are_the_same_in_both_places() {
    let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (old, new) = (store(old_dir.path()).await, store(new_dir.path()).await);
    let owner = sequence::OWNERS[0];
    locate(&new, new_dir.path()).await;
    let home = open(new_dir.path()).await;
    let mut answers = Vec::new();
    for store in [&old, &new] {
        sequence::seed(store, true).await.unwrap();
        for id in ["kept", "deleted", "gone"] {
            store
                .execute_for_test(&format!(
                    "INSERT INTO sessions(id,provider,machine_id,cwd,title,status,origin,owner_user_id)
                     VALUES ('{id}','codex','hawk','/tmp','{id}','idle','web','{owner}')"
                ))
                .await
                .unwrap();
        }
        store
            .set_session_supervisor_opt_in(owner, "kept", true)
            .await
            .unwrap();
        if std::ptr::eq(store, &new) {
            move_to(store, &home, new_dir.path()).await.unwrap();
        }
        let mut found = Vec::new();
        for (session, enabled) in [
            ("deleted", true),
            ("gone", true),
            ("orphan", true),
            ("kept", true),
            ("gone", false),
            ("gone", true),
            ("not/valid", true),
        ] {
            let answer = store
                .set_session_supervisor_opt_in_with_revision(owner, session, enabled)
                .await
                .map_err(|error| error.to_string());
            found.push(format!("{answer:?}"));
        }
        let all = store.all_session_supervisor_opt_ins_with_revisions();
        found.push(format!("{:?}", all.await.unwrap()));
        store.delete_session("deleted").await.unwrap();
        let all = store.all_session_supervisor_opt_ins_with_revisions();
        found.push(format!("{:?}", all.await.unwrap()));
        for _ in 0..2 {
            let pruned = store.prune_orphaned_session_supervisor_opt_ins().await;
            found.push(format!("{:?}", pruned.unwrap()));
        }
        for count in 0..512 {
            let filled = store
                .set_session_supervisor_opt_in(owner, &format!("s-{count}"), true)
                .await;
            if let Err(error) = filled {
                found.push(format!("{count} {error}"));
            }
        }
        found.extend(sequence::contents(store).await.unwrap());
        found.push(format!(
            "{:?}",
            store.preferences(owner, "session_supervisor").await
        ));
        answers.push(found);
    }
    assert!(answers[0].iter().any(|answer| answer.contains("_limit")));
    assert_eq!(answers[0], answers[1]);
    assert_eq!(old_rows(old_dir.path())[0], ledger_rows(new_dir.path())[0]);
}

/// Everything a preference decides about agent work, Claude's included.
async fn decisions(state: &Arc<crate::server::AppState>) -> Vec<(&'static str, Value)> {
    let store = state.store.as_ref().unwrap();
    let mut found = Vec::new();
    for provider in ["claude-code", "codex", "claude-deepseek"] {
        let mut meta = session_meta(state);
        meta.provider = provider.into();
        found.push((
            "context_rollover",
            json!(rollover::effective_policy(state, &meta).await),
        ));
    }
    let skills = match store.preferences(OWNER_ID, "skills").await {
        Ok(stored) => SkillsPreferences::decode(&stored.unwrap()),
        Err(error) => Err(error),
    };
    found.push((
        "skills.review",
        json!(skills.as_ref().ok().map(|skills| &skills.review)),
    ));
    found.push((
        "skills.delegation",
        json!(skills.as_ref().ok().map(|skills| &skills.delegation)),
    ));
    found.push((
        "superagent.settings",
        json!(superagent::settings(state, OWNER_ID).await.ok()),
    ));
    found.push((
        "superagent.restricted",
        json!(
            superagent::restricted(state, &session_meta(state))
                .await
                .ok()
        ),
    ));
    found.push((
        "superagent.owners",
        json!(store.superagent_owners().await.ok()),
    ));
    let opted_in = store
        .session_supervisor_opt_in(OWNER_ID, "coordinator")
        .await;
    let all_opted_in = store.all_session_supervisor_opt_ins().await;
    found.push(("supervisor.session", json!(opted_in.ok())));
    found.push(("supervisor.sessions", json!(all_opted_in.ok())));
    let ceilings = store.p10_authoritative_ceilings(OWNER_ID).await;
    found.push((
        "p10_ceilings",
        json!(ceilings.ok().map(|limits| format!("{limits:?}"))),
    ));
    let budgets = store.p10_owner_admission_metrics_at(OWNER_ID, 1).await;
    found.push((
        "p10_budgets",
        json!(budgets.ok().map(|limits| format!("{limits:?}"))),
    ));
    let owner = OWNER_ID.to_owned();
    let days = session_trash::retention_days(state, &mut Default::default(), Some(&owner)).await;
    found.push(("trash", json!(days)));
    let translation = doc_translation::load_preferences(state, OWNER_ID).await;
    found.push((
        "doc_translation",
        json!(translation.enabled.then_some(translation)),
    ));
    found
}

fn session_meta(state: &crate::server::AppState) -> crate::core::SessionMeta {
    state.hub.session_info("coordinator").unwrap().meta
}

/// One case per preference: the stored choice has an effect, has exactly the
/// same effect from the ledger, and a lost ledger takes the closed path and
/// neither the default nor the old row.
#[tokio::test(flavor = "multi_thread")]
async fn each_preference_decides_the_same_and_closes_when_unreadable() {
    let skills = crate::store::preferences::skills::defaults();
    let mut review = skills["review"].clone();
    review["rounds"]["high_max"] = json!(1);
    let mut delegation = skills["delegation"].clone();
    delegation["default_max_parallel"] = json!(1);
    let binding = json!({"values":{"configuration":{"sources":[],"sessions":{},"projects":{"p":{
        "profile":"global","coordinator":"coordinator","preset":"fable-max","mode":"observe",
        "max_followups":2,"learning":false}}}}});
    for (name, scope, values, affected) in [
        (
            "renewal off",
            "context_rollover",
            json!({"enabled":false,"min_context_tokens":80_000,"idle_minutes":{}}),
            "context_rollover",
        ),
        (
            "renewal size",
            "context_rollover",
            json!({"enabled":true,"min_context_tokens":123_456,"idle_minutes":{}}),
            "context_rollover",
        ),
        (
            "renewal pause",
            "context_rollover",
            json!({"enabled":true,"min_context_tokens":80_000,"idle_minutes":{"claude-code":17}}),
            "context_rollover",
        ),
        (
            "renewal never",
            "context_rollover",
            json!({"enabled":true,"min_context_tokens":80_000,"idle_minutes":{"claude-code":null}}),
            "context_rollover",
        ),
        (
            "review models",
            "skills",
            json!({"review":review}),
            "skills.review",
        ),
        (
            "delegation models",
            "skills",
            json!({"delegation":delegation}),
            "skills.delegation",
        ),
        (
            "supervision",
            "superagent",
            binding["values"].clone(),
            "superagent.settings",
        ),
        (
            "coordinator role",
            "superagent",
            binding["values"].clone(),
            "superagent.restricted",
        ),
        (
            "wake scan",
            "superagent",
            binding["values"].clone(),
            "superagent.owners",
        ),
        (
            "supervised session",
            "session_supervisor",
            json!({"sessions":{"coordinator":true}}),
            "supervisor.session",
        ),
        (
            "supervised sessions",
            "session_supervisor",
            json!({"sessions":{"coordinator":true,"other":false}}),
            "supervisor.sessions",
        ),
        (
            "admission limits",
            "p10_ceilings",
            json!({"max_depth":2,"max_slots":1}),
            "p10_ceilings",
        ),
        (
            "admission budgets",
            "p10_budgets",
            json!({"windows":[{"pool":"claude","limit_amount":5,"window_id":"w"}]}),
            "p10_budgets",
        ),
        ("trash", "trash", json!({"retention_days":200}), "trash"),
        (
            "translation",
            "doc_translation",
            json!({"enabled":true,"model":"gpt-6-luna","reasoning_effort":"medium"}),
            "doc_translation",
        ),
    ] {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        register(&state.hub, "coordinator", "claude-code", false);
        let store = state.store.as_ref().unwrap();
        store
            .execute_for_test(
                "INSERT INTO machines(id, display_name, connection_mode, platform, architecture, status, public_key, connection_epoch) \
                 VALUES ('hawk-t', 'Hawk', 'outbound_wss', 'linux', 'x86_64', 'online', 'ssh-ed25519 AAAA', 'ep-1')",
            )
            .await
            .unwrap();
        let of = |all: &[(&str, Value)]| -> Vec<Value> {
            let chosen = all.iter().filter(|(key, _)| *key == affected);
            chosen.map(|(_, value)| value.clone()).collect()
        };
        let default = decisions(state).await;
        let document = json!({"scope":scope,"revision":3,"values":values}).to_string();
        store
            .execute_for_test(&format!(
                "INSERT INTO user_preferences VALUES('{OWNER_ID}','{scope}','{document}')"
            ))
            .await
            .unwrap();
        let before = decisions(state).await;
        assert_ne!(of(&before), of(&default), "{name} has no effect");

        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        locate(store, dir).await;
        let home = open(dir).await;
        move_to(store, &home, dir).await.unwrap();
        // Only the ledger may answer now.
        store
            .execute_for_test("DELETE FROM user_preferences")
            .await
            .unwrap();
        assert_eq!(decisions(state).await, before, "{name}");

        drop(home);
        std::fs::remove_file(state_file(dir)).unwrap();
        store.locate_preferences(None, None).await.unwrap();
        for (key, value) in decisions(state).await {
            assert_eq!(value, Value::Null, "{name}: {key} must close");
        }
        let edit = change("about", 0, json!({"usage_order":["a"]}));
        assert!(
            store
                .update_preferences(OWNER_ID, "lost", &edit)
                .await
                .is_err()
        );
    }
}

fn state_file(dir: &Path) -> PathBuf {
    state(dir).join("home.sqlite3")
}
