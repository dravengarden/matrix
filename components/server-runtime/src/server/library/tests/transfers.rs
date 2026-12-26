//! Drafts between the Trash and a session that is still in the Hub.
use super::{
    super::transfers::{ask, certain, end, give, moving, take, *},
    drafts::import_drafts,
    folders::import,
    *,
};
use crate::{
    core::{Delivery, SteerSource, SteerSourceKind},
    matrix_session_rules::transfer::{
        Answer, Command as Rule, Direction, Held, Move, Reason, Record, Row, Touch, touch_held,
    },
    model::QueuedMessage,
    prompt_origin::RequestCaller,
    store::{
        draft_documents::{DraftChange, DraftDocument, DraftKind, DraftMutation},
        library::documents::{Origin, Restore, list},
        preferences::faults::hit,
        reservations::{self, Reserve},
    },
};

const ME: RequestCaller = RequestCaller::Person;
const OWNER: &str = "alice";

/// The queue and the drafts.
fn lists(server: &Server, session: &str) -> (Vec<QueuedMessage>, Vec<QueuedMessage>) {
    server.hub.queue_and_drafts(session, |_| true).unwrap()
}

fn drafts(server: &Server, session: &str) -> Vec<QueuedMessage> {
    lists(server, session).1
}

fn restored(cmid: &str) -> Restored {
    Restored {
        cmid: cmid.into(),
        text: "back".into(),
        content: Vec::new(),
        origin: None,
        is_recovery: false,
    }
}

/// To compare rows with everything in them.
fn texts<'a>(rows: impl IntoIterator<Item = &'a QueuedMessage>) -> Vec<Value> {
    let rows = rows.into_iter();
    rows.map(|row| serde_json::to_value(row).unwrap()).collect()
}

const fn refused(reason: Reason) -> Answer {
    Answer::Refused { reason }
}

impl Server {
    async fn take(&self, transfer: &str, cmid: &str) -> Record {
        let draft = restored(cmid);
        let record = take(&self.hub, &self.store, "s", transfer, draft).await;
        self.flushed().await;
        record.unwrap()
    }

    async fn give(&self, transfer: &str, copied: &QueuedMessage) -> Record {
        let copied = copied.clone();
        let record = give(&self.hub, &self.store, "s", transfer, copied).await;
        self.flushed().await;
        record.unwrap()
    }

    async fn end(&self, transfer: &str) {
        end(&self.hub, &self.store, "s", transfer).await.unwrap();
    }

    fn draft(&self, session: &str, cmid: &str) -> QueuedMessage {
        let (text, cmid_) = ("text".to_owned(), Some(cmid.to_owned()));
        self.hub.add_draft(session, text, Vec::new(), cmid_, &ME);
        let rows = drafts(self, session).into_iter();
        rows.rev()
            .find(|d| d.cmid.as_deref() == Some(cmid))
            .unwrap()
    }
}

