//! The main Store and the ledger put back from backups of different times. The
//! Trash marks of both are compared before anything can be deleted for ever.
use std::{collections::BTreeMap, os::unix::process::ExitStatusExt as _};

use super::{
    side::{is_home, move_contents},
    trash::{SESSIONS, alice, trash_today, twins},
    *,
};
use crate::store::library::marks::{self, Mark};

const MARKS: &str = "after the marks are corrected";
const STORED: &str = "after the library has the corrected marks";

fn files(dir: &Path) -> [PathBuf; 2] {
    [dir.join("main.sqlite"), state(dir).join("home.sqlite3")]
}

/// A consistent copy of both, as a backup makes it.
fn backup(dir: &Path, name: &str) {
    let to = dir.join(name);
    std::fs::create_dir(&to).unwrap();
    for file in files(dir) {
        let copy = to.join(file.file_name().unwrap());
        let source = Connection::open(&file).unwrap();
        source
            .execute("VACUUM INTO ?", [copy.to_str().unwrap()])
            .unwrap();
    }
}

fn restore(dir: &Path, [main, ledger]: [Option<&str>; 2]) {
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

async fn trash(server: &Server, session: &str, at_ms: i64) {
    let sessions = [session.to_owned()];
    trash_today(server, &[], &sessions, at_ms).await.unwrap();
    // Until the sessions are free again.
    server.flushed().await;
    super::moves::quiet(server).await;
}

async fn restored(server: &Server, session: &str) {
    let sessions = [session.to_owned()];
    server.hub.restore_items(&alice(), &[], &sessions).unwrap();
    server.flushed().await;
}

/// Backup `early`, then other marks, then backup `late`.
async fn two_backups(dir: &Path) {
    let old = tempfile::tempdir().unwrap();
    twins(old.path(), dir).await;
    let server = Server::start(dir).await;
    move_contents(&server, dir).await.unwrap();
    // `b1` goes with `b`.
    for session in ["b", "c", "e", "a2"] {
        trash(&server, session, 1).await;
    }
    backup(dir, "early");
    for session in ["b1", "c", "e"] {
        restored(&server, session).await;
    }
    trash(&server, "d", 2).await;
    trash(&server, "e", 3).await;
    server.hub.delete_session("a2");
    server.flushed().await;
    backup(dir, "late");
    server.close().await;
}

/// The sessions in the Trash as the user sees them.
fn seen(server: &Server) -> BTreeMap<String, Mark> {
    let sessions = SESSIONS.iter().filter_map(|id| {
        let meta = server.hub.session_info(id)?.meta;
        let (at_ms, kept) = (meta.trashed_at_ms?, meta.trash_kept);
        assert!(!kept || meta.trashed_with.is_none());
        Some(((*id).to_owned(), Mark { at_ms, kept }))
    });
    sessions.collect()
}

fn of<const N: usize>(marks: [(&str, i64, bool); N]) -> BTreeMap<String, Mark> {
    let mark = |(id, at_ms, kept): (&str, i64, bool)| (id.into(), Mark { at_ms, kept });
    marks.into_iter().map(mark).collect()
}

/// Everything of the sessions but their marks.
fn rest(dir: &Path) -> Vec<Vec<String>> {
    rows(
        &dir.join("main.sqlite"),
        "SELECT id,status,CAST(queue AS TEXT),CAST(drafts AS TEXT),CAST(next_seq AS TEXT),
                coalesce(CAST(deleted_at_ms AS TEXT),'')
         FROM sessions ORDER BY id",
    )
}

fn may_delete(server: &Server, session: &str) -> Result<Vec<String>, String> {
    let hub = &server.hub;
    let claimed = hub.claim_trash_deletion_batch(session, None, |_| Ok(()));
    if let Ok(claimed) = &claimed {
        for id in claimed {
            hub.set_closing(id, false);
        }
    }
    claimed
}

/// Both sides have the same, and only what both had in the Trash can go.
async fn agrees(server: &Server, expected: &BTreeMap<String, Mark>, when: &str) {
    assert!(is_home(server).await);
    assert_eq!(seen(server), *expected, "{when}");
    let ledger = server.home.service.ledger().await.unwrap();
    assert_eq!(ledger.read(marks::read).unwrap(), *expected, "{when}");
    for (id, mark) in expected {
        let claimed = may_delete(server, id);
        if mark.kept {
            let reason = claimed.unwrap_err();
            assert!(
                reason.contains("Restore it first, then delete it"),
                "{reason}"
            );
        } else {
            // Without `b1`, which went with it once.
            assert_eq!(claimed.unwrap(), std::slice::from_ref(id), "{when}");
        }
    }
}

/// The backups of the main Store and of the ledger, and what is in the Trash
/// then.
type PutBack = ([Option<&'static str>; 2], BTreeMap<String, Mark>);

fn directions() -> [PutBack; 2] {
    [
        (
            [Some("early"), Some("late")],
            of([
                // Its deletion came after the backup of the main Store.
                ("a2", 1, true),
                ("b", 1, false),
                ("b1", 1, true),
                ("c", 1, true),
                ("d", 2, true),
                ("e", 3, false),
            ]),
        ),
        (
            [Some("late"), Some("early")],
            of([
                ("b", 1, false),
                ("b1", 1, true),
                ("c", 1, true),
                ("d", 2, true),
                ("e", 3, false),
            ]),
        ),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mark_that_only_one_backup_has_never_leads_to_a_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    two_backups(dir).await;
    for (from, expected) in directions() {
        restore(dir, from);
        let before = rest(dir);
        for start in ["the first start", "the second start"] {
            let server = Server::start(dir).await;
            agrees(&server, &expected, &format!("{from:?}, {start}")).await;
            server.close().await;
            assert_eq!(rest(dir), before, "nothing else changed");
        }
        // Again the same main Store, or the same ledger: both have the same
        // times now, but nobody has restored the kept ones.
        for again in [[from[0], None], [None, from[1]]] {
            restore(dir, again);
            let server = Server::start(dir).await;
            agrees(&server, &expected, &format!("{from:?}, then {again:?}")).await;
            server.close().await;
        }

        // The user decides: out of the Trash, and then as always.
        let server = Server::start(dir).await;
        for id in ["b1", "c", "d"] {
            restored(&server, id).await;
        }
        trash(&server, "c", 9).await;
        let mut expected = expected;
        expected.remove("b1");
        expected.remove("d");
        expected.extend(of([("c", 9, false)]));
        agrees(&server, &expected, "after the user").await;
        server.close().await;
        let server = Server::start(dir).await;
        agrees(&server, &expected, "after the user and a start").await;
        server.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the tests below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let server = Server::start(&dir).await;
    restored(&server, "c").await;
}

fn killed(dir: &Path, point: &str) {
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

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_correction_ends_the_same_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    two_backups(dir).await;
    for (from, expected) in directions() {
        for points in [&[MARKS][..], &[STORED], &[MARKS, MARKS, STORED]] {
            restore(dir, from);
            for point in points {
                killed(dir, point);
            }
            let server = Server::start(dir).await;
            agrees(&server, &expected, &format!("{from:?} {points:?}")).await;
            server.close().await;
        }
    }
}

/// The user has restored a session, and only the library knows it.
#[tokio::test(flavor = "multi_thread")]
async fn a_killed_way_out_of_the_trash_deletes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    two_backups(dir).await;
    restore(dir, [Some("early"), Some("early")]);
    killed(dir, "after the library has a mark");
    let server = Server::start(dir).await;
    let expected = of([
        ("a2", 1, false),
        ("b", 1, false),
        ("b1", 1, false),
        ("c", 1, true),
        ("e", 1, false),
    ]);
    assert_eq!(seen(&server), expected);
    assert!(may_delete(&server, "c").is_err());
    server.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_work_stays_out_of_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    two_backups(dir).await;
    restore(dir, [Some("late"), Some("early")]);
    let busy = "UPDATE sessions SET status='busy' WHERE id='c'";
    let main = Connection::open(dir.join("main.sqlite")).unwrap();
    assert_eq!(main.execute(busy, []).unwrap(), 1);
    drop(main);
    let server = Server::start(dir).await;
    let mut expected = directions()[1].1.clone();
    expected.remove("c");
    agrees(&server, &expected, "with work").await;
    assert!(!server.hub.session_is_trashed("c"));
    server.close().await;
}

/// Not even what both sides may have in the Trash.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_deleted_while_the_marks_cannot_be_compared() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    two_backups(dir).await;
    let ledger = state(dir).join("home.sqlite3");

    let db = Connection::open(&ledger).unwrap();
    db.execute_batch("ALTER TABLE core_library_trashed RENAME TO away")
        .unwrap();
    drop(db);
    let server = Server::start(dir).await;
    assert!(is_home(&server).await);
    let reason = may_delete(&server, "b").unwrap_err();
    assert!(reason.contains("until Matrix has restarted"));
    server.close().await;
    // Once they can be compared, what was refused is allowed.
    let db = Connection::open(&ledger).unwrap();
    db.execute_batch("ALTER TABLE away RENAME TO core_library_trashed")
        .unwrap();
    drop(db);
    let server = Server::start(dir).await;
    assert_eq!(may_delete(&server, "b").unwrap(), ["b"]);
    server.close().await;

    restore(dir, [Some("late"), None]);
    std::fs::rename(&ledger, dir.join("gone")).unwrap();
    let store = store(dir).await;
    store.locate_library(Some(state(dir)), None).await.unwrap();
    assert!(store.library_lost().await.is_some());
    let hub = Hub::new();
    restore_hub_from_store(&store, &hub).await.unwrap();
    assert!(hub.session_is_trashed("b"));
    let refused = hub.claim_trash_deletion_batch("b", None, |_| Ok(()));
    assert!(refused.is_err());
}
