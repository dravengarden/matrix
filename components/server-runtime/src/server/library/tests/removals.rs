//! Removing folders with the pinned documents in them.
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::anyhow;

use super::{
    super::removals::{Clear, clear_pins, remove, resume},
    folders::{command, import, ledger_folders, seed},
    *,
};
use crate::store::{
    ProductUser,
    library::{
        folders::{Change, Refused},
        purge::Folders,
        removal::{ATTEMPTS, Answer, Request, Step, accepts, open as open_removals},
    },
    session_pinned_docs::{
        PinnedDocInput, PinnedDocPlacementUpdate, PinnedDocPresentedBy, PinnedDocRevision,
        PinnedDocSourceKind, PinnedDocTitleSource,
    },
};

const PINS: &str =
    "The folder was not deleted because its pinned documents could not be moved; try again";
const CHANGED: &str = "The folder was changed meanwhile; refresh and try again";

struct Home {
    dir: PathBuf,
    store: Store,
    home: OpenedHomeAdmission,
}

impl Home {
    async fn new(dir: &Path) -> Self {
        let store = store(dir).await;
        seed(&store).await;
        let alice = ProductUser {
            id: "alice".into(),
            username: "alice".into(),
            password_algo: "none".into(),
            password_hash: "none".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        };
        store.insert_user(&alice).await.unwrap();
        let owned = "UPDATE sessions SET owner_user_id='alice'";
        store.execute_for_test(owned).await.unwrap();
        let home = open(dir).await;
        import(&store, &home).await;
        let dir = dir.to_owned();
        Self { dir, store, home }
    }

    async fn restart(self) -> Self {
        let Self { dir, store, home } = self;
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        home.shutdown().await.unwrap();
        drop((home, store));
        gone(&runtime).await;
        let (store, home) = (super::store(&dir).await, open(&dir).await);
        Self { dir, store, home }
    }

    /// A pin of Alice in this folder.
    async fn pin(&self, folder: &str) -> String {
        let input = PinnedDocInput {
            presented_by: PinnedDocPresentedBy::Agent,
            source_kind: PinnedDocSourceKind::VascoSpec,
            title: "Plan".into(),
            title_source: PinnedDocTitleSource::Agent,
            summary: None,
            change_id: Some("chg-abcdefgh".into()),
            workspace_path: Some("specs/changes/chg-abcdefgh/plan.md".into()),
            message_id: None,
            draft_id: None,
            resource_plugin_id: None,
            resource_kind: None,
            resource_uri: None,
            resource_key: None,
            request_feedback: false,
            revision: PinnedDocRevision {
                revision_label: "1".into(),
                spec_digest: Some("digest".into()),
                machine_id: None,
                branch: None,
                worktree_head_sha: None,
                closed_commit_sha: None,
            },
        };
        let store = &self.store;
        let made = store.create_or_update_pinned_doc("alice", "s0", None, &input, "text", 1);
        let id = made.await.unwrap().id;
        let place = PinnedDocPlacementUpdate {
            promoted_to_sidebar: Some(true),
            sidebar_folder_id: Some(folder.into()),
            ..Default::default()
        };
        let placed = store.update_pinned_doc_placement("alice", &id, &place, 2);
        assert_eq!(placed.await.unwrap().sidebar_folder_id, folder);
        id
    }

    async fn pinned_in(&self, id: &str) -> String {
        let doc = self.store.get_pinned_doc("alice", id).await.unwrap();
        doc.unwrap().sidebar_folder_id
    }

    async fn has(&self, folder: &str) -> bool {
        let folders = ledger_folders(&self.home).await.folders;
        folders.iter().any(|one| one.id == folder)
    }

    async fn accepts(&self, folder: &str) -> bool {
        let ledger = self.home.service.ledger().await.unwrap();
        ledger.read(|db| accepts(db, "alice", folder)).unwrap()
    }

    async fn open(&self) -> usize {
        let ledger = self.home.service.ledger().await.unwrap();
        ledger.read(open_removals).unwrap().len()
    }

    async fn remove(&self, id: &str, request: Request, clear: Clear) -> Result<Answer> {
        remove(commands(&self.home.service), id.into(), request, clear).await
    }