/// Try everything that anybody can do with a held draft.
async fn nothing_touches(server: &Server, held: &QueuedMessage, n: usize) {
    let (hub, id) = (&server.hub, held.id.as_str());
    for touch in [
        Touch::Edit,
        Touch::Send,
        Touch::Schedule,
        Touch::Remove,
        Touch::MoveAway,
        Touch::Due,
        Touch::ClearAll,
        Touch::SendAll,
        Touch::Reorder,
    ] {
        let expected = match touch {
            Touch::Edit => {
                assert!(!hub.edit_draft("s", id, "new".into(), Vec::new(), &ME));
                assert!(!hub.edit_draft("s", id, String::new(), Vec::new(), &ME));
                Held::Refused
            }
            Touch::Send => {
                hub.activate_draft("s", id, None, &ME);
                hub.activate_draft_with_front("s", id, Some(format!("send-{n}")), true, &ME);
                Held::Refused
            }
            Touch::Schedule => {
                let (id, at) = (Some(id.to_owned()), i64::MAX);
                let text = String::from("later");
                hub.schedule_draft("s", id, None, text, Vec::new(), at, Delivery::Back, &ME);
                Held::Refused
            }
            Touch::Remove => {
                assert!(!hub.remove_draft("s", id));
                assert!(!hub.remove_draft_if_unchanged("s", id, &held.text, &held.content));
                Held::Refused
            }
            Touch::MoveAway => {
                assert!(hub.move_draft("s", id, "t", &ME).await.is_err());
                assert!(drafts(server, "t").is_empty());
                let transfer = format!("away-{n}");
                let record = server.give(&transfer, held).await;
                assert_eq!(record.answer, refused(Reason::Held));
                server.end(&transfer).await;
                assert!(hub.reserve_draft_for_transfer("s", id).is_err());
                Held::Refused
            }
            Touch::Due => {
                hub.fire_scheduled_draft("s", id);
                Held::Waits
            }
            Touch::ClearAll => {
                server.draft("s", &format!("free-{n}"));
                hub.clear_drafts("s");
                Held::LeftOut
            }
            Touch::SendAll => {
                hub.activate_all_drafts("s", &ME);
                Held::LeftOut
            }
            Touch::Reorder => {
                hub.reorder_drafts("s", &[id.to_owned()]);
                Held::Allowed
            }
        };
        assert_eq!(touch_held(touch), expected);
        assert_eq!(texts(&drafts(server, "s")), texts([held]), "{touch:?}");
        assert!(lists(server, "s").0.is_empty(), "{touch:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_draft_waits_for_the_library_also_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::start(dir.path()).await;
    server.create("s");
    server.create("t");
    server.flushed().await;
    assert_eq!(server.take("first", "back-1").await.answer, Answer::Moved);
    let [held] = drafts(&server, "s").try_into().unwrap();
    // It has no time and gets none while it is held. So no timer can come due
    // that the end of the hold would have to settle.
    assert!(held.schedule.is_none());
    for n in 0..3 {
        nothing_touches(&server, &held, n).await;
        // Asked again, it gives the same answer and adds nothing.
        assert_eq!(server.take("first", "back-1").await.answer, Answer::Moved);
        server.stop().await;
        server = Server::start(dir.path()).await;
        assert_eq!(texts(&drafts(&server, "s")), texts([&held]));
    }
    let twice = server.take("second", "back-1").await;
    assert_eq!(twice.answer, refused(Reason::Present));
    // An end of another transfer lets nothing go.
    for other in ["second", "unknown"] {
        server.end(other).await;
        assert!(!server.hub.remove_draft("s", &held.id));
    }

    for _ in 0..2 {
        server.end("first").await;
    }
    let edited = server
        .hub
        .edit_draft("s", &held.id, "new".into(), Vec::new(), &ME);
    assert!(edited);
    server.flushed().await;
    server.stop().await;
    let server = Server::start(dir.path()).await;
    assert!(server.hub.remove_draft("s", &held.id));
    // The draft has gone its way. The answer stays.
    assert_eq!(server.take("first", "back-1").await.answer, Answer::Moved);
    assert!(drafts(&server, "s").is_empty());
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_keeps_its_first_answer() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path()).await;
    server.create("s");
    let row = server.draft("s", "d");
    server.flushed().await;

    // An edit after the library has made its copy is not lost.
    assert!(
        server
            .hub
            .edit_draft("s", &row.id, "newer".into(), Vec::new(), &ME)
    );
    let newer = drafts(&server, "s").remove(0);
    let copied = QueuedMessage {
        text: row.text,
        ..newer.clone()
    };
    for _ in 0..2 {
        let record = server.give("edited", &copied).await;
        assert_eq!(record.answer, refused(Reason::Changed));
        assert_eq!(texts(&drafts(&server, "s")), texts([&newer]));
        // The edit is undone, but not the answer.
        let text = copied.text.clone();
        assert!(server.hub.edit_draft("s", &newer.id, text, Vec::new(), &ME));
        assert!(
            server
                .hub
                .edit_draft("s", &newer.id, "newer".into(), Vec::new(), &ME)
        );
    }
    // Asked first, a late command moves nothing.
    let asked = ask(&server.store, "s", "late").await.unwrap();
    assert_eq!(asked.answer, refused(Reason::NeverTold));
    assert_eq!(server.give("late", &newer).await, asked);
    assert_eq!(texts(&drafts(&server, "s")), texts([&newer]));

    assert_eq!(server.give("gone", &newer).await.answer, Answer::Moved);
    assert_eq!(server.give("gone", &newer).await.answer, Answer::Moved);
    assert!(drafts(&server, "s").is_empty());
    let record = server.give("again", &newer).await;
    assert_eq!(record.answer, refused(Reason::Missing));

    // The Store answers for a session in the Trash or on its way.
    let sessions = ["s".to_owned()];
    let it = || Move {
        direction: Direction::Take,
        draft: "x".into(),
    };
    let row = Row::Absent;
    let trashed = server.store.set_sessions_trashed(&sessions, Some(1)).await;
    trashed.unwrap();
    let lists = || Some((Vec::new(), vec![newer.clone()]));
    let record = answer(&server.store, "s", "trash", moving(it(), row), lists()).await;
    let trashed = record.unwrap().unwrap();
    assert_eq!(trashed.answer, refused(Reason::Trashed));
    let restore = reservations::Move::Restore;
    let held = server.store.reserve_sessions("op", &sessions, restore, 2);
    assert_eq!(held.await.unwrap(), Reserve::Reserved);
    let live = server
        .store
        .execute_for_test("UPDATE sessions SET trashed_at_ms=NULL");
    live.await.unwrap();
    let record = answer(&server.store, "s", "held", moving(it(), row), lists()).await;
    let reserved = record.unwrap().unwrap();
    assert_eq!(reserved.answer, refused(Reason::Reserved));
    let free = server
        .store
        .release_sessions("op", reservations::Decision::Final);
    free.await.unwrap();
    // Free again, the session does not suddenly take them.
    for (transfer, first) in [("trash", trashed), ("held", reserved)] {
        let record = answer(&server.store, "s", transfer, moving(it(), row), lists()).await;
        assert_eq!(record.unwrap().unwrap(), first);
    }
    assert!(drafts(&server, "s").is_empty());
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_error_after_the_commit_is_not_taken_for_a_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path()).await;
    server.create("s");
    let row = server.draft("s", "d");
    server.flushed().await;
    let it = Move {
        direction: Direction::Give,
        draft: "d".into(),
    };
    let present = Row::Present;
    let lists = Some((Vec::new(), Vec::new()));
    let written = answer(&server.store, "s", "x", moving(it, present), lists);
    let error = failing_at("after the answer", written).await;
    assert!(error.is_err());
    let record = certain(&server.store, "s", "x", error).await;
    assert_eq!(record.answer, Answer::Moved);
    let never = certain(&server.store, "s", "y", Err(anyhow::anyhow!("lost"))).await;
    assert_eq!(never.answer, refused(Reason::NeverTold));
    assert_eq!(server.give("y", &row).await, never);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_purge_waits_until_the_library_has_every_answer() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path()).await;
    server.create("s");
    let row = server.draft("s", "d");
    server.flushed().await;
    server.give("moved", &row).await;
    ask(&server.store, "s", "refused").await.unwrap();
    server.stop().await;

    let store = store(dir.path()).await;
    let deleted = store.execute_for_test("UPDATE sessions SET deleted_at_ms=1 WHERE id='s'");
    deleted.await.unwrap();
    for transfer in ["moved", "refused"] {
        assert_eq!(store.purge_deleted(-1).await.unwrap(), 0);
        let ended = answer(&store, "s", transfer, Rule::End, None).await;
        assert!(ended.unwrap().unwrap().ended);
    }
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    // Its answers went with it, and a session that is gone keeps no new one.
    let asked = ask(&store, "s", "moved").await.unwrap();
    assert_eq!(asked.answer, refused(Reason::NeverTold));
    assert_eq!(store.open_draft_transfers().await.unwrap(), []);
}

