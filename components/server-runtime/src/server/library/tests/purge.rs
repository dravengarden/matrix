//! Deleting drafts and folders for ever: today's Hub and Store in one server,
//! and the library in another Home.
use std::collections::BTreeSet;

use super::{
    folder_only::{Pair, Seen, TEXT, actor, new_draft},
    folders::{ledger_folders, remove},
    trash::trash_today,
    *,
};
use crate::actor_ledger::WriteClass;
use crate::store::{
    draft_documents::{DraftChange, DraftDocument, PurgeDraftError, PurgeDraftTarget},
    library::{
        documents::{Restore, list, transfers},
        folders::Refused,
        purge::Folders,
        removal::Request as Removing,
        trash::{Request, Sessions},
    },
};

const OWNERS: [&str; 2] = ["alice", "bob"];

fn all() -> FolderActor {
    actor(Some("alice"), true)
}

impl Pair {
    /// Today's drafts and those of the ledger. Only their times differ.
    async fn both(&self, owner: &str) -> [Vec<DraftDocument>; 2] {
        let ledger = self.home.service.ledger().await.unwrap();
        [
            self.today.store.draft_documents(owner).await.unwrap(),
            ledger.read(|db| list(db, owner)).unwrap(),
        ]
    }

    /// The exact time of a draft in the Trash, alone or with its folder.
    async fn times(&self, owner: &str, id: &str) -> [Option<(i64, i64)>; 2] {
        let folders = ledger_folders(&self.home).await.folders;
        self.both(owner).await.map(|drafts| {
            let draft = drafts.iter().find(|draft| draft.id == id)?;
            let folder = folders
                .iter()
                .find(|f| Some(&f.id) == draft.parent_id.as_ref());
            let at = draft
                .trashed_at_ms
                .or_else(|| folder.and_then(|folder| folder.trashed_at_ms));
            Some((draft.revision, at.unwrap_or(1)))
        })
    }

    /// The same request in both. `off` is added to the revision and time.
    async fn purge_drafts(
        &mut self,
        owner: &str,
        ids: &[String],
        off: (i64, i64),
    ) -> std::result::Result<Vec<(String, i64)>, PurgeDraftError> {
        let mut targets = [Vec::new(), Vec::new()];
        for id in ids {
            for (targets, time) in targets.iter_mut().zip(self.times(owner, id).await) {
                let (revision, at) = time.unwrap_or((1, 1));
                targets.push(PurgeDraftTarget {
                    id: id.clone(),
                    expected_revision: revision + off.0,
                    expected_trashed_at_ms: at + off.1,
                });
            }
        }
        let [old, new] = targets;
        let theirs = self.today.store.purge_trashed_drafts(owner, &old).await;
        let step = Command::PurgeDrafts {
            owner: owner.into(),
            targets: new,
        };
        let ours = match self.try_command(step).await {
            Ok(Reply::PurgedDrafts(purged)) => Ok(purged),
            Ok(other) => panic!("{other:?}"),
            Err(error) => Err(error.downcast_ref::<PurgeDraftError>().unwrap().clone()),
        };
        assert_eq!(ours, theirs.unwrap(), "{ids:?}");
        ours
    }

    async fn purge_expired(&mut self, owner: &str, id: &str, off: i64) -> bool {
        let [old, new] = self.times(owner, id).await;
        let at = |time: Option<(i64, i64)>| time.map_or(1, |(_, at)| at) + off;
        let store = &self.today.store;
        let theirs = store.purge_expired_draft(owner, id, at(old)).await.unwrap();
        let step = Command::PurgeExpiredDraft {
            owner: owner.into(),
            document: id.into(),
            trashed_at_ms: at(new),
        };
        let Ok(Reply::PurgedDrafts(ours)) = self.try_command(step).await else {
            panic!("an expired draft has no other answer");
        };
        let theirs: Vec<_> = theirs
            .map(|revision| (id.to_owned(), revision))
            .into_iter()
            .collect();
        assert_eq!(ours, theirs, "{id}");
        !ours.is_empty()
    }

