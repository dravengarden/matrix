//! The main Store and the ledger put back from different backups. Nothing
//! answers from either until a person has chosen, and no choice takes away an
//! Agent that a session is bound to.
use super::{
    served::{move_to_home, started},
    *,
};
use crate::{
    server::home_admission_http::startup::OpenedHomeAdmission,
    store::{
        DomainPlace,
        agents::home::{restored::Keep, rows::PAST},
        fixtures::session,
    },
};

mod orders;

const OWNER: &str = OWNERS[0];
const CODE: &str = "catalog_differs_after_restore";

fn files(dir: &Path) -> [PathBuf; 2] {
    [dir.join("main.sqlite"), state(dir).join("home.sqlite3")]
}

/// A consistent copy of both, as a backup makes it.
fn backup(dir: &Path, name: &str) {
    let to = dir.join(name);
    std::fs::create_dir(&to).unwrap();
    for file in files(dir) {
        let copy = to.join(file.file_name().unwrap());
        Connection::open(&file)
            .unwrap()
            .execute("VACUUM INTO ?", [copy.to_str().unwrap()])
            .unwrap();
    }
}

fn restore(dir: &Path, main: Option<&str>, ledger: Option<&str>) {
    for (file, from) in files(dir).into_iter().zip([main, ledger]) {
        let Some(from) = from else { continue };
        for end in ["", "-wal", "-shm"] {
            let mut path = file.clone().into_os_string();
            path.push(end);
            let _ = std::fs::remove_file(path);
        }
        std::fs::copy(dir.join(from).join(file.file_name().unwrap()), &file).unwrap();
    }
}

/// A start as the Controller does it. A catalog that is refused does not stop
/// it.
async fn start(dir: &Path) -> (Store, OpenedHomeAdmission) {
    std::fs::create_dir_all(state(dir)).unwrap();
    let store = Store::connect(&main_store(dir), dir.join("artifacts"))
        .await
        .unwrap();
    store.observe_origin(state(dir)).await.unwrap();
    store.migrate().await.unwrap();
    store.locate_catalog(Some(state(dir))).await.unwrap();
    let home = crate::server::principal::tests::open(dir).await;
    let ledger = home.service.ledger().await.unwrap();
    let connected = Box::pin(store.connect_catalog(&ledger, commands(&home.service))).await;
    if store.catalog_difference().await.unwrap().is_none() {
        connected.unwrap();
    }
    (store, home)
}

async fn create(store: &Store, name: &str) -> String {
    let like = store.agent(OWNER, "agt-old").await.unwrap().unwrap();
    let created = store.create_agent(OWNER, name, &like.definition, None);
    let id = created.await.unwrap();
    assert!(store.agent(OWNER, &id).await.unwrap().is_some());
    id
}

async fn bind(store: &Store, agent: &str) {
    store.insert_session(&session("bound")).await.unwrap();
    let bound = format!(
        "UPDATE session_agents SET agent_id='{agent}',agent_revision=1 WHERE session_id='bound'"
    );
    store.execute_for_test(&bound).await.unwrap();
}

/// Backup `early`, then a new Agent, then backup `late`.
async fn two_backups(dir: &Path, bound: bool) -> String {
    let first = store(dir).await;
    sequence::seed(&first).await.unwrap();
    first.migrate().await.unwrap();
    let home = started(dir, &first).await;
    backup(dir, "before");
    move_to_home(dir, &first, &home).await;
    backup(dir, "early");
    let agent = create(&first, "new").await;
    if bound {
        bind(&first, &agent).await;
    }
    backup(dir, "late");
    drop((first, home));
    agent
}

/// Nobody gets an answer, and nothing changes the catalog.
async fn is_refused(store: &Store) -> Value {
    let like = definition();
    let answers = [
        store.agent(OWNER, "agt-old").await.map(drop),
        store.agents(OWNER).await.map(drop),
        store.pinned_profiles(OWNER, "agt-old", 1).await.map(drop),
        store
            .reserve_head_policy("session", OWNER, "agt-old", 1, &[])
            .await,
        store
            .create_agent(OWNER, "refused", &like, None)
            .await
            .map(drop),
    ];
    for answer in answers {
        let error = answer.unwrap_err();
        // What a refused prompt shows.
        assert_eq!(error.root_cause().to_string(), CODE);
        assert!(error.to_string().contains("home-domains"), "{error}");
    }
    store.catalog_difference().await.unwrap().unwrap()
}

fn definition() -> crate::store::reader_floor::AgentRevision {
    serde_json::from_value(json!({
        "runtime": "codex", "backend_id": "codex.openai", "account_id": "a",
        "model": "m", "effort": "low", "override_policy": {}, "placement": {},
        "tools": [], "mcp_bindings": [], "skills": [], "budgets": {},
        "concurrency": 1, "roles": [], "unattended_eligible": false
    }))
    .unwrap()
}