impl Server {
    async fn library(&self, command: Command) -> Reply {
        commands(&self.home.service).command(command).await.unwrap()
    }

    /// The drafts that the library shows: those in the Trash.
    async fn shown(&self) -> Vec<DraftDocument> {
        let ledger = self.home.service.ledger().await.unwrap();
        ledger.read(|db| list(db, OWNER)).unwrap()
    }

    async fn ended(&self, transfer: &str, record: &Record) {
        hit("after the session").unwrap();
        let end = Command::EndTransfer {
            transfer: transfer.into(),
            owner: OWNER.into(),
            operation: transfer.into(),
            commit: record.answer == Answer::Moved,
        };
        self.library(end).await;
        hit("after the library").unwrap();
        self.end(transfer).await;
    }

    /// The whole way of the only draft into the Trash.
    async fn archive(&self) {
        let row = drafts(self, "s").remove(0);
        let mutation = DraftMutation {
            operation_id: "archive".into(),
            document_id: "document".into(),
            expected_revision: 0,
            change: DraftChange::Create {
                kind: DraftKind::Document,
                title: "T".into(),
                parent_id: None,
                body: row.text.clone(),
                attachments: Vec::new(),
                trashed: true,
                source_session_id: Some("s".into()),
            },
        };
        let draft = Draft {
            owner: OWNER.into(),
            request_hash: "hash".into(),
            mutation,
            origin: Some(Origin::default()),
            folders: Vec::new(),
        };
        let (named, _kept) = self.home.service.drafts.put(draft).unwrap();
        let begin = Command::ArchiveDraft {
            transfer: "archive".into(),
            draft: named,
            session: "s".into(),
            row_key: "d".into(),
        };
        let reply = self.library(begin).await;
        assert!(matches!(reply, Reply::Transfer(Began::Recorded { .. })));
        hit("after the record").unwrap();
        let record = self.give("archive", &row).await;
        self.ended("archive", &record).await;
    }

