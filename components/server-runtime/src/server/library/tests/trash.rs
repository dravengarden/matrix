//! The Trash of today in one server, and the same moves as an operation of the
//! library in another Home.
use super::{
    folders::{command, import, ledger_folders, timeless},
    *,
};
use crate::store::{
    TrashIdleResult,
    library::{
        folders::{Change, Refused},
        trash::{Request, Sessions, open_operation, operation},
    },
    preferences::faults::hit,
    reservations::{Decision, Move, Reserve},
};

const OWNER: &str = "alice";
pub(super) const SESSIONS: [&str; 9] = ["a", "a1", "a2", "b", "b1", "c", "d", "e", "f"];
/// Child and parent.
const CHILDREN: [(&str, &str); 3] = [("a1", "a"), ("a2", "a1"), ("b1", "b")];

pub(super) fn alice() -> FolderActor {
    FolderActor {
        user_id: Some(OWNER.into()),
        sees_all: true,
    }
}

/// Where the process ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Never,
    AfterRecord,
    AfterReserve,
    AfterDecide,
}

struct Library {
    dir: PathBuf,
    store: Store,
    home: OpenedHomeAdmission,
}

impl Library {
    /// A start after the process has ended somewhere.
    async fn restart(self) -> Self {
        let Self { dir, store, home } = self;
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        home.shutdown().await.unwrap();
        drop((home, store));
        gone(&runtime).await;
        let library = Self::open(dir).await;
        library.settle().await;
        library
    }

    async fn open(dir: PathBuf) -> Self {
        let (store, home) = (super::store(&dir).await, open(&dir).await);
        Self { dir, store, home }
    }

    /// End what an earlier process left behind.
    async fn settle(&self) {
        let Self { store, home, .. } = self;
        let ledger = home.service.ledger().await.unwrap();
        let restores = store
            .settle_reserved_sessions(|id| {
                ledger.read(|db| Ok(operation(db, id)?.map(|op| op.phase)))
            })
            .await
            .unwrap();
        for held in restores {
            hit("before a decided restore is released").unwrap();
            let released = store.release_sessions(&held.operation, Decision::Final);
            released.await.unwrap();
        }
        if let Some(open) = ledger.read(open_operation).unwrap() {
            hit("before the open operation ends").unwrap();
            let operation = open.id;
            let give_up = Command::Decide {
                operation: operation.clone(),
                commit: false,
            };
            command(home, &format!("{operation}/give-up"), give_up)
                .await
                .unwrap();
        }
        assert_eq!(store.reserved_sessions().await.unwrap(), []);
        assert_eq!(ledger.read(open_operation).unwrap(), None);
    }

    async fn step(&self, id: &str, name: &str, step: Command) -> Result<Option<Value>> {
        command(&self.home, &format!("{id}/{name}"), step).await
    }

    /// Up to `stop`. Err if the folders refuse.
    async fn run(
        &self,
        id: &str,
        request: Request,
        cascade: &[(String, String)],
        stop: Stop,
    ) -> Result<()> {
        let (change, members, now) = match &request.sessions {
            Sessions::Trash { at_ms, members } => {
                let ids: Vec<_> = members.iter().map(|(id, _)| id.clone()).collect();
                let change = Move::Trash {
                    cascade,
                    startup_failure: None,
                };
                (change, ids, *at_ms)
            }
            Sessions::Live { members } => (Move::Restore, members.clone(), 1),
        };
        let record = Command::Record {
            operation: id.into(),
            request: request.clone(),
        };
        hit("before the record").unwrap();
        self.step(id, "record", record).await?;
        hit("after the record").unwrap();
        let folders = ledger_folders(&self.home).await;
        self.refuses_other_changes(id, members.first()).await;
        if stop == Stop::AfterRecord {
            return Ok(());
        }
        let reserved = self.store.reserve_sessions(id, &members, change, now);
        assert_eq!(reserved.await.unwrap(), Reserve::Reserved);
        hit("after the reservation").unwrap();
        assert_eq!(ledger_folders(&self.home).await, folders, "not decided yet");
        if stop == Stop::AfterReserve {
            return Ok(());
        }
        let decide = Command::Decide {
            operation: id.into(),
            commit: true,
        };
        let decided = self.step(id, "decide", decide).await.unwrap();
        assert_eq!(decided, Some(json!("final")));
        hit("after the decision").unwrap();
        if stop == Stop::AfterDecide {
            return Ok(());
        }
        let released = self.store.release_sessions(id, Decision::Final);
        released.await.unwrap();
        hit("after the release").unwrap();
        Ok(())
    }

