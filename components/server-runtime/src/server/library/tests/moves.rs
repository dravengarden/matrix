//! The Trash of a server whose folders are in the library.
use std::os::unix::process::ExitStatusExt as _;

use super::{
    folders::{ledger_folders, timeless},
    side::{is_home, move_contents, sidebar},
    trash::{SESSIONS, alice, marks, some_of, trash_today, twins},
    *,
};
use crate::store::{
    TrashIdleResult,
    library::{
        marks as library_marks,
        side::HomeLibrary,
        trash::{Sessions, open_operation},
    },
};

pub(super) async fn quiet(server: &Server) {
    let ledger = server.home.service.ledger().await.unwrap();
    let ended = async {
        while !server.store.reserved_sessions().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(20), ended).await;
    ended.expect("sessions stay held");
    assert_eq!(ledger.read(open_operation).unwrap(), None);
}

/// A move goes on without whoever asked, and has the library until it has ended. Before
/// its record nothing else tells of it.
async fn ended(library: &Arc<HomeLibrary>, idle: usize) {
    let ended = async {
        while Arc::strong_count(library) > idle {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(20), ended).await;
    ended.expect("the move ends");
}

/// Today's server and one that has moved get the same requests.
#[tokio::test(flavor = "multi_thread")]
async fn both_sides_have_the_same_trash_over_random_requests_and_restarts() {
    let (mut moved, mut restored, mut purged, mut refused) = (0, 0, 0, 0);
    for seed in 0..4 {
        let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        twins(old_dir.path(), new_dir.path()).await;
        let new = Server::start(new_dir.path()).await;
        move_contents(&new, new_dir.path()).await.unwrap();
        new.stop().await;
        let mut random = StdRng::seed_from_u64(seed);
        for round in 0..3 {
            let old = Server::start(old_dir.path()).await;
            let new = Server::start(new_dir.path()).await;
            assert!(is_home(&new).await);
            assert_eq!(sidebar(&old), sidebar(&new), "seed {seed} round {round}");
            for n in 0..25 {
                let now = 1_000 * (round + 1) + n;
                let known = old.store.main_folders().await.unwrap().folders;
                let known: Vec<_> = known.into_iter().map(|folder| folder.id).collect();
                let folders = some_of(&mut random, &known, 1);
                let sessions = some_of(&mut random, &SESSIONS.map(String::from), 2);
                let kind = random.gen_range(0..5);
                let mut said = Vec::new();
                for server in [&old, &new] {
                    said.push(match kind {
                        0 | 1 => trash_today(server, &folders, &sessions, now).await.map(
                            |(request, mut cascade)| {
                                let Sessions::Trash { mut members, .. } = request.sessions else {
                                    panic!("not into the Trash")
                                };
                                members.sort();
                                cascade.sort();
                                format!("{members:?} {cascade:?}")
                            },
                        ),
                        2 | 3 => {
                            let restore = server.hub.restore_items(&alice(), &folders, &sessions);
                            restore.map(|mut done| {
                                done.sessions.sort();
                                format!("{:?} {:?}", done.sessions, done.folders)
                            })
                        }
                        _ => Ok(format!(
                            "{:?}",
                            server.hub.purge_trashed_folders(&alice(), &folders)
                        )),
                    });
                    server.flushed().await;
                }
                assert_eq!(said[0], said[1], "{kind} {folders:?} {sessions:?}");
                match (kind, &said[0]) {
                    (_, Err(_)) => refused += 1,
                    (0 | 1, _) => moved += 1,
                    (2 | 3, _) => restored += 1,
                    (_, Ok(gone)) => purged += usize::from(gone != "[]"),
                }
                assert_eq!(sidebar(&old), sidebar(&new));
                assert_eq!(marks(old_dir.path()), marks(new_dir.path()));
                quiet(&new).await;
                let theirs = old.store.main_folders().await.unwrap();
                let ours = ledger_folders(&new.home).await;
                assert_eq!(timeless(ours), timeless(theirs), "{kind} {folders:?}");
                let ledger = new.home.service.ledger().await.unwrap();
                let ours = ledger.read(library_marks::read).unwrap();
                let ours = ours.into_iter().map(|(id, mark)| {
                    assert!(!mark.kept);
                    vec![id, mark.at_ms.to_string()]
                });
                let mut theirs = marks(new_dir.path())[0].clone();
                theirs.retain(|row| !row[1].is_empty());
                assert_eq!(ours.collect::<Vec<_>>(), theirs);
            }
            if round == 1 {
                old.stop().await;
                new.stop().await;
            } else {
                old.close().await;
                new.close().await;
            }
        }
    }
    println!("{moved} {restored} {purged} {refused}");
    assert!(moved > 20 && restored > 20 && purged > 0 && refused > 20);
}

/// `ghost` is a session that the main Store does not have.
async fn ask(server: &Server, folder: &str, session: &str) -> Result<TrashIdleResult> {
    let pins = [(session.to_owned(), Some(folder.to_owned()))];
    let (sessions, folders) = ([session.to_owned()], [folder.to_owned()]);
    let store = &server.store;
    store
        .trash_idle_sessions_with_cascade(&sessions, &folders, &pins, 7, None, &[])
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_either_side_holds_and_moves_nothing() {
    let (old_dir, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    twins(old_dir.path(), dir.path()).await;
    let server = Server::start(dir.path()).await;
    move_contents(&server, dir.path()).await.unwrap();
    let library = server.store.library_home().await.unwrap().unwrap();
    let idle = Arc::strong_count(&library);
    let before = (marks(dir.path()), ledger_folders(&server.home).await);
    let refused = ask(&server, "z", "ghost").await.unwrap();
    assert_eq!(refused, TrashIdleResult::SessionRefused("ghost".into()));
    quiet(&server).await;
    let refused = ask(&server, "unknown", "a").await.unwrap();
    assert_eq!(refused, TrashIdleResult::FolderChanged);
    quiet(&server).await;
    let after = (marks(dir.path()), ledger_folders(&server.home).await);
    assert_eq!(after, before);
    // Whoever goes away before the decision has moved nothing; after it, all.
    for wait in 0..20 {
        let asked = tokio::time::timeout(Duration::from_millis(wait), ask(&server, "z", "f"));
        let answered = asked.await.is_ok();
        ended(&library, idle).await;
        quiet(&server).await;
        let now = (marks(dir.path()), ledger_folders(&server.home).await);
        if now != before {
            assert_ne!(now.0, before.0);
            assert_ne!(now.1, before.1);
            break;
        }
        assert!(!answered);
    }
    server.close().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let server = Server::start(&dir).await;
    ask(&server, "z", "f").await.unwrap();
    quiet(&server).await;
}

/// The next start frees both sides, and they agree.
#[tokio::test(flavor = "multi_thread")]
async fn a_killed_move_into_the_trash_moves_all_or_nothing() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for (point, moves) in [
        ("after a Trash record", false),
        ("after a Trash reservation", false),
        ("after a Trash decision", true),
    ] {
        let (old_dir, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        twins(old_dir.path(), dir.path()).await;
        let server = Server::start(dir.path()).await;
        move_contents(&server, dir.path()).await.unwrap();
        let before = marks(dir.path());
        server.close().await;
        let ended = Process::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, dir.path())
            .env(KILL_AT, point)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ended.stderr);
        assert_eq!(ended.status.signal(), Some(9), "{point}: {said}");

        let server = Server::start(dir.path()).await;
        quiet(&server).await;
        assert_eq!(server.hub.session_is_trashed("f"), moves, "{point}");
        let folders = ledger_folders(&server.home).await.folders;
        let folder = folders.iter().find(|folder| folder.id == "z").unwrap();
        assert_eq!(folder.trashed_at_ms, moves.then_some(7), "{point}");
        assert_eq!(marks(dir.path()) != before, moves, "{point}");
        // The user can go on.
        if moves {
            let ids = ["z".to_owned()];
            server.hub.restore_items(&alice(), &ids, &[]).unwrap();
        } else {
            let moved = ask(&server, "z", "f").await.unwrap();
            assert_eq!(moved, TrashIdleResult::Moved);
        }
        server.flushed().await;
        quiet(&server).await;
        server.close().await;
    }
}
