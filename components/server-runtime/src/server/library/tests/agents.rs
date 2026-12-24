//! Replacing and archiving an Agent whose folders are in the library.
use std::os::unix::process::ExitStatusExt as _;

use ::futures::future::BoxFuture;
use tokio::sync::oneshot;

use super::{folders::ledger_folders, *};
use crate::{
    server::catalog::tests::served::{move_to_home, started},
    store::{
        agents::{
            replacement::{Folders, Inputs, Replacement, Selection},
            sequence::{self, OWNERS},
        },
        library::{
            agent_folders::Change,
            agents::{self, Answer, Request, Step},
            folders::{self as rows, Folder, Refused},
            removal,
            trash::{Request as Trash, Sessions},
        },
        reader_floor::AgentRevision,
    },
};

const OWNER: &str = OWNERS[0];
/// The account of the new Agent, and that of the others. One account has no two
/// Agents that differ only in their model.
const ACCOUNT: &str = "11111111-1111-4111-8111-111111111111";
const OTHER: &str = "22222222-2222-4222-8222-222222222222";
const POINTS: [&str; 3] = ["after the hold", "after the decision", "after the receipt"];

fn definition(model: &str) -> AgentRevision {
    let account = if model == "new" { ACCOUNT } else { OTHER };
    serde_json::from_value(json!({
        "runtime": "codex", "backend_id": "codex.openai", "account_id": account,
        "model": model, "effort": "low", "override_policy": {}, "placement": {},
        "tools": ["skills.list"], "mcp_bindings": [], "skills": [], "budgets": {},
        "concurrency": 1, "roles": [], "unattended_eligible": false,
    }))
    .unwrap()
}

fn id(folder: &str) -> String {
    format!("{folder}-{OWNER}")
}

/// An Agent that two live folders and one in the Trash use, and no other one.
async fn seeded(dir: &Path) -> (Store, String) {
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    store.migrate().await.unwrap();
    let old = definition("old");
    let made = store.create_agent(OWNER, "Source", &old, None);
    let source = made.await.unwrap();
    for folder in ["one", "two", "trash"] {
        let folder = id(folder);
        let set = store.translate_agent_folder(OWNER, &folder, &source);
        assert!(set.await.unwrap());
    }
    (store, source)
}

