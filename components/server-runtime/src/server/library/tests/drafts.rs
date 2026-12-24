//! Drafts of today in one Store, and the same changes in the library of another
//! Home.
use super::{
    super::transfers::{answer, moving},
    folders::{Today, command, import, seed},
    *,
};
use crate::{
    actor_ledger::WriteClass,
    matrix_session_rules::transfer::{Answer, Direction, Move, Row},
    model::QueuedMessage,
    store::{
        draft_documents::{
            AtomicArchiveDraftArgs, AtomicRestoreDraftArgs, AtomicRestoreOutcome,
            DraftArchiveOptions, DraftChange, DraftDocument, DraftKind, DraftMutation, DraftResult,
        },
        library::{
            documents::{Drafts, Origin, Restore, list, page, transfers},
            folders::{Change, Refused},
        },
    },
};

/// In every text, to look for it where it must not be.
const TEXT: &str = "private-text";
const OWNERS: [&str; 2] = ["alice", "bob"];

struct Pair {
    today: Today,
    dir: PathBuf,
    store: Store,
    home: OpenedHomeAdmission,
    /// The waiting messages of each session, the same in both.
    drafts: HashMap<String, Vec<QueuedMessage>>,
    turn: usize,
}

async fn copy_of(old: &Path, new: &Path) -> Store {
    let copy = new.join("main.sqlite").display().to_string();
    let source = Connection::open(old.join("main.sqlite")).unwrap();
    source.execute("VACUUM INTO ?", [copy]).unwrap();
    store(new).await
}

pub(super) async fn import_drafts(store: &Store, home: &OpenedHomeAdmission) -> Drafts {
    let drafts = store.main_drafts().await.unwrap();
    let rows = drafts.clone();
    let ledger = home.service.ledger().await.unwrap();
    ledger
        .core::<LibraryTables, _>(WriteClass::Control, move |tx| rows.import(tx))
        .await
        .unwrap();
    drafts
}

fn sha(mutation: &DraftMutation) -> String {
    hex_sha256(&serde_json::to_vec(mutation).unwrap())
}

fn without_times(result: DraftResult) -> DraftResult {
    let timeless = |mut document: DraftDocument| {
        document.updated_at_ms = 0;
        document.trashed_at_ms = document.trashed_at_ms.map(|_| 0);
        document
    };
    match result {
        DraftResult::Applied(document) => DraftResult::Applied(timeless(document)),
        DraftResult::Conflict(document) => DraftResult::Conflict(document.map(timeless)),
        other => other,
    }
}

impl Pair {
    async fn new(old: &Path, new: &Path) -> Self {
        let first = store(old).await;
        seed(&first).await;
        let store = copy_of(old, new).await;
        let home = open(new).await;
        let (folders, _) = import(&store, &home).await;
        import_drafts(&store, &home).await;
        let tree = folders.tree().unwrap();
        Self {
            today: Today { tree, store: first },
            dir: new.to_owned(),
            store,
            home,
            drafts: HashMap::new(),
            turn: 0,
        }
    }

    async fn ledger(&self) -> Drafts {
        let ledger = self.home.service.ledger().await.unwrap();
        ledger.read(Drafts::read).unwrap()
    }

    async fn command(&mut self, step: Command) -> Result<Reply> {
        self.turn += 1;
        let reply = command(&self.home, &format!("turn-{}", self.turn), step).await?;
        Ok(serde_json::from_value(reply.expect("each ID is new")).unwrap())
    }

    async fn change(&mut self, owner: &str, mutation: DraftMutation) -> DraftResult {
        let shared: Vec<_> = self
            .today
            .tree
            .folders()
            .iter()
            .filter(|f| f.owner_user_id.as_deref().is_none_or(|id| id == owner))
            .cloned()
            .collect();
        let options = DraftArchiveOptions::default();
        let expected = self
            .today
            .store
            .mutate_draft_document_with_options(owner, &mutation, &shared, &options)
            .await
            .unwrap();
        let draft = Draft {
            owner: owner.into(),
            request_hash: sha(&mutation),
            mutation: mutation.clone(),
            origin: None,
            folders: Vec::new(),
        };
        let (named, _kept) = self.home.service.drafts.put(draft).unwrap();
        let reply = self.command(Command::Draft(named)).await.unwrap();
        let Reply::Draft { result, folder } = reply else {
            panic!("{reply:?}");
        };
        let result = without_times(*result);
        assert_eq!(result, without_times(expected.result), "{mutation:?}");
        assert_eq!(folder.map(|f| *f), expected.imported_folder, "{mutation:?}");
        if let Some(folder) = expected.imported_folder {
            self.today.tree.adopt_imported_live(folder);
        }
        result
    }