    async fn purge_folders(
        &mut self,
        actor: &FolderActor,
        folders: Vec<(String, Option<i64>)>,
    ) -> Vec<String> {
        let hub = &self.today.hub;
        let exact: Option<Vec<_>> = folders
            .iter()
            .map(|(id, at)| Some((id.clone(), (*at)?)))
            .collect();
        let theirs = match exact {
            Some(exact) => hub.purge_trashed_folders_guarded(actor, &exact),
            None => {
                let ids: Vec<_> = folders.iter().map(|(id, _)| id.clone()).collect();
                hub.purge_trashed_folders(actor, &ids)
            }
        };
        self.today.flushed().await;
        // Every session of this test exists.
        let places = ledger_folders(&self.home).await.places;
        let occupied: BTreeSet<_> = places.into_iter().map(|(_, folder)| folder).collect();
        let request = Removing::Purge(Folders {
            user: actor.user_id.clone(),
            sees_all: actor.sees_all,
            folders,
            occupied: occupied.into_iter().collect(),
        });
        let ours = self.remove(request).await;
        assert_eq!(ours, theirs);
        ours
    }

    async fn remove(&mut self, request: Removing) -> Vec<String> {
        self.turn += 1;
        let id = format!("turn-{}", self.turn);
        let removed = remove(&self.home, &id, request).await.unwrap();
        removed.expect("each ID is new")
    }

    /// Move whole folders with what they hold, in both.
    async fn whole(&mut self, folder: &str, trash: bool, now: i64) -> bool {
        let folders = [folder.to_owned()];
        let request = if trash {
            trash_today(&self.today, &folders, &[], now)
                .await
                .map(|(request, _)| request)
        } else {
            let restored = self.today.hub.restore_items(&all(), &folders, &[]);
            self.today.flushed().await;
            restored.map(|restored| Request {
                user: all().user_id,
                sees_all: true,
                folders: folders.to_vec(),
                sessions: Sessions::Live {
                    members: restored.sessions,
                },
            })
        };
        let Ok(request) = request else {
            return false;
        };
        let operation = format!("whole-{now}");
        self.command(Command::Record {
            operation: operation.clone(),
            request,
        })
        .await
        .unwrap();
        let commit = true;
        let decided = self.command(Command::Decide { operation, commit });
        assert!(matches!(decided.await, Ok(Reply::Final)));
        true
    }
}