    /// Like the fence of today, but it also holds over a restart.
    async fn refuses_other_changes(&self, id: &str, member: Option<&String>) {
        let change = Command::Folders(Change {
            user: Some(OWNER.into()),
            sees_all: true,
            mutation: "create".into(),
            args: json!({"id": "meanwhile", "name": "M"}),
        });
        let error = self.step(id, "other", change).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<Refused>().unwrap().0,
            "A folder Trash operation is in progress; try again"
        );
        let second = Command::Record {
            operation: "second".into(),
            request: Request {
                user: Some(OWNER.into()),
                sees_all: true,
                folders: Vec::new(),
                sessions: Sessions::Live {
                    members: Vec::new(),
                },
            },
        };
        let error = self.step(id, "second", second).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<Refused>().unwrap().0,
            "Another folder Trash operation is in progress; try again"
        );
        if let Some(member) = member {
            let sessions = vec![member.clone()];
            let gone = self.step(id, "gone", Command::Forget { sessions });
            assert!(gone.await.unwrap_err().is::<Refused>());
        }
    }
}

/// The marks in the main Store and who went with whom.
pub(super) fn marks(dir: &Path) -> [Vec<Vec<String>>; 2] {
    let path = dir.join("main.sqlite");
    [
        rows(
            &path,
            "SELECT id,coalesce(CAST(trashed_at_ms AS TEXT),'') FROM sessions ORDER BY id",
        ),
        rows(
            &path,
            "SELECT key,CAST(value AS TEXT) FROM settings
             WHERE key LIKE 'session\\_trashed\\_with:%' ESCAPE '\\' ORDER BY key",
        ),
    ]
}

/// The way of `move_to_trash`, as far as the stored rows go.
pub(super) async fn trash_today(
    today: &Server,
    folders: &[String],
    sessions: &[String],
    now: i64,
) -> Result<(Request, Vec<(String, String)>), String> {
    let actor = alice();
    let pending = today
        .hub
        .reserve_trash_items(&actor, folders, sessions, now)?;
    today.flushed().await;
    let members = pending.result.sessions.iter().map(|id| {
        let pin = pending.pins.iter().find(|(pinned, _)| pinned == id);
        (id.clone(), pin.and_then(|(_, folder)| folder.clone()))
    });
    let request = Request {
        user: actor.user_id.clone(),
        sees_all: actor.sees_all,
        folders: folders.to_vec(),
        sessions: Sessions::Trash {
            at_ms: now,
            members: members.collect(),
        },
    };
    let cascade = pending.cascade.clone();
    let moved = today.store.trash_idle_sessions_with_cascade(
        &pending.result.sessions,
        &pending.result.folders,
        &pending.pins,
        now,
        None,
        &cascade,
    );
    assert_eq!(moved.await.unwrap(), TrashIdleResult::Moved);
    today.hub.commit_reserved_trash(pending, true);
    Ok((request, cascade))
}

fn refused(result: Result<()>, reason: &str) {
    let error = result.unwrap_err();
    let ours = error.downcast_ref::<Refused>();
    assert_eq!(ours.unwrap_or_else(|| panic!("{error:#}")).0, reason);
}