    /// And back.
    async fn restore(&self) {
        let document = self.shown().await.remove(0);
        let restore = Restore {
            owner: OWNER.into(),
            operation: "restore".into(),
            session: "s".into(),
            document: document.id,
            expected_revision: document.revision,
            expected_trashed_at_ms: document.trashed_at_ms.unwrap(),
            row: "row".into(),
            row_key: "back".into(),
        };
        let begin = Command::RestoreDraft {
            transfer: "restore".into(),
            restore,
        };
        let reply = self.library(begin).await;
        assert!(matches!(reply, Reply::Transfer(Began::Recorded { .. })));
        hit("after the record").unwrap();
        let record = self.take("restore", "back").await;
        self.ended("restore", &record).await;
    }
}

const BACK: &str = "MATRIX_TEST_DRAFT_BACK";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let server = Server::start(&dir).await;
    if std::env::var_os(BACK).is_some() {
        server.restore().await;
    } else {
        server.archive().await;
    }
}

/// The process gets SIGKILL between two steps. After the next start the draft
/// is in one place, and can be used there.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_leaves_a_draft_in_exactly_one_place() {
    use std::os::unix::process::ExitStatusExt as _;
    let (_, module) = module_path!().split_once("::").unwrap();
    for (back, point, moved) in [
        (false, "after the record", false),
        (false, "after the answer", true),
        (false, "after the session", true),
        (false, "after the library", true),
        (true, "after the record", false),
        (true, "after the answer", true),
        (true, "after the session", true),
        (true, "after the library", true),
    ] {
        let case = format!("back {back}, killed {point}");
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path()).await;
        import(&server.store, &server.home).await;
        import_drafts(&server.store, &server.home).await;
        server.create("s");
        server.draft("s", "d");
        server.flushed().await;
        if back {
            server.archive().await;
            assert!(drafts(&server, "s").is_empty());
        }
        server.stop().await;

        let mut child = Process::new(std::env::current_exe().unwrap());
        child
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, dir.path())
            .env(KILL_AT, point)
            .stdout(Stdio::null());
        if back {
            child.env(BACK, "1");
        }
        assert_eq!(child.status().unwrap().signal(), Some(9), "{case}");

        let server = Server::start(dir.path()).await;
        if back && moved {
            let held = drafts(&server, "s").remove(0);
            assert!(!server.hub.remove_draft("s", &held.id), "{case}");
        }
        for _ in 0..2 {
            settle_drafts(&server.hub, &server.store, &server.home.service)
                .await
                .unwrap();
        }
        let in_session = drafts(&server, "s");
        let in_trash = server.shown().await;
        assert_eq!(in_trash.len(), usize::from(back != moved), "{case}");
        assert_eq!(in_session.len(), 1 - in_trash.len(), "{case}");
        assert_eq!(server.store.open_draft_transfers().await.unwrap(), []);
        if let [row] = in_session.as_slice() {
            assert_eq!(row.text, if back { "back" } else { "text" }, "{case}");
            assert!(server.hub.remove_draft("s", &row.id), "{case}");
        }
        server.stop().await;
    }
}

/// The table is empty on the first start after the migration, and the start
/// needs none at all. Without a readable table it ends with an error.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_needs_no_transfers_but_ends_if_the_table_is_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let start = async || {
        let store = store(dir.path()).await;
        let hub = Hub::new();
        let restored = restore_hub_from_store(&store, &hub).await;
        (store, hub, restored)
    };
    let server = Server::start(dir.path()).await;
    server.create("s");
    server.take("t", "back").await;
    server.stop().await;

    let store = store(dir.path()).await;
    let other = "ALTER TABLE session_draft_transfers RENAME COLUMN record TO other";
    store.execute_for_test(other).await.unwrap();
    drop(store);
    let (store, _, restored) = start().await;
    let error = format!("{:#}", restored.unwrap_err());
    assert!(error.contains("no such column"), "{error}");

    let gone = "DROP TABLE session_draft_transfers";
    store.execute_for_test(gone).await.unwrap();
    drop(store);
    let (_, hub, restored) = start().await;
    restored.unwrap();
    let (_, drafts) = hub.queue_and_drafts("s", |_| true).unwrap();
    assert!(hub.remove_draft("s", &drafts[0].id));
}