    /// Both have the same drafts, apart from the time of each write.
    async fn agree(&self, what: &str) {
        let (mut ours, mut theirs) = (
            self.ledger().await,
            self.today.store.main_drafts().await.unwrap(),
        );
        ours.forget_times();
        theirs.forget_times();
        assert_eq!(ours, theirs, "{what}");
    }

    /// Ten minutes pass, in both.
    async fn wait(&self) {
        for table in ["draft_documents", "draft_document_history"] {
            let query = format!(
                "UPDATE {table} SET value=json_set(value,'$.updated_at_ms',
                     json_extract(value,'$.updated_at_ms')-600000)"
            );
            self.today.store.execute_for_test(&query).await.unwrap();
        }
        let ledger = self.home.service.ledger().await.unwrap();
        ledger
            .core::<LibraryTables, _>(WriteClass::Control, |tx| {
                for (table, column) in [
                    ("core_library_documents", "document"),
                    ("core_library_document_history", "value"),
                ] {
                    tx.execute(
                        &format!(
                            "UPDATE {table} SET {column}=json_set({column},'$.updated_at_ms',
                                 json_extract({column},'$.updated_at_ms')-600000)"
                        ),
                        [],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
    }

    /// A start ends what is left as the sessions have decided.
    async fn restart(self) -> Self {
        let Self {
            today,
            dir,
            store,
            home,
            drafts,
            turn,
        } = self;
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        home.shutdown().await.unwrap();
        drop((home, store));
        gone(&runtime).await;
        let (store, home) = (super::store(&dir).await, open(&dir).await);
        let pair = Self {
            today,
            dir,
            store,
            home,
            drafts,
            turn,
        };
        let hub = Hub::new();
        settle_drafts(&hub, &pair.store, &pair.home.service)
            .await
            .unwrap();
        let ledger = pair.home.service.ledger().await.unwrap();
        assert_eq!(ledger.read(transfers).unwrap(), []);
        assert_eq!(pair.store.open_draft_transfers().await.unwrap(), []);
        pair
    }

    async fn end(&mut self, id: &str, owner: &str, operation: &str, commit: bool) -> Reply {
        let end = Command::EndTransfer {
            transfer: id.into(),
            owner: owner.into(),
            operation: operation.into(),
            commit,
        };
        self.command(end).await.unwrap()
    }

    /// The session answers one attempt.
    async fn moves(
        &self,
        session: &str,
        id: &str,
        direction: Direction,
        draft: &str,
        drafts: &[QueuedMessage],
    ) -> Answer {
        let draft = draft.to_owned();
        let row = match direction {
            Direction::Take => Row::Absent,
            Direction::Give => Row::Present,
        };
        let command = moving(Move { direction, draft }, row);
        let lists = Some((Vec::new(), drafts.to_vec()));
        let record = answer(&self.store, session, id, command, lists).await;
        record.unwrap().unwrap().answer
    }

    /// Nobody sees the draft of an open transfer.
    async fn hidden(&self, owner: &str, id: &str) {
        let ledger = self.home.service.ledger().await.unwrap();
        let shown = ledger.read(|db| list(db, owner)).unwrap();
        assert!(shown.iter().all(|document| document.id != id));
    }

    /// One session draft into the Trash. The process ends at `stop`.
    async fn archive(mut self, owner: &str, session: &str, n: usize, stop: Stop) -> Self {
        let row = QueuedMessage {
            id: format!("q{n}"),
            text: format!("{TEXT} {n}"),
            content: vec![json!({"type": "text", "text": format!("{TEXT} {n}")})],
            cmid: (n % 2 == 0).then(|| format!("cmid-{n}")),
            ..serde_json::from_value(json!({"id": ""})).unwrap()
        };
        let before = self.drafts.entry(session.into()).or_default().clone();
        let with: Vec<_> = before.iter().cloned().chain([row.clone()]).collect();
        for store in [&self.today.store, &self.store] {
            store.update_pending(session, &[], &with).await.unwrap();
        }
        let mutation = DraftMutation {
            operation_id: format!("archive-{n}"),
            document_id: format!("sd-{n}"),
            expected_revision: 0,
            change: DraftChange::Create {
                kind: DraftKind::Document,
                title: format!("Session draft {n}"),
                parent_id: None,
                body: row.text.clone(),
                attachments: Vec::new(),
                trashed: true,
                source_session_id: Some(session.into()),
            },
        };
        let raw = serde_json::to_string(&row.content).unwrap();
        let options = DraftArchiveOptions {
            raw_content_json: Some(&raw),
            source_is_recovery: n % 3 == 0,
            allow_session_provenance: true,
            ..Default::default()
        };
        let archived = self
            .today
            .store
            .atomic_archive_session_draft(AtomicArchiveDraftArgs {
                owner,
                session_id: session,
                mutation: &mutation,
                shared_folders: &[],
                opts: &options,
                next_queue: &[],
                next_drafts: &before,
            })
            .await
            .unwrap();
        let draft = Draft {
            owner: owner.into(),
            request_hash: sha(&mutation),
            mutation: mutation.clone(),
            origin: Some(Origin {
                raw_content_json: Some(raw.clone()),
                source_origin_json: None,
                is_recovery: n % 3 == 0,
            }),
            folders: Vec::new(),
        };
        let (named, _kept) = self.home.service.drafts.put(draft.clone()).unwrap();
        let row_key = row.cmid.clone().unwrap_or(row.id);
        let begin = |id: &str| Command::ArchiveDraft {
            transfer: id.into(),
            draft: named.clone(),
            session: session.into(),
            row_key: row_key.clone(),
        };
        let (first, second) = (format!("first-{n}"), format!("second-{n}"));
        let earlier = self.ledger().await;
        for id in [&first, &second] {
            // Asked again, it names the attempt that is open.
            let reply = self.command(begin(id)).await.unwrap();
            let Reply::Transfer(Began::Recorded { transfer, document }) = reply else {
                panic!("{reply:?}");
            };
            assert_eq!(transfer, first);
            let document = without_times(DraftResult::Applied(*document));
            assert_eq!(document, without_times(archived.clone()));
        }
        self.hidden(owner, &mutation.document_id).await;
        let operation = &mutation.operation_id;
        let mut id = &first;
        if stop == Stop::AfterRecord {
            self = Box::pin(self.restart()).await;
            assert_eq!(self.ledger().await, earlier, "nothing has moved");
            // The same operation is a new attempt; the old one cannot end it.
            let (_, _again) = self.home.service.drafts.put(draft.clone()).unwrap();
            id = &second;
            self.command(begin(id)).await.unwrap();
            for commit in [true, false] {
                let late = self.end(&first, owner, operation, commit).await;
                assert!(matches!(late, Reply::Aborted));
            }
            self.hidden(owner, &mutation.document_id).await;
        }
        let answered = self.moves(session, &first, Direction::Give, &row_key, &before);
        let given_up = stop == Stop::AfterRecord;
        assert_eq!(answered.await == Answer::Moved, !given_up);
        if given_up {
            let answered = self.moves(session, id, Direction::Give, &row_key, &before);
            assert_eq!(answered.await, Answer::Moved);
        }
        if stop == Stop::AfterSession {
            self = Box::pin(self.restart()).await;
        } else {
            let ended = self.end(id, owner, operation, true).await;
            assert!(matches!(ended, Reply::Final));
        }
        assert!(matches!(
            self.end(id, owner, operation, false).await,
            Reply::Final
        ));
        // Asked again after the end, it is archived already.
        let (_, _again) = self.home.service.drafts.put(draft).unwrap();
        let reply = self.command(begin("late")).await.unwrap();
        assert!(matches!(reply, Reply::Transfer(Began::Archived(_))));
        self
    }

    /// The oldest archived draft back into its session.
    async fn restore(mut self, n: usize, stop: Stop) -> Self {
        let ledger = self.home.service.ledger().await.unwrap();
        let found = OWNERS.into_iter().find_map(|owner| {
            let ours = ledger.read(|db| list(db, owner)).unwrap();
            let mut ours = ours.into_iter();
            let archived = ours.find(|d| d.deleted && d.source_session_id.is_some());
            archived.map(|document| (owner, document))
        });
        drop(ledger);
        let Some((owner, document)) = found else {
            return self;
        };
        let session = document.source_session_id.clone().unwrap();
        let (operation, cmid) = (format!("restore-{n}"), format!("restored-{n}"));
        let row: QueuedMessage =
            serde_json::from_value(json!({"id": format!("r{n}"), "text": "back", "cmid": cmid}))
                .unwrap();
        let mut after = self.drafts.entry(session.clone()).or_default().clone();
        after.push(row.clone());
        self.drafts.insert(session.clone(), after.clone());

        let theirs = self.today.store.draft_document(owner, &document.id);
        let theirs = theirs.await.unwrap().unwrap();
        let restored = self
            .today
            .store
            .atomic_restore_session_draft(AtomicRestoreDraftArgs {
                owner,
                session_id: &session,
                draft_id: &document.id,
                operation_id: &operation,
                expected_revision: theirs.revision,
                expected_trashed_at_ms: theirs.trashed_at_ms.unwrap(),
                restored_row_id: &row.id,
                next_queue: &[],
                next_drafts: &after,
            })
            .await
            .unwrap();
        assert!(matches!(restored, AtomicRestoreOutcome::Committed { .. }));

        let restore = Restore {
            owner: owner.into(),
            operation: operation.clone(),
            session: session.clone(),
            document: document.id.clone(),
            expected_revision: document.revision,
            expected_trashed_at_ms: document.trashed_at_ms.unwrap(),
            row: row.id,
            row_key: cmid.clone(),
        };
        let begin = |id: &str| Command::RestoreDraft {
            transfer: id.into(),
            restore: restore.clone(),
        };
        let stale = Command::RestoreDraft {
            transfer: "stale".into(),
            restore: Restore {
                expected_revision: document.revision + 1,
                ..restore.clone()
            },
        };
        let (first, second) = (format!("first-r{n}"), format!("second-r{n}"));
        let mut id = &first;
        let reply = self.command(stale).await.unwrap();
        assert!(matches!(reply, Reply::Transfer(Began::Conflict(_))));
        let earlier = self.ledger().await;
        for id in [&first, &second] {
            let reply = self.command(begin(id)).await.unwrap();
            let Reply::Transfer(Began::Recorded { transfer, .. }) = reply else {
                panic!("{reply:?}");
            };
            assert_eq!(transfer, first);
        }
        self.hidden(owner, &document.id).await;
        if stop == Stop::AfterRecord {
            self = Box::pin(self.restart()).await;
            assert_eq!(self.ledger().await, earlier, "nothing has moved");
            id = &second;
            self.command(begin(id)).await.unwrap();
            for commit in [true, false] {
                let late = self.end(&first, owner, &operation, commit).await;
                assert!(matches!(late, Reply::Aborted));
            }
            self.hidden(owner, &document.id).await;
        }
        let answered = self.moves(&session, &first, Direction::Take, &cmid, &after);
        let given_up = stop == Stop::AfterRecord;
        assert_eq!(answered.await == Answer::Moved, !given_up);
        if given_up {
            let answered = self.moves(&session, id, Direction::Take, &cmid, &after);
            assert_eq!(answered.await, Answer::Moved);
        }
        if stop == Stop::AfterSession {
            self = Box::pin(self.restart()).await;
        } else {
            let ended = self.end(id, owner, &operation, true).await;
            assert!(matches!(ended, Reply::Final));
        }
        let reply = self.command(begin("late")).await.unwrap();
        assert!(matches!(
            reply,
            Reply::Transfer(Began::Restored { row: Some(_) })
        ));
        self
    }
}

/// Where the process ends in a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Never,
    AfterRecord,
    AfterSession,
}

pub(super) fn random_mutation(
    random: &mut StdRng,
    drafts: &[DraftDocument],
    n: usize,
) -> DraftMutation {
    let folders = ["a0", "a1", "trashed", "b0", "shared", "unknown"];
    let known = drafts.choose(random).cloned();
    let mut parent = || match random.gen_range(0..4) {
        0 => None,
        1 => drafts
            .iter()
            .find(|d| d.kind == DraftKind::Folder)
            .map(|d| d.id.clone()),
        _ => folders.choose(random).map(|id| (*id).to_owned()),
    };
    let parent_id = parent();
    let new = known.is_none() || random.gen_bool(0.25);
    let body = format!("{TEXT} {n}");
    let change = match random.gen_range(0..if new { 1 } else { 9 }) {
        0 => DraftChange::Create {
            kind: [DraftKind::Document, DraftKind::Folder][usize::from(n % 5 == 0)],
            title: ["Draft", " "][usize::from(n % 11 == 0)].into(),
            parent_id,
            body: if n % 5 == 0 { String::new() } else { body },
            attachments: Vec::new(),
            trashed: n % 7 == 0,
            source_session_id: (n % 13 == 0).then(|| "s1".into()),
        },
        1 | 2 => DraftChange::WriteText { body },
        3 => DraftChange::Write {
            body,
            attachments: vec![json!({"id": format!("att-{n}"), "block": {"type": "image"}})],
        },
        4 => DraftChange::Rename {
            title: format!("Renamed {n}"),
        },
        5 => DraftChange::Move { parent_id },
        6 => DraftChange::Trash,
        _ => DraftChange::Restore,
    };
    let creates = matches!(change, DraftChange::Create { .. });
    let known = known.filter(|_| !creates || n % 17 == 0);
    let expected_revision = known.as_ref().map_or(0, |d| match &change {
        DraftChange::Create { .. } => 0,
        DraftChange::Write { .. } | DraftChange::WriteText { .. } => d.body_revision,
        DraftChange::Rename { .. } | DraftChange::Move { .. } => d.metadata_revision,
        DraftChange::Trash | DraftChange::Restore => d.revision,
    });
    DraftMutation {
        operation_id: format!("op-{n}"),
        document_id: known.map_or_else(|| format!("d{n}"), |d| d.id),
        // Some come from a client that has not seen the last change.
        expected_revision: expected_revision + i64::from(random.gen_bool(0.1)),
        change,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn drafts_change_like_today_over_random_changes_and_restarts() {
    let (mut applied, mut refused, mut moved, mut ended) = (0, 0, 0, 0);
    for seed_number in 0..4 {
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut pair = Pair::new(old.path(), new.path()).await;
        let mut random = StdRng::seed_from_u64(seed_number);
        let mut sent: Vec<(&str, DraftMutation)> = Vec::new();
        for n in 1..120 {
            let owner = OWNERS[usize::from(random.gen_bool(0.3))];
            let what = format!("seed {seed_number} step {n}");
            match random.gen_range(0..20) {
                0..=12 => {
                    let known = pair.today.store.draft_documents(owner).await.unwrap();
                    let mutation = random_mutation(&mut random, &known, n);
                    sent.push((owner, mutation.clone()));
                    match Box::pin(pair.change(owner, mutation)).await {
                        DraftResult::Applied(_) => applied += 1,
                        _ => refused += 1,
                    }
                }
                13 if !sent.is_empty() => {
                    // Again, and once with other content under the same ID.
                    let (owner, mut mutation) = sent.choose(&mut random).unwrap().clone();
                    Box::pin(pair.change(owner, mutation.clone())).await;
                    mutation.expected_revision += 1;
                    Box::pin(pair.change(owner, mutation)).await;
                }
                14 => {
                    // The drafts in it move up.
                    let ids = ["a0", "a1"];
                    let folder = *ids.choose(&mut random).unwrap();
                    let change = |mutation: &str, args| Change {
                        user: Some("alice".into()),
                        sees_all: false,
                        mutation: mutation.into(),
                        args,
                    };
                    let remove = change("remove", json!({"id": folder}));
                    let back = json!({"id": folder, "name": folder, "parent": null});
                    for change in [remove, change("create", back)] {
                        let expected = pair.today.change(&change).await;
                        let ours = pair.command(Command::Folders(change)).await;
                        match expected {
                            Ok(()) => drop(ours.unwrap()),
                            Err(reason) => {
                                let error = ours.unwrap_err();
                                assert_eq!(error.downcast_ref::<Refused>().unwrap().0, reason);
                            }
                        }
                        pair.agree(&what).await;
                    }
                }
                15 | 16 => pair.wait().await,
                turn => {
                    let stop = [Stop::Never, Stop::AfterRecord, Stop::AfterSession]
                        [random.gen_range(0..3)];
                    let session = format!("s{}", random.gen_range(0..3));
                    pair = if turn == 19 {
                        Box::pin(pair.restore(n, stop)).await
                    } else {
                        Box::pin(pair.archive(owner, &session, n, stop)).await
                    };
                    moved += 1;
                    ended += usize::from(stop != Stop::Never);
                }
            }
            pair.agree(&what).await;
            if n % 40 == 0 {
                pair = Box::pin(pair.restart()).await;
                pair.agree(&what).await;
            }
        }
        for owner in OWNERS {
            let ledger = pair.home.service.ledger().await.unwrap();
            for deleted in [false, true] {
                let ours = ledger.read(|db| page(db, owner, Some("d2"), 5, deleted));
                let theirs = pair
                    .today
                    .store
                    .draft_documents_page(owner, Some("d2"), 5, deleted);
                let ids = |page: Vec<DraftDocument>| -> Vec<_> {
                    page.into_iter().map(|document| document.id).collect()
                };
                assert_eq!(ids(ours.unwrap()), ids(theirs.await.unwrap()));
            }
        }
        pair.home.shutdown().await.unwrap();
        // The log of the actor names the changes and has none of the texts.
        let kept = rows(
            &state(new.path()).join("home.sqlite3"),
            &format!(
                "SELECT CAST(count(*) AS TEXT),
                        CAST(coalesce(sum(instr(CAST(record AS TEXT),'{TEXT}')>0
                            OR instr(CAST(state AS TEXT),'{TEXT}')>0),0) AS TEXT)
                 FROM history"
            ),
        );
        assert_ne!(kept[0][0], "0");
        assert_eq!(kept[0][1], "0");
    }
    println!("{applied} applied, {refused} refused, {moved} transfers, {ended} ended early");
    assert!(applied > 100 && refused > 50 && moved > 30 && ended > 15);
}

#[tokio::test(flavor = "multi_thread")]
async fn drafts_are_imported_once_and_repaired_before() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    seed(&store).await;
    let change = |id: &str, n: usize, expected_revision, change| DraftMutation {
        operation_id: format!("{id}-{n}"),
        document_id: id.into(),
        expected_revision,
        change,
    };
    let create = |body: &str| DraftChange::Create {
        kind: DraftKind::Document,
        title: "T".into(),
        parent_id: None,
        body: body.into(),
        attachments: Vec::new(),
        trashed: false,
        source_session_id: None,
    };
    for mutation in [
        change("kept", 1, 0, create("one")),
        change("kept", 2, 1, DraftChange::WriteText { body: "two".into() }),
        change("trashed", 1, 0, create("three")),
        change("trashed", 2, 1, DraftChange::Trash),
    ] {
        let result = store.mutate_draft_document("alice", &mutation).await;
        assert!(matches!(result.unwrap(), DraftResult::Applied(_)));
    }
    // As a release without these rows would leave it.
    store
        .execute_for_test("DELETE FROM draft_document_trash_meta")
        .await
        .unwrap();
    let home = open(dir).await;
    import(&store, &home).await;
    let imported = import_drafts(&store, &home).await;
    assert_eq!(imported.counts(), [2, 1, 4, 0]);
    let ledger = home.service.ledger().await.unwrap();
    assert_eq!(ledger.read(Drafts::read).unwrap(), imported);
    let trashed = ledger.read(|db| list(db, "alice")).unwrap();
    assert!(trashed[1].deleted && trashed[1].trashed_at_ms.is_some());
    let again = ledger
        .core::<LibraryTables, _>(WriteClass::Control, move |tx| imported.import(tx))
        .await;
    assert!(again.unwrap_err().to_string().contains("already has"));

    // A command that outlives its caller has no text and changes nothing.
    let mutation = change("late", 1, 0, create("late"));
    let draft = Draft {
        owner: "alice".into(),
        request_hash: sha(&mutation),
        mutation,
        origin: None,
        folders: Vec::new(),
    };
    let (named, kept) = home.service.drafts.put(draft).unwrap();
    drop(kept);
    let late = command(&home, "late", Command::Draft(named)).await;
    assert!(late.unwrap_err().to_string().contains("is gone"));
    drop(ledger);
    home.shutdown().await.unwrap();
}

/// `{"a":{"a":…}}`
fn nested(levels: usize) -> String {
    format!("{}1{}", r#"{"a":"#.repeat(levels), "}".repeat(levels))
}

/// The most a client can send: a request with a deeper value is not read.
fn deepest(request: impl Fn(&str) -> String) -> (usize, DraftMutation) {
    let read = |levels: usize| serde_json::from_str(&request(&nested(levels))).ok();
    let found = (1..200)
        .rev()
        .find_map(|levels| Some((levels, read(levels)?)));
    let (levels, mutation) = found.unwrap();
    assert!((100..128).contains(&levels), "{levels}");
    (levels, mutation)
}

/// To measure what each step needs, the size of the stack in bytes. Give
/// `RUST_MIN_STACK` the same value for the thread that writes the ledger.
const STACK: &str = "MATRIX_TEST_STACK";
/// `small`, `large`, `deep` or both of the last two.
const SHAPE: &str = "MATRIX_TEST_DRAFT_SHAPE";

/// The most that an owner can store: 2 MiB of text and nearly 8 MiB of
/// attachments, one of them as deep as a request may be.
fn draft_of(shape: &str) -> DraftMutation {
    let large = matches!(shape, "large" | "both");
    let deep = matches!(shape, "deep" | "both");
    let body = "x".repeat(if large { 2 * 1024 * 1024 } else { 10 });
    let filler = "y".repeat(if large { 80_000 } else { 10 });
    let others: String = (1..if large { 100 } else { 1 })
        .map(|n| format!(r#",{{"id":"a{n}","block":"{filler}"}}"#))
        .collect();
    let request = |value: &str| {
        format!(
            r#"{{"operation_id":"create","document_id":"most","expected_revision":0,"change":{{"type":"create","kind":"document","title":"T","parent_id":null,"body":"{body}","attachments":[{{"id":"a0","block":{value}}}{others}]}}}}"#
        )
    };
    let (levels, create) = if deep {
        deepest(request)
    } else {
        (1, serde_json::from_str(&request(&nested(1))).unwrap())
    };
    println!("{shape}: {levels} levels, {} bytes", request("1").len());
    create
}

/// Every step of a draft: as the client sends it, in the library, in the code
/// of today, and on the move from the main Store to `other`.
async fn every_step(store: &Store, home: &OpenedHomeAdmission, other: &OpenedHomeAdmission) {
    let shape = std::env::var(SHAPE).unwrap_or_else(|_| "both".into());
    let create = draft_of(&shape);
    let step = async |mutation: DraftMutation, origin: Option<Origin>| {
        let draft = Draft {
            owner: "alice".into(),
            request_hash: sha(&mutation),
            mutation: mutation.clone(),
            origin: origin.clone(),
            folders: Vec::new(),
        };
        let (named, _kept) = home.service.drafts.put(draft).unwrap();
        let next = match origin {
            Some(_) => Command::ArchiveDraft {
                transfer: "archive".into(),
                draft: named,
                session: "s0".into(),
                row_key: "row".into(),
            },
            None => Command::Draft(named),
        };
        let reply = command(home, &mutation.operation_id, next).await;
        let document = match serde_json::from_value(reply.unwrap().unwrap()).unwrap() {
            Reply::Transfer(Began::Recorded { document, .. }) => *document,
            Reply::Draft { result, .. } => match *result {
                DraftResult::Applied(document) => document,
                other => panic!("not applied: {}", format!("{other:?}").len()),
            },
            _ => panic!("no draft"),
        };
        // As the client gets it.
        let text = serde_json::to_string(&document).unwrap();
        assert!(serde_json::from_str::<DraftDocument>(&text).unwrap() == document);
        document
    };
    let ledger = home.service.ledger().await.unwrap();
    let first = step(create.clone(), None).await;
    let change = |n: i64, change| DraftMutation {
        operation_id: format!("change-{n}"),
        document_id: "most".into(),
        expected_revision: n,
        change,
    };
    let body = first.body.replace('x', "z");
    step(change(1, DraftChange::WriteText { body }), None).await;
    step(change(2, DraftChange::Trash), None).await;
    let kept = ledger.read(Drafts::read).unwrap();
    assert_eq!(kept.counts(), [1, 1, 3, 0]);

    // The same from a session and back into it.
    let DraftChange::Create {
        body, attachments, ..
    } = &create.change
    else {
        unreachable!();
    };
    let archived = DraftMutation {
        operation_id: "archive".into(),
        document_id: "sd".into(),
        expected_revision: 0,
        change: DraftChange::Create {
            kind: DraftKind::Document,
            title: "T".into(),
            parent_id: None,
            body: body.clone(),
            attachments: attachments.clone(),
            trashed: true,
            source_session_id: Some("s0".into()),
        },
    };
    let origin = Origin {
        raw_content_json: Some(serde_json::to_string(attachments).unwrap()),
        ..Origin::default()
    };
    let archived = step(archived, Some(origin)).await;
    let end = |operation: &str| Command::EndTransfer {
        transfer: operation.into(),
        owner: "alice".into(),
        operation: operation.into(),
        commit: true,
    };
    let ended = command(home, "end-1", end("archive")).await.unwrap();
    assert_eq!(ended, Some(json!("final")));
    let restore = Command::RestoreDraft {
        transfer: "restore".into(),
        restore: Restore {
            owner: "alice".into(),
            operation: "restore".into(),
            session: "s0".into(),
            document: "sd".into(),
            expected_revision: 1,
            expected_trashed_at_ms: archived.trashed_at_ms.unwrap(),
            row: "row".into(),
            row_key: "row".into(),
        },
    };
    let began = command(home, "restore", restore).await.unwrap().unwrap();
    assert!(began["transfer"]["recorded"].is_object());
    let ended = command(home, "end-2", end("restore")).await.unwrap();
    assert_eq!(ended, Some(json!("final")));

    let today = Box::pin(store.mutate_draft_document("alice", &create));
    assert!(matches!(today.await.unwrap(), DraftResult::Applied(_)));
    let imported = Box::pin(import_drafts(store, other)).await;
    assert_eq!(imported.counts(), [1, 0, 1, 0]);
}

fn on<T: Send, F: Future<Output = T>>(
    runtime: &tokio::runtime::Runtime,
    stack: usize,
    work: impl FnOnce() -> F + Send,
) -> T {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(stack);
        let running = thread.spawn_scoped(scope, || runtime.block_on(work()));
        running.unwrap().join().unwrap()
    })
}

/// The caller, the workers and the writer of the ledger each have a stack of
/// the default size, 2 MiB. Size only adds to the heap, and a request nests no
/// deeper than the JSON reader allows.
#[test]
fn the_largest_and_deepest_draft_fits_a_default_stack() {
    const LARGE: usize = 64 * 1024 * 1024;
    let stack = std::env::var(STACK).map_or(2 * 1024 * 1024, |size| size.parse().unwrap());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(stack)
        .enable_all()
        .build()
        .unwrap();
    let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // Opening a Home reads the keys of its devices, which needs more stack in a
    // debug build than all of the drafts.
    let (store, home, other) = on(&runtime, LARGE, || async {
        let store = store(dir.path()).await;
        seed(&store).await;
        let mut homes = Vec::new();
        for dir in [&dir, &other] {
            let home = open(dir.path()).await;
            import(&store, &home).await;
            homes.push(home);
        }
        let other = homes.pop().unwrap();
        (store, homes.pop().unwrap(), other)
    });
    on(&runtime, stack, || every_step(&store, &home, &other));
    on(&runtime, LARGE, || async {
        home.shutdown().await.unwrap();
        other.shutdown().await.unwrap();
    });
}