async fn settle(
    store: &Store,
    home: &OpenedHomeAdmission,
    keep: Keep,
    accept: &Value,
) -> Result<()> {
    let ledger = home.service.ledger().await.unwrap();
    let accept = accept.as_str().unwrap();
    Box::pin(store.settle_catalog(&ledger, keep, accept)).await
}

fn names(list: &Value) -> Vec<&str> {
    let list = list.as_array().unwrap();
    list.iter()
        .map(|one| one["name"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_ledger_takes_no_agent_away() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let agent = two_backups(dir, true).await;
    restore(dir, None, Some("early"));
    let (main, ledger) = (
        store(dir).await.main_catalog().await.unwrap(),
        ledger_rows(dir),
    );
    for _ in 0..2 {
        let (store, home) = start(dir).await;
        let difference = is_refused(&store).await;
        assert_eq!(names(&difference["home"]["loses"]["agents"]), ["new"]);
        assert_eq!(difference["home"]["loses"]["bound_sessions"], 1);
        assert_eq!(names(&difference["main"]["loses"]["agents"]), [""; 0]);
        assert_eq!(difference["main"]["loses"]["bound_sessions"], 0);
        // Neither without having seen it, nor against a session.
        let blind = settle(&store, &home, Keep::Main, &json!("x")).await;
        assert!(blind.unwrap_err().to_string().contains("look at them"));
        let error = settle(&store, &home, Keep::Home, &difference["accept"]).await;
        let error = error.unwrap_err().to_string();
        assert!(error.contains("1 sessions are bound"), "{error}");
        assert!(store.main_catalog().await.unwrap() == main);
        assert!(ledger_rows(dir) == ledger);
        is_refused(&store).await;
    }
    let (store, home) = start(dir).await;
    let difference = is_refused(&store).await;
    settle(&store, &home, Keep::Main, &difference["accept"])
        .await
        .unwrap();
    assert_eq!(store.catalog_domain_place().await, DomainPlace::Main);
    assert!(store.catalog_difference().await.unwrap().is_none());
    assert!(store.main_catalog().await.unwrap() == main);
    assert_eq!(ledger_rows(dir), Domain::default());
    assert!(store.agent(OWNER, &agent).await.unwrap().is_some());
    // It can move again, and stays so.
    move_to_home(dir, &store, &home).await;
    create(&store, "later").await;
    drop((store, home));
    let (store, _home) = start(dir).await;
    assert_eq!(store.catalog_domain_place().await, DomainPlace::Home);
    assert!(store.main_catalog().await.unwrap() == ledger_rows(dir));
    assert!(store.agent(OWNER, &agent).await.unwrap().is_some());
}

/// A start that finds an older main Store and follows the ledger by itself.
async fn follows(dir: &Path) -> (Store, OpenedHomeAdmission) {
    let ledger = ledger_rows(dir);
    let (store, home) = start(dir).await;
    assert!(store.catalog_difference().await.unwrap().is_none());
    assert!(ledger_rows(dir) == ledger);
    assert!(store.main_catalog().await.unwrap() == ledger);
    (store, home)
}

async fn asks(dir: &Path) {
    let (store, _home) = start(dir).await;
    is_refused(&store).await;
}

/// The backup copies the main Store first and the ledger after it.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_between_the_two_copies_of_a_backup_needs_no_person() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let first = store(dir).await;
    sequence::seed(&first).await.unwrap();
    first.migrate().await.unwrap();
    let home = started(dir, &first).await;
    move_to_home(dir, &first, &home).await;
    create(&first, "earlier").await;
    bind(&first, "agt-old").await;
    backup(dir, "main");
    let agent = create(&first, "between").await;
    backup(dir, "ledger");
    create(&first, "after both").await;
    drop((first, home));
    restore(dir, Some("main"), Some("ledger"));
    let (store, home) = follows(dir).await;
    assert!(store.agent(OWNER, &agent).await.unwrap().is_some());
    let next = create(&store, "after both").await;
    drop((store, home));
    let (store, _home) = follows(dir).await;
    assert!(store.agent(OWNER, &next).await.unwrap().is_some());
}

/// The ledger remembers a limited number of writes. A copy from before them
/// is no longer known to be older.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_older_than_all_remembered_writes_asks_a_person() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let first = store(dir).await;
    sequence::seed(&first).await.unwrap();
    first.migrate().await.unwrap();
    let home = started(dir, &first).await;
    move_to_home(dir, &first, &home).await;
    let known = || {
        let count = "SELECT count(*) FROM core_catalog_past WHERE owner=?";
        let count = db(dir).query_row(count, [OWNER], |row| row.get::<_, i64>(0));
        count.unwrap()
    };
    backup(dir, "early");
    for number in known()..PAST {
        create(&first, &format!("agent {number}")).await;
    }
    backup(dir, "full");
    create(&first, "one more").await;
    assert_eq!(known(), PAST);
    backup(dir, "late");
    drop((first, home));
    restore(dir, Some("early"), Some("full"));
    drop(follows(dir).await);
    restore(dir, Some("early"), Some("late"));
    asks(dir).await;
}

