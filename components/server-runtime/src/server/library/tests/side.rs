//! Folders and places are served from the side that has them.
use std::os::unix::process::ExitStatusExt as _;

use super::{
    folders::{Today, as_admin, ledger_folders, random_change, seed, timeless},
    *,
};
use crate::store::library::{fence::Fence, folders::Change, side::LibraryUnavailable};

/// The switch of a later release, which writes the format.
pub(super) async fn move_contents(server: &Server, dir: &Path) -> Result<()> {
    let ledger = server.home.service.ledger().await.unwrap();
    let floor = floor_of(dir, ledger_format::LIBRARY);
    let commands = commands(&server.home.service);
    let store = &server.store;
    store
        .move_library_contents_for_test(&state(dir), &ledger, &floor, commands)
        .await
}

pub(super) async fn is_home(server: &Server) -> bool {
    server.store.library_home().await.unwrap().is_some()
}

fn change(server: &Server, id: usize, change: &Change) -> Result<(), String> {
    let actor = FolderActor {
        user_id: change.user.clone(),
        sees_all: change.sees_all,
    };
    let id = format!("change-{id}");
    let hub = &server.hub;
    hub.sync_apply_as(&actor, "folders", id, &change.mutation, &change.args)
}

pub(super) fn sidebar(server: &Server) -> Value {
    let folders = server.hub.sync_value("folders");
    assert!(folders["folders"].is_array(), "{folders}");
    folders
}

/// Today's server, and one that moves while its write queue is not empty. Both
/// are stopped or killed after a flush, again and again.
#[tokio::test(flavor = "multi_thread")]
async fn both_sides_give_the_same_folders_over_random_changes_and_restarts() {
    let (mut applied, mut refused) = (0, 0);
    for number in 0..4 {
        let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for dir in [&old_dir, &new_dir] {
            seed(&store(dir.path()).await).await;
        }
        let mut random = StdRng::seed_from_u64(number);
        let mut frozen = None;
        for round in 0..5 {
            let old = Server::start(old_dir.path()).await;
            let new = Server::start(new_dir.path()).await;
            assert_eq!(is_home(&new).await, round > 1);
            assert_eq!(sidebar(&old), sidebar(&new), "seed {number} round {round}");
            for n in 0..30 {
                let n = round * 100 + n;
                if n == 110 {
                    move_contents(&new, new_dir.path()).await.unwrap();
                    assert_eq!(new.store.library_fence().await.unwrap(), Some(Fence::Moved));
                    frozen = Some(new.store.main_library().await.unwrap());
                }
                if n % 100 == 20 {
                    let gone = format!("s{}", 3 + round);
                    for server in [&old, &new] {
                        server.hub.delete_session(&gone);
                        server.create(&format!("new-{n}"));
                    }
                }
                let tree = Today::tree_of(&old.store).await;
                let mut next = random_change(&mut random, &tree, n);
                // With several owners in one folder today's rows are not what
                // its memory has.
                (next.user, next.sees_all) = (Some("alice".into()), false);
                let theirs = change(&old, n, &next);
                assert_eq!(change(&new, n, &next), theirs, "{next:?}");
                if theirs.is_ok() {
                    applied += 1;
                } else {
                    refused += 1;
                }
                assert_eq!(sidebar(&old), sidebar(&new), "{next:?}");
            }
            old.flushed().await;
            new.flushed().await;
            let ours = if is_home(&new).await {
                let mut ours = ledger_folders(&new.home).await;
                // A client can still name a session that is gone. Today that
                // writes to its dead row; here the place stays, and nothing
                // shows it.
                let live = "SELECT id FROM sessions WHERE deleted_at_ms IS NULL";
                let live = rows(&new_dir.path().join("main.sqlite"), live).concat();
                ours.places.retain(|(session, _)| live.contains(session));
                ours
            } else {
                new.store.main_folders().await.unwrap()
            };
            let theirs = old.store.main_folders().await.unwrap();
            assert_eq!(timeless(ours), timeless(theirs), "round {round}");
            if round % 2 == 0 {
                old.stop().await;
                new.stop().await;
            } else {
                old.close().await;
                new.close().await;
            }
        }
        let left = store(new_dir.path()).await.main_library().await.unwrap();
        let folders = frozen.unwrap().folders.folders;
        assert_eq!(left.folders.folders, folders, "an old row was written");
    }
    assert!(applied > 100 && refused > 50, "{applied} {refused}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let server = Server::start(&dir).await;
    if is_home(&server).await {
        let ledger = server.home.service.ledger().await.unwrap();
        server.store.return_library(&ledger).await.unwrap();
    } else {
        move_contents(&server, &dir).await.unwrap();
    }
}

fn kill(dir: &Path, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let ended = Process::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, point)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ended.stderr);
    assert_eq!(ended.status.signal(), Some(9), "{point}: {said}");
}

