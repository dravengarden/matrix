//! Drafts between the Trash and a session whose queue an actor has.
use super::{
    super::transfers::{Restored, Unreadable},
    drafts::import_drafts,
    folders::import,
    *,
};
use crate::{
    actor_runtime::{
        Turn,
        tests::{Backend, Executor, Host, open as open_host, request},
    },
    matrix_session_rules::{
        Status,
        session::{Command as Rule, Identity, Kind, New, Origin as By, Text},
        transfer::{Answer, Reason, Record},
    },
    model::QueuedMessage,
    server::{
        actor_commands::{ActorCommand, Answer as Said},
        session_actor::{Command as Tell, SessionActor, commands::Commands},
    },
    session_rows::SessionTables,
    store::{
        draft_documents::{DraftChange, DraftDocument, DraftKind, DraftMutation},
        library::documents::{Origin, Restore, list, transfers},
    },
};

const OWNER: &str = "alice";

pub(super) struct Actors {
    pub(super) server: Server,
    pub(super) host: Arc<Host>,
    pub(super) commands: Arc<Commands<Backend, Executor>>,
    pub(super) source: Source,
    ledger: tempfile::TempDir,
}

impl Actors {
    /// `a` belongs to an actor, and `s` to the Hub.
    async fn start(dir: &Path) -> Self {
        let server = Server::start(dir).await;
        import(&server.store, &server.home).await;
        import_drafts(&server.store, &server.home).await;
        Self::over(server).await
    }

    /// The same for a server that runs.
    pub(super) async fn over(server: Server) -> Self {
        for id in ["a", "s"] {
            server.create(id);
        }
        server.flushed().await;
        let ledger = tempfile::tempdir().unwrap();
        let host = open_host(ledger.path()).await.unwrap();
        let actor = SessionActor::new(host.cas().clone()).shown_in(server.hub.clone());
        let host = Arc::new(host.with_rust_actor(actor));
        host.ledger().install_core::<SessionTables>().unwrap();
        let begin = Tell::Begin {
            identity: Identity::default(),
            status: Status::Running,
            settings: crate::matrix_session_rules::session::Settings::default(),
        };
        let turn = Turn {
            component: Some("session"),
            input: serde_json::to_value(begin).unwrap(),
            ..request(
                host.ledger().epoch(),
                "session:a",
                "session/a/test/begin",
                0,
            )
        };
        host.turn_reply(&turn, None).await.unwrap();
        let hub = server.hub.clone();
        hub.mark_session("a", crate::core::SessionMark::Moved);
        let commands = Commands::new(host.clone(), "owner/session".into(), hub);
        let commands = Arc::new(commands);
        let source = Source::default();
        assert!(source.install(commands.clone()));
        Self {
            server,
            host,
            commands,
            source,
            ledger,
        }
    }