/// Two equal Homes: sessions with children, in nested folders and in one that
/// takes a project.
async fn pair(old_dir: &Path, new_dir: &Path) -> (Server, Library) {
    twins(old_dir, new_dir).await;
    let store = store(new_dir).await;
    let home = open(new_dir).await;
    import(&store, &home).await;
    let library = Library {
        dir: new_dir.to_owned(),
        store,
        home,
    };
    (Server::start(old_dir).await, library)
}

/// The main Stores of both.
pub(super) async fn twins(old_dir: &Path, new_dir: &Path) {
    let server = Server::start(old_dir).await;
    for id in SESSIONS {
        server.create(id);
    }
    for (child, parent) in CHILDREN {
        let key = format!("session_created_by:{child}");
        server.hub.set_setting(key, json!(parent));
        server.hub.refresh_session_sidebar_meta(child);
    }
    let changes = [
        ("create", json!({"id": "x", "name": "X"})),
        ("create", json!({"id": "y", "name": "Y", "parent": "x"})),
        ("create", json!({"id": "z", "name": "Z", "project": "tmp"})),
        (
            "place",
            json!({"folder": "x", "session_ids": ["a", "a1", "a2"]}),
        ),
        ("place", json!({"folder": "y", "session_ids": ["c", "d"]})),
        ("place", json!({"folder": null, "session_ids": ["e"]})),
    ];
    for (n, (mutation, args)) in changes.iter().enumerate() {
        let id = format!("seed-{n}");
        let applied = server
            .hub
            .sync_apply_as(&alice(), "folders", id, mutation, args);
        applied.unwrap();
    }
    server.flushed().await;
    server.stop().await;
    // With everything that is still in the WAL.
    let copy = new_dir.join("main.sqlite").display().to_string();
    let source = Connection::open(old_dir.join("main.sqlite")).unwrap();
    source.execute("VACUUM INTO ?", [copy]).unwrap();
}

pub(super) fn some_of(random: &mut StdRng, from: &[String], most: usize) -> Vec<String> {
    let mut picked = from.to_vec();
    picked.shuffle(random);
    picked.truncate(random.gen_range(0..=most));
    picked
}