/// Nobody knows which draft of `s` the library still has. So `s` sends and
/// changes none, and `t` works as usual.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_answer_holds_all_drafts_of_its_session_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path()).await;
    import(&server.store, &server.home).await;
    import_drafts(&server.store, &server.home).await;
    server.create("s");
    server.create("t");
    let (hub, soon) = (&server.hub, chrono::Utc::now().timestamp_millis() + 1_500);
    server.draft("s", "plain");
    hub.add_draft("s", "no cmid".into(), Vec::new(), None, &ME);
    let timed = Some("timed".to_owned());
    let text = String::from("timed");
    hub.schedule_draft(
        "s",
        None,
        timed,
        text,
        Vec::new(),
        soon,
        Delivery::Back,
        &ME,
    );
    server.take("lost", "back").await;
    server.take("read", "back-2").await;
    let row = server.draft("t", "d");
    server.flushed().await;
    server.stop().await;
    let store = store(dir.path()).await;
    let broken = "UPDATE session_draft_transfers SET record='{}' WHERE transfer_id='lost'";
    store.execute_for_test(broken).await.unwrap();
    drop(store);
    tokio::time::sleep(Duration::from_millis(1_600)).await;

    let server = Server::start(dir.path()).await;
    let hub = &server.hub;
    let health = Arc::new(crate::server::RuntimeHealth::default());
    // Arms the timers. That of the draft is due by now.
    let timers = crate::server::start_scheduler(hub, Some(&server.store), &health).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // One that comes later is held too.
    server.draft("s", "new");
    let before = drafts(&server, "s");
    assert_eq!(before.len(), 6);
    assert!(before[2].schedule.is_some());
    let unchanged = |what: &str| {
        let (queue, now) = lists(&server, "s");
        assert!(queue.is_empty(), "{what}");
        assert_eq!(texts(&now), texts(&before), "{what}");
    };
    unchanged("its timer came due");
    for row in &before {
        let id = row.id.as_str();
        assert!(!hub.edit_draft("s", id, "x".into(), Vec::new(), &ME));
        assert!(!hub.remove_draft("s", id));
        assert!(!hub.remove_draft_if_unchanged("s", id, &row.text, &row.content));
        hub.activate_draft("s", id, None, &ME);
        hub.activate_draft_with_front("s", id, Some(format!("send-{id}")), true, &ME);
        hub.unschedule_draft("s", id);
        hub.fire_scheduled_draft("s", id);
        let (again, text) = (Some(id.to_owned()), row.text.clone());
        hub.schedule_draft(
            "s",
            again,
            None,
            text,
            Vec::new(),
            soon,
            Delivery::Front,
            &ME,
        );
        assert!(hub.move_draft("s", id, "t", &ME).await.is_err());
        let source = SteerSource {
            kind: SteerSourceKind::Draft,
            id: id.into(),
        };
        let steered = hub.reserve_steer_source("s", "steer", &source, &row.text, &row.content);
        assert!(steered.is_err());
        assert!(hub.reserve_draft_for_transfer("s", id).is_err());
        unchanged(id);
    }
    hub.activate_all_drafts("s", &ME);
    hub.clear_drafts("s");
    unchanged("all at once");

    // It starts and ends no transfer either.
    let (store, home) = (&server.store, &server.home.service);
    assert!(take(hub, store, "s", "next", restored("x")).await.is_err());
    assert!(
        give(hub, store, "s", "next", before[0].clone())
            .await
            .is_err()
    );
    for transfer in ["lost", "read"] {
        assert!(end(hub, store, "s", transfer).await.is_err());
    }
    assert!(ask(store, "s", "lost").await.is_err());
    unchanged("transfers");

    // The other session gives its draft away and takes one.
    let draft = drafts(&server, "t").remove(0);
    assert_eq!(texts([&draft]), texts([&row]));
    let given = give(hub, store, "t", "given", draft).await.unwrap();
    assert_eq!(given.answer, Answer::Moved);
    end(hub, store, "t", "given").await.unwrap();
    let taken = take(hub, store, "t", "taken", restored("y")).await.unwrap();
    assert_eq!(taken.answer, Answer::Moved);
    let held = drafts(&server, "t").remove(0);
    assert!(!hub.remove_draft("t", &held.id));
    // A start would end this one, and leaves those of `s` open.
    settle_drafts(hub, store, home).await.unwrap();
    assert!(hub.remove_draft("t", &held.id));
    let left = store.open_draft_transfers().await.unwrap();
    let left: Vec<_> = left.iter().map(|it| it.transfer.as_str()).collect();
    assert_eq!(left, ["lost", "read"]);
    unchanged("the other session");
    timers.abort();
    server.flushed().await;
    server.stop().await;
}