/// Requests to delete native conversations in the main Store of a Home.
pub(super) fn native_purges(dir: &Path) -> String {
    let count = "SELECT CAST(count(*) AS TEXT) FROM native_conversation_purges";
    rows(&dir.join("main.sqlite"), count)[0][0].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn drafts_and_folders_are_deleted_like_today_over_random_changes() {
    const CASES: &[&str] = &[
        "folder to the Trash",
        "folder back",
        "draft of the Trash",
        "draft of a folder in the Trash",
        "draft deleted before",
        "Draft changed since Trash was opened; refresh and try again",
        "Only unchanged items still in Trash can be deleted permanently",
        "Provide between 1 and 500 draft targets",
        "Invalid draft id",
        "expired",
        "not expired",
        "folder removed",
        "folder kept",
        "draft left by its folder",
    ];
    let mut seen = Seen::default();
    for seed in 0..20 {
        if seen.enough(seed, CASES) {
            break;
        }
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut pair = Box::pin(Pair::new(old.path(), new.path())).await;
        let conversations = "UPDATE sessions SET agent_session_id='native-'||id";
        pair.store.execute_for_test(conversations).await.unwrap();
        let mut random = StdRng::seed_from_u64(seed);
        let mut ids: Vec<(String, String)> = Vec::new();
        for n in 0..110_i64 {
            let what = format!("seed {seed} step {n}");
            let known = ledger_folders(&pair.home).await.folders;
            let folder = known.choose(&mut random).unwrap().clone();
            let owner = OWNERS[random.gen_range(0..2)];
            match random.gen_range(0..16) {
                0..=2 => {
                    let args = json!({"id": format!("f{n}"), "name": "F", "parent": folder.id});
                    let user = [Some("alice"), Some("bob"), None][random.gen_range(0..3)];
                    pair.folders(user, "create", args).await;
                }
                3..=6 => {
                    let id = format!("d{n}");
                    if pair.draft(owner, &id, 0, new_draft(&folder.id)).await {
                        ids.push((owner.into(), id));
                    }
                }
                7 => {
                    let [live, _] = pair.both(owner).await;
                    let live: Vec<_> = live.iter().filter(|draft| !draft.deleted).collect();
                    if let Some(draft) = live.choose(&mut random) {
                        let trash = DraftChange::Trash;
                        pair.draft(owner, &draft.id, draft.revision, trash).await;
                    }
                }
                8 | 9 => {
                    let moved = pair.whole(&folder.id, true, 1_000 + n).await;
                    seen.add("folder to the Trash", usize::from(moved));
                }
                10 => {
                    let moved = pair.whole(&folder.id, false, 1_000 + n).await;
                    seen.add("folder back", usize::from(moved));
                }
                11 | 12 => {
                    let mut chosen: Vec<_> = ids
                        .iter()
                        .filter(|(of, _)| of == owner)
                        .map(|(_, id)| id.clone())
                        .collect();
                    chosen.shuffle(&mut random);
                    chosen.truncate(random.gen_range(0..3));
                    // The same one twice counts once.
                    chosen.extend(chosen.first().cloned());
                    if random.gen_bool(0.05) {
                        chosen.push("not an id".into());
                    }
                    let off = [(0, 0), (0, 0), (0, 0), (1, 0), (0, 1)][random.gen_range(0..5)];
                    let [before, _] = pair.both(owner).await;
                    match pair.purge_drafts(owner, &chosen, off).await {
                        Ok(purged) => {
                            for (id, _) in purged {
                                let draft = before.iter().find(|draft| draft.id == id);
                                let case = match draft {
                                    Some(draft) if draft.deleted => "draft of the Trash",
                                    Some(_) => "draft of a folder in the Trash",
                                    None => "draft deleted before",
                                };
                                seen.add(case, 1);
                            }
                        }
                        Err(refused) => seen.add(&refused.to_string(), 1),
                    }
                }
                13 => {
                    if let Some((owner, id)) = ids.choose(&mut random).cloned() {
                        let off = i64::from(random.gen_bool(0.2));
                        let purged = pair.purge_expired(&owner, &id, off).await;
                        seen.add(["not expired", "expired"][usize::from(purged)], 1);
                    }
                }
                _ => {
                    let user = actor(Some(owner), random.gen_bool(0.7));
                    let exact = random.gen_bool(0.5);
                    let mut chosen: Vec<_> = known
                        .iter()
                        .map(|folder| {
                            let at = folder.trashed_at_ms.unwrap_or(1);
                            let off = i64::from(random.gen_bool(0.2));
                            (folder.id.clone(), exact.then_some(at + off))
                        })
                        .collect();
                    chosen.shuffle(&mut random);
                    chosen.truncate(3);
                    let asked = chosen.len();
                    let [before, _] = pair.both(owner).await;
                    let gone = pair.purge_folders(&user, chosen).await;
                    seen.add("folder removed", gone.len());
                    seen.add("folder kept", asked.saturating_sub(gone.len()));
                    let left = |draft: &&DraftDocument| {
                        let parent = draft.parent_id.as_ref();
                        !draft.deleted && parent.is_some_and(|parent| gone.contains(parent))
                    };
                    let left = before.iter().filter(left).count();
                    seen.add("draft left by its folder", left);
                }
            }
            pair.agree(&what).await;
            if n % 40 == 39 {
                pair = Box::pin(pair.restart()).await;
                pair.agree(&what).await;
            }
        }
        pair.close().await;
        assert_eq!(native_purges(new.path()), "0");
    }
    seen.require(CASES);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_that_still_moves_is_deleted() {
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut pair = Pair::new(old.path(), new.path()).await;
    let args = json!({"id": "f", "name": "F", "parent": null});
    pair.folders(Some("alice"), "create", args).await;
    for id in ["inside", "alone"] {
        assert!(pair.draft("alice", id, 0, new_draft("f")).await);
    }
    let trash = DraftChange::Trash;
    assert!(pair.draft("alice", "alone", 1, trash).await);
    assert!(pair.whole("f", true, 1_000).await);
    // As if it came out of this session.
    let ledger = pair.home.service.ledger().await.unwrap();
    let from = |tx: &CoreTx<'_, LibraryTables>| {
        let source = "UPDATE core_library_documents SET source_session='s1' WHERE id='alone'";
        assert_eq!(tx.execute(source, [])?, 1);
        Ok(())
    };
    let stored = ledger.core::<LibraryTables, _>(WriteClass::Control, from);
    stored.await.unwrap();
    let target = |id: &str, (expected_revision, expected_trashed_at_ms)| Command::PurgeDrafts {
        owner: "alice".into(),
        targets: vec![PurgeDraftTarget {
            id: id.into(),
            expected_revision,
            expected_trashed_at_ms,
        }],
    };
    let inside = pair.times("alice", "inside").await[1].unwrap();
    let alone = pair.times("alice", "alone").await[1].unwrap();
    let folders = || {
        Removing::Purge(Folders {
            user: Some("alice".into()),
            sees_all: true,
            folders: vec![("f".into(), Some(1_000))],
            occupied: Vec::new(),
        })
    };

    // A restore holds the folder with the draft in it.
    let record = Command::Record {
        operation: "back".into(),
        request: Request {
            user: Some("alice".into()),
            sees_all: true,
            folders: vec!["f".into()],
            sessions: Sessions::Live {
                members: Vec::new(),
            },
        },
    };
    pair.command(record).await.unwrap();
    let before = pair.contents().await;
    let busy = pair.try_command(target("inside", inside)).await;
    assert!(busy.unwrap_err().is::<Refused>());
    assert!(pair.remove(folders()).await.is_empty());
    assert_eq!(pair.contents().await, before);
    let give_up = Command::Decide {
        operation: "back".into(),
        commit: false,
    };
    pair.command(give_up).await.unwrap();

    // A draft on its way into a session.
    let restore = Restore {
        owner: "alice".into(),
        operation: "restore".into(),
        document: "alone".into(),
        session: "s1".into(),
        row: "row".into(),
        row_key: "row-key".into(),
        expected_revision: alone.0,
        expected_trashed_at_ms: alone.1,
    };
    let transfer = "transfer".to_owned();
    let began = Command::RestoreDraft { transfer, restore };
    pair.command(began).await.unwrap();
    assert_eq!(ledger.read(transfers).unwrap().len(), 1);
    let before = pair.contents().await;
    let moving = pair.try_command(target("alone", alone)).await.unwrap_err();
    let moving = moving.downcast_ref::<PurgeDraftError>();
    assert!(matches!(moving, Some(PurgeDraftError::Conflict(_))));
    let expired = Command::PurgeExpiredDraft {
        owner: "alice".into(),
        document: "alone".into(),
        trashed_at_ms: alone.1,
    };
    let expired = pair.try_command(expired).await.unwrap();
    assert!(matches!(expired, Reply::PurgedDrafts(purged) if purged.is_empty()));
    assert_eq!(pair.contents().await, before);
    let end = Command::EndTransfer {
        transfer: "transfer".into(),
        owner: "alice".into(),
        operation: "restore".into(),
        commit: false,
    };
    pair.command(end).await.unwrap();

    // Now both can go, and nothing of their texts stays.
    for (id, times) in [("inside", inside), ("alone", alone)] {
        let purged = pair.try_command(target(id, times)).await.unwrap();
        assert!(matches!(purged, Reply::PurgedDrafts(purged) if purged.len() == 1));
    }
    assert_eq!(pair.remove(folders()).await, ["f"]);
    let tables = "SELECT CAST(count(*) AS TEXT) FROM core_library_documents
        WHERE instr(document,'";
    let left = rows(
        &state(new.path()).join("home.sqlite3"),
        &format!("{tables}{TEXT}')>0"),
    );
    assert_eq!(left[0][0], "0");
    pair.close().await;
}