#[tokio::test(flavor = "multi_thread")]
async fn trash_and_restore_store_the_same_as_today_wherever_the_process_ends() {
    let (mut moved, mut restored, mut refusals, mut ended) = (0, 0, 0, 0);
    for seed in 0..4 {
        let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (today, mut library) = pair(old_dir.path(), new_dir.path()).await;
        let conversations = "UPDATE sessions SET agent_session_id='native-'||id";
        library.store.execute_for_test(conversations).await.unwrap();
        let mut random = StdRng::seed_from_u64(seed);
        let sessions = SESSIONS.map(String::from);
        for n in 0..40 {
            let known = today.store.main_folders().await.unwrap().folders;
            let known: Vec<_> = known.into_iter().map(|folder| folder.id).collect();
            let folders = some_of(&mut random, &known, 1);
            let sessions = some_of(&mut random, &sessions, 2);
            let now = 1_000 + n;
            let before = (marks(new_dir.path()), ledger_folders(&library.home).await);
            let (request, cascade) = match random.gen_range(0..5) {
                0 | 1 => match trash_today(&today, &folders, &sessions, now).await {
                    Ok(request) => request,
                    Err(reason) => {
                        // What the sessions refuse never reaches the library.
                        if sessions.is_empty() {
                            let request = Request {
                                user: Some(OWNER.into()),
                                sees_all: true,
                                folders,
                                sessions: Sessions::Trash {
                                    at_ms: now,
                                    members: Vec::new(),
                                },
                            };
                            let id = format!("refused-{n}");
                            let result = library.run(&id, request, &[], Stop::Never).await;
                            refused(result, &reason);
                            refusals += 1;
                        }
                        continue;
                    }
                },
                2 | 3 => match today.hub.restore_items(&alice(), &folders, &sessions) {
                    Ok(result) => {
                        today.flushed().await;
                        let request = Request {
                            user: Some(OWNER.into()),
                            sees_all: true,
                            folders,
                            sessions: Sessions::Live {
                                members: result.sessions,
                            },
                        };
                        (request, Vec::new())
                    }
                    Err(reason) => {
                        if sessions.is_empty() {
                            let request = Request {
                                user: Some(OWNER.into()),
                                sees_all: true,
                                folders,
                                sessions: Sessions::Live {
                                    members: Vec::new(),
                                },
                            };
                            let id = format!("refused-{n}");
                            let result = library.run(&id, request, &[], Stop::Never).await;
                            refused(result, &reason);
                            refusals += 1;
                        }
                        continue;
                    }
                },
                _ => {
                    let target = folders.first();
                    let args = json!({"folder": target, "session_ids": sessions});
                    let id = format!("place-{n}");
                    let placed =
                        today
                            .hub
                            .sync_apply_as(&alice(), "folders", id.clone(), "place", &args);
                    today.flushed().await;
                    let change = Change {
                        user: Some(OWNER.into()),
                        sees_all: true,
                        mutation: "place".into(),
                        args,
                    };
                    let ours = command(&library.home, &id, Command::Folders(change)).await;
                    match placed {
                        Ok(()) => assert_eq!(ours.unwrap(), Some(json!("stored"))),
                        Err(reason) => refused(ours.map(drop), &reason),
                    }
                    continue;
                }
            };
            let trash = matches!(request.sessions, Sessions::Trash { .. });
            let stop = [
                Stop::Never,
                Stop::AfterRecord,
                Stop::AfterReserve,
                Stop::AfterDecide,
            ][random.gen_range(0..4)];
            let id = format!("op-{n}");
            let ran = library.run(&id, request.clone(), &cascade, stop).await;
            ran.unwrap();
            if stop != Stop::Never {
                library = library.restart().await;
                ended += 1;
                if stop != Stop::AfterDecide {
                    // Nothing has moved, and the user can try again.
                    let after = (marks(new_dir.path()), ledger_folders(&library.home).await);
                    assert_eq!(after, before, "{stop:?} {request:?}");
                    let id = format!("{id}-again");
                    let again = library.run(&id, request, &cascade, Stop::Never);
                    again.await.unwrap();
                }
            }
            if trash {
                moved += 1;
            } else {
                restored += 1;
            }
            assert_eq!(marks(new_dir.path()), marks(old_dir.path()), "{stop:?}");
            assert_eq!(
                timeless(ledger_folders(&library.home).await),
                timeless(today.store.main_folders().await.unwrap()),
                "{stop:?}"
            );
        }
        // Only a permanent deletion of the session may delete its conversation.
        assert_eq!(super::purge::native_purges(new_dir.path()), "0");
        library.home.shutdown().await.unwrap();
        today.stop().await;
    }
    println!("{moved} moved, {restored} restored, {refusals} refused, {ended} ended early");
    assert!(moved > 15 && restored > 10 && refusals > 5 && ended > 15);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_is_final_and_its_id_is_not_used_twice() {
    let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (today, library) = pair(old_dir.path(), new_dir.path()).await;
    let request = |folder: &str| Request {
        user: Some(OWNER.into()),
        sees_all: true,
        folders: vec![folder.into()],
        sessions: Sessions::Trash {
            at_ms: 5,
            members: Vec::new(),
        },
    };
    let record = |folder: &str| Command::Record {
        operation: "op".into(),
        request: request(folder),
    };
    let decide = |commit| Command::Decide {
        operation: "op".into(),
        commit,
    };
    assert!(library.step("op", "0", decide(true)).await.is_err());
    library.step("op", "1", record("y")).await.unwrap();
    let repeated = library.step("op", "2", record("y")).await.unwrap();
    assert_eq!(repeated, Some(json!("unchanged")));
    assert!(library.step("op", "3", record("z")).await.is_err());
    let ended = library.step("op", "4", decide(false)).await.unwrap();
    assert_eq!(ended, Some(json!("aborted")));
    let before = ledger_folders(&library.home).await;
    // Too late: a later answer is the one that was stored.
    let late = library.step("op", "5", decide(true)).await.unwrap();
    assert_eq!(late, Some(json!("aborted")));
    assert_eq!(ledger_folders(&library.home).await, before);
    library.home.shutdown().await.unwrap();
    today.stop().await;
}

/// What the child process runs, as JSON.
const MOVE: &str = "MATRIX_TEST_LIBRARY_MOVE";

/// Starts, ends what is left, and runs one move.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let text = std::env::var(MOVE).expect(MOVE);
    let (request, cascade): (Request, Vec<(String, String)>) = serde_json::from_str(&text).unwrap();
    let library = Library::open(std::env::var_os(DIR).expect(DIR).into()).await;
    library.settle().await;
    let ran = library.run("op", request, &cascade, Stop::Never).await;
    ran.unwrap();
}