    fn sessions(&self) -> Sessions<'_> {
        Sessions {
            hub: &self.server.hub,
            store: &self.server.store,
            actors: &self.source,
        }
    }

    pub(super) async fn tell(&self, op: &str, rule: Rule, text: Option<&str>) -> Said {
        let text = text.map(|text| (text.to_owned(), Vec::new()));
        self.source
            .give(ActorCommand {
                session: "a".into(),
                op: format!("test/{op}"),
                rule,
                text,
                request: None,
                again: false,
            })
            .await
    }

    async fn add(&self, id: &str) -> QueuedMessage {
        let new = New {
            id: id.into(),
            cmid: Some(format!("c-{id}")),
            kind: Kind::Prompt,
            text: Text::Given,
        };
        let by = By::Owner;
        let said = self.tell(id, Rule::AddDraft { new, by }, Some("text"));
        assert!(matches!(said.await, Said::Done { .. }));
        self.drafts().pop().unwrap()
    }

    pub(super) fn drafts(&self) -> Vec<QueuedMessage> {
        self.server.hub.queue_and_drafts("a", |_| true).unwrap().1
    }

    async fn remove(&self, op: &str, id: &str) -> bool {
        let id = self.server.hub.actor_item("a", id);
        let said = self.tell(op, Rule::RemoveDraft { id }, None).await;
        matches!(said, Said::Done { .. })
    }

    async fn library(&self, command: Command) -> Reply {
        let home = &self.server.home.service;
        commands(home).command(command).await.unwrap()
    }

    async fn shown(&self) -> Vec<DraftDocument> {
        let ledger = self.server.home.service.ledger().await.unwrap();
        ledger.read(|db| list(db, OWNER)).unwrap()
    }

    async fn begin_archive(&self, transfer: &str, row: &QueuedMessage) {
        let draft = Draft {
            owner: OWNER.into(),
            request_hash: "hash".into(),
            mutation: DraftMutation {
                operation_id: transfer.into(),
                document_id: format!("document-{transfer}"),
                expected_revision: 0,
                change: DraftChange::Create {
                    kind: DraftKind::Document,
                    title: "T".into(),
                    parent_id: None,
                    body: row.text.clone(),
                    attachments: Vec::new(),
                    trashed: true,
                    source_session_id: Some("a".into()),
                },
            },
            origin: Some(Origin::default()),
            folders: Vec::new(),
        };
        let (named, _kept) = self.server.home.service.drafts.put(draft).unwrap();
        let begin = Command::ArchiveDraft {
            transfer: transfer.into(),
            draft: named,
            session: "a".into(),
            row_key: row.cmid.clone().unwrap(),
        };
        let reply = self.library(begin).await;
        assert!(matches!(reply, Reply::Transfer(Began::Recorded { .. })));
    }

    async fn begin_restore(&self, transfer: &str) {
        let document = self.shown().await.remove(0);
        let restore = Restore {
            owner: OWNER.into(),
            operation: transfer.into(),
            session: "a".into(),
            document: document.id,
            expected_revision: document.revision,
            expected_trashed_at_ms: document.trashed_at_ms.unwrap(),
            row: "row".into(),
            row_key: "back".into(),
        };
        let transfer = transfer.into();
        let reply = self.library(Command::RestoreDraft { transfer, restore });
        assert!(matches!(
            reply.await,
            Reply::Transfer(Began::Recorded { .. })
        ));
    }

    async fn end(&self, transfer: &str, record: &Record) {
        self.library(Command::EndTransfer {
            transfer: transfer.into(),
            owner: OWNER.into(),
            operation: transfer.into(),
            commit: record.answer == Answer::Moved,
        })
        .await;
    }

    pub(super) async fn settle(&self) {
        let home = &self.server.home.service;
        self.sessions().settle(home).await.unwrap();
        let ledger = home.ledger().await.unwrap();
        assert_eq!(ledger.read(transfers).unwrap(), []);
        let actors = self.source.actors().unwrap();
        assert_eq!(actors.open_transfers().unwrap(), []);
    }

    pub(super) async fn stop(self) {
        self.host.shutdown().await.unwrap();
        drop((self.commands, self.source, self.host, self.ledger));
        self.server.stop().await;
    }
}

fn restored(cmid: &str, is_recovery: bool) -> Restored {
    Restored {
        cmid: cmid.into(),
        text: "text".into(),
        content: Vec::new(),
        origin: None,
        is_recovery,
    }
}

/// The library stops after any of its steps. After a start the draft is in one
/// place, and can be used there.
#[tokio::test(flavor = "multi_thread")]
async fn a_draft_of_an_actor_is_in_the_trash_or_in_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let actors = Actors::start(dir.path()).await;
    let sessions = actors.sessions();
    for step in 0..4 {
        let row = actors.add(&format!("d{step}")).await;
        let transfer = format!("away-{step}");
        actors.begin_archive(&transfer, &row).await;
        if step > 0 {
            let record = sessions.give("a", &transfer, row).await.unwrap();
            assert_eq!(record.answer, Answer::Moved);
            if step > 1 {
                actors.end(&transfer, &record).await;
            }
            if step > 2 {
                sessions.end("a", &transfer).await.unwrap();
            }
        }
        actors.settle().await;
        let (here, there) = (actors.drafts(), actors.shown().await);
        assert_eq!((here.len(), there.len()), (1 - step.min(1), step.min(1)));
        if step == 0 {
            assert!(actors.remove("stays", &here[0].id).await);
            continue;
        }

        // And back, with the same steps.
        let transfer = format!("back-{step}");
        actors.begin_restore(&transfer).await;
        if step > 1 {
            let draft = restored("back", false);
            let record = sessions.take("a", &transfer, draft).await.unwrap();
            assert_eq!(record.answer, Answer::Moved);
            let held = actors.drafts().remove(0);
            assert!(!actors.remove(&format!("early-{step}"), &held.id).await);
            if step > 2 {
                actors.end(&transfer, &record).await;
            }
        }
        actors.settle().await;
        let (here, there) = (actors.drafts(), actors.shown().await);
        let back = usize::from(step > 1);
        assert_eq!((here.len(), there.len()), (back, 1 - back), "{step}");
        for row in &here {
            assert_eq!(row.text, "text");
            assert!(actors.remove(&format!("late-{step}"), &row.id).await);
        }
        for document in there {
            let transfer = format!("clear-{step}");
            actors.begin_restore(&transfer).await;
            let moved = Record {
                moves: None,
                answer: Answer::Moved,
                ended: false,
            };
            actors.end(&transfer, &moved).await;
            assert!(!document.id.is_empty() && actors.shown().await.is_empty());
        }
    }
    actors.stop().await;
}