    /// Only the record, as if the process ended during the clearing.
    async fn record(&self, id: &str, request: Request) -> Answer {
        let operation = id.to_owned();
        let step = Command::Removal(Step::Record { operation, request });
        let reply = commands(&self.home.service).command(step).await.unwrap();
        let Reply::Removal(answer) = reply else {
            panic!("{reply:?}");
        };
        answer
    }

    /// What a start does.
    async fn resume(&self, clear: &Clear) {
        let ledger = self.home.service.ledger().await.unwrap();
        let commands = commands(&self.home.service);
        resume(&*commands, &ledger, i64::MAX, clear).await.unwrap();
    }
}

fn change(user: &str, mutation: &str, args: Value) -> Change {
    Change {
        user: Some(user.into()),
        sees_all: false,
        mutation: mutation.into(),
        args,
    }
}

fn live(folder: &str) -> Request {
    Request::Remove(change("alice", "remove", json!({"id": folder})))
}

fn trashed() -> Request {
    Request::Purge(Folders {
        user: Some("alice".into()),
        sees_all: false,
        folders: vec![("trashed".into(), Some(7))],
        occupied: Vec::new(),
    })
}

/// Fails each time, or hangs, and counts.
fn failing(hangs: bool) -> (Clear, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    let clear: Clear = Arc::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if hangs {
                std::future::pending::<()>().await;
            }
            Err(anyhow!("the pins cannot be written"))
        })
    });
    (clear, count)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pins_are_cleared_before_a_folder_goes_and_twice_is_harmless() {
    for (folder, request) in [("a0", live("a0")), ("trashed", trashed())] {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::new(dir.path()).await;
        let (inside, beside) = (home.pin(folder).await, home.pin("a1").await);
        assert_eq!(home.accepts(folder).await, folder == "a0");

        // The process ends after the clearing, before the folder goes.
        let recorded = home.record("one", request.clone()).await;
        let expected = Answer::Clear {
            folders: vec![("alice".into(), folder.into())],
            attempt: 1,
        };
        assert_eq!(recorded, expected);
        assert!(!home.accepts(folder).await);
        assert!(home.accepts("a1").await);
        let Answer::Clear { folders, .. } = recorded else {
            unreachable!()
        };
        clear_pins(&home.store)(folders).await.unwrap();
        assert_eq!(home.pinned_in(&inside).await, "");

        let home = home.restart().await;
        assert!(home.has(folder).await);
        assert_eq!(home.open().await, 1);
        home.resume(&clear_pins(&home.store)).await;
        assert!(!home.has(folder).await);
        assert_eq!(home.open().await, 0);
        assert_eq!(home.pinned_in(&inside).await, "");
        assert_eq!(home.pinned_in(&beside).await, "a1");

        // The same operation again gives the same answer and does nothing.
        let (clear, count) = failing(false);
        let again = home.remove("one", request, clear).await.unwrap();
        assert_eq!(again, Answer::Removed(vec![folder.into()]));
        assert_eq!(count.load(Ordering::SeqCst), 0);
        home.home.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clearing_that_always_fails_ends_the_removal_and_holds_up_no_folder_change() {
    for (folder, request, hangs) in [
        ("a0", live("a0"), false),
        ("trashed", trashed(), false),
        ("a0", live("a0"), true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::new(dir.path()).await;
        let pin = home.pin(folder).await;
        let before = ledger_folders(&home.home).await;
        let (fails, count) = failing(hangs);
        // While each clearing runs, both users change their folders.
        let service = Arc::downgrade(&home.home.service);
        let calls = count.clone();
        let clear: Clear = Arc::new(move |folders| {
            let (service, failed) = (service.upgrade().unwrap(), fails(folders));
            let n = calls.load(Ordering::SeqCst);
            Box::pin(async move {
                for user in ["alice", "bob"] {
                    let id = format!("{user}{n}");
                    let made = change(user, "create", json!({"id": id, "name": id}));
                    commands(&service).command(Command::Folders(made)).await?;
                }
                failed.await
            })
        });
        let kept = home.remove("one", request.clone(), clear).await.unwrap();
        assert_eq!(kept, Answer::Kept(PINS.into()));
        assert_eq!(
            count.load(Ordering::SeqCst),
            usize::try_from(ATTEMPTS).unwrap()
        );

        // Nothing is removed, and all changes made meanwhile are there.
        let after = ledger_folders(&home.home).await;
        assert_eq!(after.folders.len(), before.folders.len() + 6);
        assert!(before.folders.iter().all(|old| {
            let mut found = after.folders.iter();
            found.any(|new| (&new.id, &new.parent_id) == (&old.id, &old.parent_id))
        }));
        assert_eq!(after.places, before.places);
        assert_eq!(home.pinned_in(&pin).await, folder);

        // The operation is released: pins and a new removal are possible.
        assert_eq!(home.open().await, 0);
        assert_eq!(home.accepts(folder).await, folder == "a0");
        let clear = clear_pins(&home.store);
        let removed = home.remove("one", request, clear).await.unwrap();
        assert_eq!(removed, Answer::Removed(vec![folder.into()]));
        assert_eq!(home.pinned_in(&pin).await, "");
        home.home.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_gives_a_failing_clearing_no_new_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let mut home = Home::new(dir.path()).await;
    // Each process ends during its clearing: only the ledger can count.
    home.record("ends", live("a0")).await;
    for attempt in 2..=ATTEMPTS {
        home = home.restart().await;
        let (operation, busy) = ("ends".to_owned(), false);
        let step = Command::Removal(Step::Retry { operation, busy });
        let again = commands(&home.home.service).command(step).await.unwrap();
        assert!(
            matches!(&again, Reply::Removal(Answer::Clear { attempt: n, .. }) if *n == attempt),
            "{again:?}"
        );
    }
    home = home.restart().await;
    let (clear, count) = failing(false);
    home.resume(&clear).await;
    assert_eq!(count.load(Ordering::SeqCst), 0, "it had its attempts");
    assert_eq!(home.open().await, 0);
    assert!(home.has("a0").await);

    // Here the first clearing ended with the process, and the others fail.
    home.record("fails", live("a0")).await;
    home = home.restart().await;
    let (clear, count) = failing(false);
    home.resume(&clear).await;
    assert_eq!(
        count.load(Ordering::SeqCst),
        usize::try_from(ATTEMPTS - 1).unwrap()
    );
    home = home.restart().await;
    home.resume(&clear).await;
    assert_eq!(
        count.load(Ordering::SeqCst),
        usize::try_from(ATTEMPTS - 1).unwrap()
    );
    assert_eq!(home.open().await, 0);
    assert!(home.has("a0").await);
    // Asking again is a new removal, bounded like the first.
    let kept = home.remove("fails", live("a0"), clear).await.unwrap();
    assert_eq!(kept, Answer::Kept(PINS.into()));
    let all = usize::try_from(2 * ATTEMPTS - 1).unwrap();
    assert_eq!(count.load(Ordering::SeqCst), all);
    let rename = change("alice", "rename", json!({"id": "a0", "name": "Still here"}));
    command(&home.home, "rename", Command::Folders(rename))
        .await
        .unwrap();
    home.home.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_changes_meanwhile_stays() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(dir.path()).await;
    home.record("one", trashed()).await;
    let second = home.remove("two", trashed(), failing(false).0).await;
    let second = second.unwrap_err();
    assert_eq!(
        second.downcast_ref::<Refused>().unwrap().0,
        "Folder is being deleted permanently; try again"
    );
    // It comes back from the Trash.
    let record = Command::Record {
        operation: "back".into(),
        request: crate::store::library::trash::Request {
            user: Some("alice".into()),
            sees_all: false,
            folders: vec!["trashed".into()],
            sessions: crate::store::library::trash::Sessions::Live {
                members: Vec::new(),
            },
        },
    };
    let library = commands(&home.home.service);
    library.command(record).await.unwrap();
    let end = |operation: &str| {
        let operation = operation.to_owned();
        Command::Removal(Step::End { operation })
    };
    let busy = library.command(end("one")).await.unwrap_err();
    assert!(busy.is::<Refused>(), "{busy:#}");
    let decide = Command::Decide {
        operation: "back".into(),
        commit: true,
    };
    library.command(decide).await.unwrap();
    let ended = library.command(end("one")).await.unwrap();
    assert!(matches!(ended, Reply::Removal(Answer::Kept(reason)) if reason == CHANGED));
    assert!(home.has("trashed").await);
    assert!(home.accepts("trashed").await);
    drop(library);
    home.home.shutdown().await.unwrap();
}