fn killed_at(point: &str, dir: &Path, change: &str) {
    use std::os::unix::process::ExitStatusExt as _;
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = Process::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(MOVE, change)
        .env(KILL_AT, point)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
}

/// The process gets SIGKILL between two steps, and in some cases the next one
/// too while it ends what is left.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_between_the_steps_moves_folders_and_sessions_together_or_not_at_all() {
    const OPEN: &str = "before the open operation ends";
    for (restore, points, decided) in [
        (false, &["before the record"][..], false),
        (false, &["after the record"], false),
        (false, &["after the record", OPEN], false),
        (false, &["after the reservation"], false),
        (false, &["after the reservation", OPEN], false),
        (false, &["after the decision"], true),
        (false, &["after the release"], true),
        (true, &["before the record"], false),
        (true, &["after the record"], false),
        (true, &["after the reservation"], false),
        (true, &["after the reservation", OPEN], false),
        (true, &["after the decision"], true),
        (
            true,
            &["after the decision", "before a decided restore is released"],
            true,
        ),
        (true, &["after the release"], true),
    ] {
        let case = format!("restore {restore}, killed {points:?}");
        let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (new, old) = (new_dir.path(), old_dir.path());
        let (today, library) = pair(old, new).await;
        let folders = ["x".to_owned()];
        let sessions = ["b".to_owned()];
        let (mut request, mut cascade) = trash_today(&today, &folders, &sessions, 1_000)
            .await
            .unwrap();
        if restore {
            let trashed = library.run("first", request, &cascade, Stop::Never);
            trashed.await.unwrap();
            let live = today.hub.restore_items(&alice(), &folders, &sessions);
            today.flushed().await;
            request = Request {
                user: Some(OWNER.into()),
                sees_all: true,
                folders: folders.to_vec(),
                sessions: Sessions::Live {
                    members: live.unwrap().sessions,
                },
            };
            cascade.clear();
        }
        let before = (marks(new), ledger_folders(&library.home).await);
        let runtime = Arc::downgrade(&library.home.runtime().unwrap());
        library.home.shutdown().await.unwrap();
        drop(library);
        gone(&runtime).await;

        let change = serde_json::to_string(&(&request, &cascade)).unwrap();
        for point in points {
            killed_at(point, new, &change);
        }
        let library = Library::open(new.to_owned()).await;
        library.settle().await;
        if !decided {
            let after = (marks(new), ledger_folders(&library.home).await);
            assert_eq!(after, before, "{case}");
            let again = library.run("again", request, &cascade, Stop::Never);
            again.await.unwrap();
        }
        assert_eq!(marks(new), marks(old), "{case}");
        assert_eq!(
            timeless(ledger_folders(&library.home).await),
            timeless(today.store.main_folders().await.unwrap()),
            "{case}"
        );
        library.home.shutdown().await.unwrap();
        today.stop().await;
    }
}