/// The next start finds one side that answers and takes changes.
#[tokio::test(flavor = "multi_thread")]
async fn a_killed_switch_or_way_back_leaves_one_side_with_every_row() {
    for (point, back, home) in [
        ("after the library mark", false, false),
        ("inside the library commit", false, false),
        ("inside the way back", true, true),
        ("after the library is back", true, false),
        ("after the ledger is cleared", true, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        seed(&store(dir).await).await;
        let server = Server::start(dir).await;
        if back {
            move_contents(&server, dir).await.unwrap();
        }
        let rename = as_admin("rename", json!({"id": "a1", "name": "before"}));
        change(&server, 1, &rename).unwrap();
        let before = sidebar(&server);
        server.stop().await;
        kill(dir, point);

        let server = Server::start(dir).await;
        assert_eq!(is_home(&server).await, home, "{point}");
        let fence = home.then_some(Fence::Moved);
        assert_eq!(server.store.library_fence().await.unwrap(), fence);
        assert_eq!(sidebar(&server), before, "{point}");
        let rename = as_admin("rename", json!({"id": "a1", "name": "after"}));
        change(&server, 2, &rename).unwrap();
        let after = sidebar(&server);
        assert_ne!(after, before);
        server.stop().await;
        let server = Server::start(dir).await;
        assert_eq!(sidebar(&server), after, "{point}");
        if !home {
            // It can be done again.
            move_contents(&server, dir).await.unwrap();
            assert!(is_home(&server).await);
        }
        server.stop().await;
    }
}

/// The ledger is not there. The sessions are, and only folders wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_library_is_neither_guessed_nor_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(&store(dir).await).await;
    let server = Server::start(dir).await;
    move_contents(&server, dir).await.unwrap();
    let before = sidebar(&server);
    let old = server.store.main_library().await.unwrap();
    server.stop().await;

    let away = dir.join("away");
    std::fs::rename(state(dir), &away).unwrap();
    let server = Server::start(dir).await;
    let reason = server.store.library_lost().await;
    assert!(reason.unwrap().contains("no configured Home ledger"));
    let read = server.store.load_session_folders().await.unwrap_err();
    assert!(read.is::<LibraryUnavailable>());
    for (n, next) in [
        as_admin("create", json!({"id": "f1", "name": "F", "parent": null})),
        as_admin("place", json!({"folder": null, "session_ids": ["s1"]})),
        as_admin("remove", json!({"id": "a0"})),
    ]
    .iter()
    .enumerate()
    {
        let refused = change(&server, n, next).unwrap_err();
        assert!(refused.contains("Folders are unavailable"), "{refused}");
    }
    let trash = server
        .hub
        .trash_items(&FolderActor::local(), &["a0".into()], &[], 9);
    assert!(trash.is_err());
    // Nothing of this holds up the write queue.
    server.create("later");
    server.hub.delete_session("s2");
    server.flushed().await;
    assert_eq!(server.hub.session_list().len(), 8);
    let main = server.store.main_library().await.unwrap();
    assert_eq!(main.folders.folders, old.folders.folders);
    server.close().await;

    std::fs::remove_dir_all(state(dir)).unwrap();
    std::fs::rename(&away, state(dir)).unwrap();
    let server = Server::start(dir).await;
    assert_eq!(sidebar(&server)["folders"], before["folders"]);
    server.stop().await;
}