/// The same answers as a session of the Hub gives.
#[tokio::test(flavor = "multi_thread")]
async fn an_actor_keeps_its_first_answer() {
    let dir = tempfile::tempdir().unwrap();
    let actors = Actors::start(dir.path()).await;
    let sessions = actors.sessions();
    let row = actors.add("d").await;
    let refused = |reason| Answer::Refused { reason };
    let older = QueuedMessage {
        text: "older".into(),
        ..row.clone()
    };
    for copied in [&older, &row] {
        let record = sessions.give("a", "edited", copied.clone()).await;
        assert_eq!(record.unwrap().answer, refused(Reason::Changed));
    }
    let asked = sessions.ask("a", "late").await.unwrap();
    assert_eq!(asked.answer, refused(Reason::NeverTold));
    let late = sessions.give("a", "late", row.clone()).await.unwrap();
    assert_eq!(late, asked);
    let late = sessions.take("a", "late", restored("x", false)).await;
    assert_eq!(late.unwrap(), asked);
    assert_eq!(actors.drafts().len(), 1);
    // The end of a transfer that nobody began.
    sessions.end("a", "unknown").await.unwrap();
    for _ in 0..2 {
        let gone = sessions.give("a", "gone", row.clone()).await.unwrap();
        assert_eq!(gone.answer, Answer::Moved);
        assert!(actors.drafts().is_empty());
    }

    // One that may have been sent before keeps that, there and back.
    let taken = sessions.take("a", "parked", restored("p", true)).await;
    assert_eq!(taken.unwrap().answer, Answer::Moved);
    let parked = actors.drafts().remove(0);
    assert!(parked.id.starts_with("recovery-"), "{parked:?}");
    let again = sessions.give("a", "again", parked.clone()).await.unwrap();
    assert_eq!(again.answer, refused(Reason::Held));
    sessions.end("a", "parked").await.unwrap();
    let send = Rule::SendDraft {
        id: actors.server.hub.actor_item("a", &parked.id),
        cmid: None,
        front: false,
        by: By::Owner,
    };
    let said = actors.tell("send", send, None).await;
    assert!(matches!(said, Said::Refused(_)), "{said:?}");
    let given = sessions.give("a", "parked-away", parked).await.unwrap();
    assert_eq!(given.answer, Answer::Moved);
    assert!(actors.drafts().is_empty());

    // The other session still belongs to the Hub.
    let taken = sessions.take("s", "hub", restored("h", false)).await;
    assert_eq!(taken.unwrap().answer, Answer::Moved);
    sessions.end("s", "hub").await.unwrap();
    assert_eq!(
        actors.server.store.open_draft_transfers().await.unwrap(),
        []
    );
    actors.stop().await;
}

/// An answer that this version cannot read stays open. The other transfers of
/// the session, and the other sessions, go on.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_answer_of_an_actor_stays_open() {
    let dir = tempfile::tempdir().unwrap();
    let actors = Actors::start(dir.path()).await;
    let sessions = actors.sessions();
    for transfer in ["bad", "good"] {
        let taken = sessions.take("a", transfer, restored(transfer, false));
        assert_eq!(taken.await.unwrap().answer, Answer::Moved);
    }
    let file = actors.ledger.path().join("home.sqlite3");
    let db = crate::actor_ledger::Connection::open(file).unwrap();
    let broken = "UPDATE core_session_transfers SET record='{}' WHERE transfer_id='bad'";
    assert_eq!(db.execute(broken, []).unwrap(), 1);
    drop(db);
    let error = sessions.ask("a", "bad").await.unwrap_err();
    assert!(error.is::<Unreadable>(), "{error:#}");
    let home = &actors.server.home.service;
    sessions.settle(home).await.unwrap();
    let open = actors.source.actors().unwrap().open_transfers().unwrap();
    assert_eq!(open, [("a".to_owned(), "bad".to_owned())]);
    let [bad, good] = &actors.drafts()[..] else {
        panic!("two drafts");
    };
    assert!(!actors.remove("bad", &bad.id).await);
    assert!(actors.remove("good", &good.id).await);
    actors.stop().await;
}