/// The database that `just test-postgres` made for this process, or a file.
async fn store(dir: &Path) -> Store {
    let Ok(url) = std::env::var("MATRIX_TEST_POSTGRES_URL") else {
        return super::store(dir).await;
    };
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

struct Home {
    dir: PathBuf,
    store: Store,
    source: String,
    home: OpenedHomeAdmission,
}

/// The Agent that a request asks for.
#[derive(Clone)]
struct New {
    id: String,
    operation: String,
    digest: String,
    chosen: Vec<String>,
}

fn new(id: &str, operation: &str, digest: &str, chosen: &[&str]) -> New {
    New {
        id: id.into(),
        operation: operation.into(),
        digest: digest.into(),
        chosen: chosen.iter().map(|folder| self::id(folder)).collect(),
    }
}

async fn replace(store: &Store, source: &str, new: &New, inputs: &Inputs) -> Result<Value> {
    let definition = definition("new");
    // A repeat finds its receipt; there is no free name for the same Agent.
    let slug = store.proposed_slug(OWNER, None, &definition).await;
    let slug = slug.unwrap_or_else(|_| "taken".into());
    let selected = Selection {
        folders: new.chosen.clone(),
        ..Default::default()
    };
    let replacement = Replacement {
        adopt: false,
        owner: OWNER,
        source,
        id: &new.id,
        name: "New",
        slug: &slug,
        operation: &new.operation,
        digest: &new.digest,
        inputs,
        selected: &selected,
        definition: &definition,
        private: &[],
        staged: &[],
    };
    store.replace_agent(replacement).await
}

impl Home {
    /// The folders are in the library, and nothing may write the old ones.
    async fn new(dir: &Path, catalog: bool) -> Self {
        let (store, source) = seeded(dir).await;
        let home = started(dir, &store).await;
        if catalog {
            move_to_home(dir, &store, &home).await;
        }
        Self::moved(dir, store, source, home).await
    }

    async fn moved(dir: &Path, store: Store, source: String, home: OpenedHomeAdmission) -> Self {
        let ledger = home.service.ledger().await.unwrap();
        let floor = floor_of(dir, ledger_format::LIBRARY);
        let library = commands(&home.service);
        store
            .move_library_contents_for_test(&state(dir), &ledger, &floor, library)
            .await
            .unwrap();
        Self {
            dir: dir.into(),
            store,
            source,
            home,
        }
    }

    async fn open(dir: &Path, source: &str) -> Self {
        let store = store(dir).await;
        let home = started(dir, &store).await;
        // Like a start, up to the sweep.
        store.locate_library(Some(state(dir)), None).await.unwrap();
        let ledger = home.service.ledger().await.unwrap();
        let library = commands(&home.service);
        store.connect_library(&ledger, library).await.unwrap();
        Self {
            dir: dir.into(),
            store,
            source: source.into(),
            home,
        }
    }

    async fn close(self) -> (PathBuf, String) {
        let runtime = Arc::downgrade(&self.home.runtime().unwrap());
        self.home.shutdown().await.unwrap();
        drop((self.store, self.home));
        gone(&runtime).await;
        (self.dir, self.source)
    }

    /// What the user has seen before.
    async fn inputs(&self) -> Inputs {
        let inputs = self.store.replacement_inputs(OWNER, &self.source, ACCOUNT);
        inputs.await.unwrap()
    }

    fn change(&self, new: &New, inputs: &Inputs) -> Change {
        let chosen = |id: &String| (id.clone(), inputs.folders.get(id).copied().unwrap_or(0));
        Change {
            owner: OWNER.into(),
            operation: new.operation.clone(),
            digest: new.digest.clone(),
            request: Request::Replace {
                source: self.source.clone(),
                folders: new.chosen.iter().map(chosen).collect(),
            },
        }
    }

    async fn replace(&self, new: &New) -> Result<Value> {
        let inputs = self.inputs().await;
        replace(&self.store, &self.source, new, &inputs).await
    }

    /// One whose decision the test makes.
    async fn run<F>(
        &self,
        change: Change,
        decide: impl FnOnce(Folders) -> F + Send,
    ) -> Result<Value>
    where
        F: Future<Output = Result<Value>> + Send,
    {
        let library = self.store.library_writer().await.unwrap().unwrap();
        let earlier = async { Ok(None) };
        self.store
            .with_held_folders(&library, change, earlier, decide)
            .await
    }

    async fn released(&self) {
        let released = async {
            while self.held().await {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let limit = Duration::from_secs(10);
        tokio::time::timeout(limit, released).await.unwrap();
    }

    async fn rows(&self) -> Vec<Folder> {
        ledger_folders(&self.home).await.folders
    }

    /// The Agent that new sessions in this folder get.
    async fn agent_of(&self, folder: &str) -> String {
        let folders = self.rows().await;
        let row = folders.iter().find(|row| row.id == id(folder)).unwrap();
        let fields: Value = serde_json::from_str(&row.defaults_json).unwrap();
        fields["default_agent_id"].as_str().unwrap().to_owned()
    }

    async fn held(&self) -> bool {
        let ledger = self.home.service.ledger().await.unwrap();
        ledger.read(agents::open).unwrap().is_some()
    }

    async fn rename(&self) -> Result<Reply> {
        let args = json!({"id": id("two"), "name": "renamed"});
        let change = Command::Folders(rows::Change {
            user: Some(OWNER.into()),
            sees_all: false,
            mutation: "rename".into(),
            args,
        });
        commands(&self.home.service).command(change).await
    }
}

fn reason<T: std::fmt::Debug>(result: Result<T>) -> String {
    result.unwrap_err().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_changes_the_same_folders_as_today() {
    // Today, with the folders in the main Store.
    let today = tempfile::tempdir().unwrap();
    let (store, source) = seeded(today.path()).await;
    let new = new("agt-new", "op", "digest", &["one"]);
    let inputs = store.replacement_inputs(OWNER, &source, ACCOUNT).await;
    let inputs = inputs.unwrap();
    let receipt = replace(&store, &source, &new, &inputs).await.unwrap();
    let theirs = store.main_folders().await.unwrap().folders;

    for catalog in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::new(dir.path(), catalog).await;
        assert_eq!(home.inputs().await.folders, inputs.folders);
        let before = home.store.main_folders().await.unwrap();
        assert_eq!(home.replace(&new).await.unwrap(), receipt);
        // Each run has a source of its own.
        let ours = serde_json::to_string(&home.rows().await).unwrap();
        let theirs = serde_json::to_string(&theirs).unwrap();
        assert_eq!(
            ours.replace(&home.source, "source"),
            theirs.replace(&source, "source")
        );
        assert_eq!(home.agent_of("one").await, "agt-new");
        assert_eq!(home.agent_of("two").await, home.source);
        assert_eq!(home.store.main_folders().await.unwrap(), before);
        assert!(!home.held().await);
        home.rename().await.unwrap();
        // The copy of the catalog is complete, and nothing is owed.
        let (dir, source) = home.close().await;
        let home = Home::open(&dir, &source).await;
        home.store.resume_agent_changes().await.unwrap();
        assert_eq!(home.agent_of("one").await, "agt-new");
        assert!(home.store.agent(OWNER, "agt-new").await.unwrap().is_some());
        home.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operation_id_stands_for_one_request() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(dir.path(), false).await;
    let inputs = home.inputs().await;
    let first = new("agt-new", "op", "digest", &["one"]);
    let other = new("agt-new", "op", "other", &["two"]);
    let hold = |new: &New| {
        let change = home.change(new, &inputs);
        Command::Agent(Step::Hold {
            owner: change.owner,
            operation: change.operation,
            digest: change.digest,
            request: change.request,
        })
    };
    let ask = async |command| {
        let reply = commands(&home.home.service).command(command).await;
        match reply.unwrap() {
            Reply::Agent(answer) => answer,
            other => panic!("{other:?}"),
        }
    };
    let before = home.rows().await;
    // Before the first one has ended.
    let held = Answer::Held(inputs.folders.clone());
    assert_eq!(ask(hold(&first)).await, held);
    assert_eq!(ask(hold(&first)).await, held);
    assert_eq!(ask(hold(&other)).await, Answer::Conflict);
    assert!(home.held().await);
    // It was not decided, so its ID is not used up.
    home.store.resume_agent_changes().await.unwrap();
    assert!(!home.held().await);
    assert_eq!(home.rows().await, before);

    // Two at the same time get one answer.
    let (one, two) = tokio::join!(home.replace(&first), home.replace(&first));
    let receipt = one.unwrap();
    assert_eq!(two.unwrap(), receipt);
    let after = home.rows().await;
    assert_ne!(after, before);
    assert_eq!(home.replace(&first).await.unwrap(), receipt);
    assert_eq!(reason(home.replace(&other).await), "agent_conflict");
    // Also when a restore has lost the receipt.
    assert_eq!(ask(hold(&first)).await, Answer::Conflict);
    assert_eq!(home.rows().await, after);
    assert!(!home.held().await);
    let seen = home.store.replacement_receipt(OWNER, "op", "digest");
    assert!(seen.await.unwrap().is_some());
    home.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_replacement_changes_no_folder_and_can_be_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(dir.path(), false).await;
    let new = new("agt-new", "op", "digest", &["one"]);
    let mut stale = home.inputs().await;
    // Every change of a folder raises the revision of all of its owner.
    home.rename().await.unwrap();
    let before = home.rows().await;
    // The library refuses a chosen folder that has changed or that does not use
    // the Agent, before anything is decided.
    let other = self::new("agt-new", "op", "digest", &["trash"]);
    for change in [
        home.change(&new, &stale),
        home.change(&other, &home.inputs().await),
    ] {
        let decide = |_: Folders| -> BoxFuture<'static, Result<Value>> { panic!("it was decided") };
        assert_eq!(reason(home.run(change, decide).await), "agent_conflict");
        assert!(!home.held().await);
    }
    for (new, inputs) in [(&new, &stale), (&other, &home.inputs().await)] {
        let refused = replace(&home.store, &home.source, new, inputs).await;
        assert_eq!(reason(refused), "agent_conflict");
    }
    // The main Store refuses what else the user has not seen.
    stale.folders = home.inputs().await.folders;
    stale.registry += 1;
    let refused = replace(&home.store, &home.source, &new, &stale).await;
    assert_eq!(reason(refused), "agent_conflict");
    assert_eq!(home.rows().await, before);
    assert!(!home.held().await);
    assert!(home.store.agent(OWNER, "agt-new").await.unwrap().is_none());
    home.replace(&new).await.unwrap();
    assert_eq!(home.agent_of("one").await, "agt-new");
    home.close().await;
}

/// The sweep comes while the Agent is not decided yet, or the request goes away.
#[tokio::test(flavor = "multi_thread")]
async fn a_live_replacement_is_never_ended_by_another() {
    for leaves in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let home = Arc::new(Home::new(dir.path(), false).await);
        let new = new("agt-new", "op", "digest", &["one", "two"]);
        let (begin, begun) = oneshot::channel();
        let (go, wait) = oneshot::channel();
        let request = tokio::spawn({
            let home = Arc::clone(&home);
            async move {
                let change = home.change(&new, &home.inputs().await);
                let decide = async |_: Folders| {
                    begin.send(()).unwrap();
                    wait.await.unwrap();
                    bail!("the main Store refuses it")
                };
                home.run(change, decide).await
            }
        });
        begun.await.unwrap();
        let store = home.store.clone();
        let sweep = tokio::spawn(async move { store.resume_agent_changes().await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!sweep.is_finished());
        assert!(home.held().await);
        let refused = home.rename().await.unwrap_err();
        assert!(refused.is::<Refused>(), "{refused:#}");
        if leaves {
            request.abort();
            assert!(request.await.unwrap_err().is_cancelled());
        } else {
            go.send(()).unwrap();
            assert_eq!(reason(request.await.unwrap()), "the main Store refuses it");
        }
        sweep.await.unwrap().unwrap();
        assert!(!home.held().await);
        assert_eq!(home.agent_of("one").await, home.source);
        home.rename().await.unwrap();
        Arc::into_inner(home).unwrap().close().await;
    }
}

/// Wherever the request goes away, the folders are soon free, and they agree
/// with the Agent. Nobody asks for that.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_goes_away_leaves_nothing_held() {
    for catalog in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::new(dir.path(), catalog).await;
        let mut agent = home.source.clone();
        let mut decided = 0;
        for wait in 0..40 {
            let id = format!("agt-{wait}");
            let new = new(&id, &format!("op-{wait}"), "digest", &["one"]);
            let inputs = home.store.replacement_inputs(OWNER, &agent, ACCOUNT);
            let inputs = inputs.await.unwrap();
            let replaced = replace(&home.store, &agent, &new, &inputs);
            let _ = tokio::time::timeout(Duration::from_millis(wait), replaced).await;
            // One that has not held anything yet ends at once.
            home.store.resume_agent_changes().await.unwrap();
            home.released().await;
            let made = home.store.agent(OWNER, &id).await.unwrap().is_some();
            if made {
                decided += 1;
                agent = id;
            }
            assert_eq!(home.agent_of("one").await, agent, "{catalog} {wait}");
            if made {
                break;
            }
        }
        println!("decided: {decided}");
        home.rename().await.unwrap();
        home.close().await;
    }
}

/// The approval of the user is such a value: only its own task has it.
#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_keeps_the_approval_of_its_request() {
    tokio::task_local! { static APPROVAL: u8; }
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(dir.path(), false).await;
    let new = new("agt-new", "op", "digest", &["one"]);
    let change = home.change(&new, &home.inputs().await);
    let decide = async |_: Folders| Ok(json!(APPROVAL.try_with(|approval| *approval)?));
    let asked = APPROVAL.scope(7, home.run(change, decide));
    assert_eq!(asked.await.unwrap(), json!(7));
    assert!(!home.held().await);
    home.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_changes_a_folder_while_it_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(dir.path(), false).await;
    let hold = |operation: &str, digest: &str| {
        Command::Agent(Step::Hold {
            owner: OWNER.into(),
            operation: operation.into(),
            digest: digest.into(),
            request: Request::Archive {
                agent: home.source.clone(),
            },
        })
    };
    let library = commands(&home.home.service);
    library.command(hold("first", "a")).await.unwrap();
    let before = home.rows().await;
    let change = |mutation: &str| rows::Change {
        user: Some(OWNER.into()),
        sees_all: false,
        mutation: mutation.into(),
        args: json!({"id": id("two")}),
    };
    let translate = Step::Translate {
        owner: OWNER.into(),
        folder: format!("one-{}", OWNERS[1]),
        agent: "agt-other".into(),
    };
    for command in [
        hold("second", "a"),
        Command::Folders(change("rename")),
        Command::Record {
            operation: "trash".into(),
            request: Trash {
                user: Some(OWNER.into()),
                sees_all: false,
                folders: vec![id("two")],
                sessions: Sessions::Trash {
                    at_ms: 5,
                    members: Vec::new(),
                },
            },
        },
        Command::Removal(removal::Step::Record {
            operation: "remove".into(),
            request: removal::Request::Remove(change("remove")),
        }),
    ] {
        let text = format!("{command:?}");
        let refused = library.command(command).await.unwrap_err();
        assert!(refused.is::<Refused>(), "{text}: {refused:#}");
    }
    // Another owner's folder: today's fence is for the whole Home too.
    let refused = library.command(Command::Agent(translate)).await;
    assert!(refused.is_err());
    assert_eq!(home.rows().await, before);
    home.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_agent_without_folders_is_archived() {
    for catalog in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::new(dir.path(), catalog).await;
        let archive = async |agent: &str| {
            let head = home.store.agent(OWNER, agent).await?.unwrap();
            let (name, old) = (&head.name, &head.definition);
            home.store
                .revise_agent(OWNER, agent, 1, name, old, true)
                .await
        };
        assert_eq!(reason(archive(&home.source).await), "agent_in_use");
        home.replace(&new("agt-new", "op", "digest", &["one", "two"]))
            .await
            .unwrap();
        // The folder in the Trash still uses it.
        assert_eq!(reason(archive(&home.source).await), "agent_in_use");
        let mut unused = definition("unused");
        unused.tools.clear();
        let made = home.store.create_agent(OWNER, "Unused", &unused, None);
        let unused = made.await.unwrap();
        assert_eq!(archive(&unused).await.unwrap(), 2);
        let head = home.store.agent(OWNER, &unused).await.unwrap().unwrap();
        assert!(head.archived);
        assert!(!home.held().await);
        home.close().await;
    }
}

/// Also when this process has not looked where the folders are.
#[tokio::test(flavor = "multi_thread")]
async fn the_old_rows_decide_nothing_after_the_mark() {
    let dir = tempfile::tempdir().unwrap();
    let (store, source) = seeded(dir.path()).await;
    store.fence_library().await.unwrap();
    let head = store.agent(OWNER, &source).await.unwrap().unwrap();
    let archived = store.revise_agent(OWNER, &source, 1, &head.name, &head.definition, true);
    assert_eq!(reason(archived.await), "library_moved");
    let inputs = store.replacement_inputs(OWNER, &source, ACCOUNT);
    assert_eq!(reason(inputs.await), "library_moved");
    let head = store.agent(OWNER, &source).await.unwrap().unwrap();
    assert!(!head.archived);
}

/// The ledger has the new Agent, and the main Store does not know it yet.
#[tokio::test(flavor = "multi_thread")]
async fn the_mark_waits_for_folders_that_a_replacement_owes() {
    let dir = tempfile::tempdir().unwrap();
    let (store, source) = seeded(dir.path()).await;
    let home = started(dir.path(), &store).await;
    move_to_home(dir.path(), &store, &home).await;
    let first = new("agt-new", "op", "digest", &["one"]);
    let inputs = store.replacement_inputs(OWNER, &source, ACCOUNT).await;
    let inputs = inputs.unwrap();
    let before = store.main_folders().await.unwrap();
    let cut = replace(&store, &source, &first, &inputs);
    let cut = failing_at("before the main commit", cut).await;
    assert!(cut.is_err());
    assert_eq!(store.main_folders().await.unwrap(), before);

    let home = Home::moved(dir.path(), store, source, home).await;
    assert_ne!(home.store.main_folders().await.unwrap(), before);
    assert_eq!(home.agent_of("one").await, "agt-new");
    assert_eq!(home.agent_of("two").await, home.source);

    // Later repairs of the copy leave the old folders alone.
    let old = home.store.main_folders().await.unwrap();
    let mut other = definition("other");
    other.tools.clear();
    let cut = home.store.create_agent(OWNER, "Other", &other, None);
    let cut = failing_at("before the main commit", cut).await;
    assert!(cut.is_err());
    drop(home.inputs().await);
    let agents = home.store.main_catalog().await.unwrap();
    assert!(format!("{agents:?}").contains("Other"));
    assert_eq!(home.store.main_folders().await.unwrap(), old);
    home.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_early_folder_gets_its_agent_once() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(dir.path(), false).await;
    let folder = format!("one-{}", OWNERS[1]);
    let translate = |owner| home.store.translate_agent_folder(owner, &folder, "agt-old");
    assert!(translate(OWNER).await.is_err());
    assert!(translate(OWNERS[1]).await.unwrap());
    assert!(!translate(OWNERS[1]).await.unwrap());
    let rows = home.rows().await;
    let row = rows.iter().find(|row| row.id == folder).unwrap();
    // As today: without the mark of a replacement, and one revision more.
    assert_eq!(row.defaults_json, r#"{"default_agent_id":"agt-old"}"#);
    let main = home.store.main_folders().await.unwrap().folders;
    let old = main.iter().find(|row| row.id == folder).unwrap();
    assert_eq!(row.folder_revision, old.folder_revision + 1);
    home.close().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let source = std::fs::read_to_string(dir.join("source")).unwrap();
    let home = Home::open(&dir, &source).await;
    let new = new("agt-new", "op", "digest", &["one"]);
    home.replace(&new).await.unwrap();
}

/// SIGKILL between the steps, and between the two databases of the catalog.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_leaves_agent_and_folders_in_agreement() {
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut runs: Vec<(bool, &str)> = Vec::new();
    for catalog in [false, true] {
        runs.extend(POINTS.map(|point| (catalog, point)));
    }
    runs.push((true, "before the main commit"));
    for (catalog, point) in runs {
        let root = tempfile::tempdir().unwrap();
        let home = Home::new(root.path(), catalog).await;
        let (dir, source) = home.close().await;
        std::fs::write(dir.join("source"), &source).unwrap();
        let ended = Process::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, &dir)
            .env(KILL_AT, point)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ended.stdout);
        assert_eq!(ended.status.signal(), Some(9), "{point}: {said}");

        let home = Home::open(&dir, &source).await;
        assert!(home.held().await, "{point}");
        assert!(home.rename().await.is_err(), "{point}");
        home.store.resume_agent_changes().await.unwrap();
        assert!(!home.held().await, "{point}");
        let decided = home.store.agent(OWNER, "agt-new").await.unwrap().is_some();
        assert_eq!(decided, point != "after the hold", "{catalog} {point}");
        let agent = if decided { "agt-new" } else { &home.source };
        assert_eq!(home.agent_of("one").await, agent, "{catalog} {point}");
        assert_eq!(home.agent_of("two").await, home.source);
        // A second try makes another ID. The receipt decides.
        let again = new("agt-late", "op", "digest", &["one"]);
        let seen = home.store.replacement_receipt(OWNER, "op", "digest").await;
        assert_eq!(seen.unwrap().is_some(), decided);
        if !decided {
            home.replace(&again).await.unwrap();
            assert_eq!(home.agent_of("one").await, "agt-late");
        }
        home.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_the_question_waits_for_a_running_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(dir.path(), false).await;
    let ask = || {
        home.store
            .settled_replacement(OWNER, "op", home.source.as_str())
    };
    assert_eq!(ask().await.unwrap(), None);
    // The first lock of a replacement, and the one of archiving.
    for lock in [
        format!(
            "UPDATE provider_account_registries SET revision=revision
             WHERE owner_user_id='{OWNER}'"
        ),
        format!(
            "UPDATE agents SET current_revision=current_revision
             WHERE owner_user_id='{OWNER}' AND id='{}'",
            home.source
        ),
    ] {
        let store = home.store.clone();
        let running = tokio::spawn(async move {
            let slow = format!("WITH first AS ({lock} RETURNING 1) SELECT pg_sleep(2) FROM first");
            store.execute_for_test(&slow).await
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        let started = Instant::now();
        assert_eq!(ask().await.unwrap(), None);
        assert!(started.elapsed() > Duration::from_millis(500));
        running.await.unwrap().unwrap();
    }

    home.replace(&new("agt-new", "op", "digest", &["one"]))
        .await
        .unwrap();
    let decided = ("digest".to_owned(), "agt-new".to_owned());
    assert_eq!(ask().await.unwrap(), Some(decided));
    assert_eq!(home.agent_of("one").await, "agt-new");
    assert_eq!(home.agent_of("two").await, home.source);
    home.close().await;
}