/// Rows that are equal to an earlier state, but were written later. The older
/// ledger lacks that write.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_rows_at_a_later_time_are_not_taken_for_older() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    two_backups(dir, false).await;
    restore(dir, Some("early"), None);
    let later = "UPDATE agent_api_operations SET request_hash='a-later-write' \
         WHERE owner_user_id='matrix.moved' AND operation_id LIKE 'catalog:%'";
    let changed = Connection::open(dir.join("main.sqlite"))
        .unwrap()
        .execute(later, []);
    assert!(changed.unwrap() > 0);
    asks(dir).await;
    // With the write that made them they are older.
    restore(dir, Some("early"), None);
    drop(follows(dir).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_main_store_gets_the_newer_agents_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let agent = two_backups(dir, true).await;
    restore(dir, Some("early"), None);
    let (store, home) = follows(dir).await;
    assert!(store.agent(OWNER, &agent).await.unwrap().is_some());
    create(&store, "later").await;
    drop((store, home));
    drop(follows(dir).await);
}

/// From before the move it does not know any write of the ledger.
#[tokio::test(flavor = "multi_thread")]
async fn a_main_store_from_before_the_move_asks_a_person() {
    let from = "before";
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let agent = two_backups(dir, true).await;
    // So that the witness knows both files.
    drop(start(dir).await);
    restore(dir, Some(from), None);
    let ledger = ledger_rows(dir);
    let (store, home) = start(dir).await;
    let difference = is_refused(&store).await;
    assert_eq!(difference["files"]["main"]["status"], "restored", "{from}");
    assert_eq!(names(&difference["home"]["loses"]["agents"]), [""; 0]);
    assert_eq!(names(&difference["main"]["loses"]["agents"]), ["new"]);
    settle(&store, &home, Keep::Home, &difference["accept"])
        .await
        .unwrap();
    assert!(ledger_rows(dir) == ledger, "{from}");
    assert!(store.main_catalog().await.unwrap() == ledger, "{from}");
    assert!(store.agent(OWNER, &agent).await.unwrap().is_some());
    create(&store, "later").await;
    drop((store, home));
    let (store, _home) = start(dir).await;
    assert!(store.catalog_difference().await.unwrap().is_none());
    assert!(store.main_catalog().await.unwrap() == ledger_rows(dir));
}

/// A person may give up an Agent that nothing uses, after having seen its name.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_without_sessions_is_lost_only_by_choice() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let agent = two_backups(dir, false).await;
    restore(dir, None, Some("early"));
    let (store, home) = start(dir).await;
    let difference = is_refused(&store).await;
    assert_eq!(names(&difference["home"]["loses"]["agents"]), ["new"]);
    settle(&store, &home, Keep::Home, &difference["accept"])
        .await
        .unwrap();
    assert!(store.agent(OWNER, &agent).await.unwrap().is_none());
    assert!(store.main_catalog().await.unwrap() == ledger_rows(dir));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_from_before_the_move_is_lost_until_a_person_chooses() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let agent = two_backups(dir, true).await;
    restore(dir, None, Some("before"));
    let (store, home) = start(dir).await;
    assert_eq!(store.catalog_domain_place().await, DomainPlace::Lost);
    assert!(store.agents(OWNER).await.is_err());
    let difference = store.catalog_difference().await.unwrap().unwrap();
    let to_home = settle(&store, &home, Keep::Home, &difference["accept"]).await;
    assert!(to_home.is_err());
    settle(&store, &home, Keep::Main, &difference["accept"])
        .await
        .unwrap();
    assert!(store.agent(OWNER, &agent).await.unwrap().is_some());
    drop((store, home));
    let (store, _home) = start(dir).await;
    assert_eq!(store.catalog_domain_place().await, DomainPlace::Main);
    assert!(store.agent(OWNER, &agent).await.unwrap().is_some());
}

/// Both from one backup, also from an old one, need no person.
#[tokio::test(flavor = "multi_thread")]
async fn both_files_from_one_backup_belong_together() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let agent = two_backups(dir, true).await;
    for (from, has) in [("early", false), ("late", true)] {
        restore(dir, Some(from), Some(from));
        let (store, home) = start(dir).await;
        assert!(store.catalog_difference().await.unwrap().is_none());
        let found = store.agent(OWNER, &agent).await.unwrap();
        assert_eq!(found.is_some(), has, "{from}");
        drop((store, home));
    }
}
