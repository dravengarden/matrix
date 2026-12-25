//! The routes for drafts, with the library in the main Store and in the ledger.
use std::os::unix::process::ExitStatusExt as _;

use axum::{Json, extract::Path as UrlPath, response::Response};
use tokio::sync::broadcast::Receiver;

use super::{
    drafts::random_mutation,
    folder_only::{Seen, actor, answered, request, with_routes},
    folders::seed,
    side::move_contents,
    *,
};
use crate::{
    core::{FanoutFrame, Outbound},
    prompt_origin::RequestCaller,
    server::{
        capability_exposure::test_support::Fixture,
        draft_documents as routes,
        library::moves::{Place, Staged},
    },
    store::{
        draft_documents::{
            DraftArchiveOptions, DraftChange, DraftDocument, DraftKind, DraftMutation,
        },
        library::{
            documents::{Draft, Drafts},
            side::LibraryUnavailable,
        },
    },
};

const OWNERS: [&str; 2] = ["alice", "bob"];
const ME: RequestCaller = RequestCaller::Person;

type Answer = (u16, Value);

struct Side {
    server: Server,
    routes: Fixture,
    events: Receiver<Arc<FanoutFrame>>,
    known: Known,
}

/// What a client knows. A restart of the server does not change it.
#[derive(Default)]
struct Known {
    /// Of folders that went into the Trash alone.
    receipts: Vec<(String, String)>,
    /// Drafts deleted for good, with their owner.
    gone: Vec<(String, String)>,
    /// The time that the first request of an operation named.
    times: HashMap<String, i64>,
}

/// Without times, and with new IDs numbered in the order they appear.
struct Plain(HashMap<String, String>);

impl Plain {
    fn text(&mut self, text: &str) -> String {
        let new = ["draft-", "recovery-", "fto-"];
        if !new.iter().any(|kind| text.starts_with(kind)) {
            return text.to_owned();
        }
        let next = format!("new-{}", self.0.len());
        self.0.entry(text.to_owned()).or_insert(next).clone()
    }

    fn value(&mut self, value: Value) -> Value {
        match value {
            Value::String(text) => self.text(&text).into(),
            Value::Array(list) => list.into_iter().map(|item| self.value(item)).collect(),
            Value::Object(fields) => fields
                .into_iter()
                .map(|(name, value)| {
                    let time = name.ends_with("_at_ms") && value.is_number();
                    let mut value = value;
                    // Today these come from a hash map, in any order.
                    if let ("moved_sessions", Value::Array(list)) = (&*name, &mut value) {
                        list.sort_by_key(|moved| moved["session_id"].to_string());
                    }
                    let value = if time { json!(0) } else { self.value(value) };
                    (name, value)
                })
                .collect::<serde_json::Map<_, _>>()
                .into(),
            other => other,
        }
    }
}

fn plain(value: Value) -> Value {
    Plain(HashMap::new()).value(value)
}

impl Side {
    async fn start(dir: &Path) -> Self {
        let (server, routes) = with_routes(dir).await;
        let events = server.hub.subscribe();
        Self {
            server,
            routes,
            events,
            known: Known::default(),
        }
    }

    async fn stop(self) {
        drop((self.routes, self.events));
        self.server.stop().await;
    }

    async fn shown(&self, owner: &str) -> Vec<DraftDocument> {
        self.server.store.draft_documents(owner).await.unwrap()
    }

    /// What clients were told of drafts, folders and the rows of sessions.
    fn told(&mut self) -> Vec<Value> {
        let mut told = Vec::new();
        while let Ok(frame) = self.events.try_recv() {
            match frame.outbound() {
                Outbound::SyncPatch { state, .. } if state != "drafts" && state != "folders" => {}
                Outbound::SyncPatch { value, .. } => told.push(plain(value.clone())),
                _ => {}
            }
        }
        told
    }

    fn rows(&self, session: &str) -> Value {
        json!(self.server.hub.queue_and_drafts(session, |_| true).unwrap())
    }

    /// The stored rows of a session, which a restart reads.
    async fn stored_rows(&self, dir: &Path) -> Value {
        self.server.flushed().await;
        let rows = rows(
            &dir.join("main.sqlite"),
            "SELECT id,queue,drafts FROM sessions WHERE deleted_at_ms IS NULL ORDER BY id",
        );
        let parsed = rows.into_iter().map(|row| {
            row.into_iter()
                .map(|text| serde_json::from_str(&text).unwrap_or(Value::String(text)))
                .collect::<Value>()
        });
        plain(parsed.collect())
    }

    async fn drafts(&self) -> String {
        let store = &self.server.store;
        let mut drafts = if store.library_home().await.unwrap().is_some() {
            let ledger = self.server.home.service.ledger().await.unwrap();
            ledger.read(Drafts::read).unwrap()
        } else {
            store.main_drafts().await.unwrap()
        };
        drafts.forget_times();
        let mut names = Plain(HashMap::new());
        let text = format!("{drafts:?}");
        let parts: Vec<_> = text.split('"').map(|part| names.text(part)).collect();
        parts.join("\"")
    }

    async fn answer(response: impl Future<Output = Response>) -> Answer {
        let (status, body) = answered(response.await).await;
        (status.as_u16(), body)
    }

    async fn call(&mut self, step: &Step) -> Answer {
        let owner = step.owner;
        let (state, auth, headers) = request(&self.routes, &actor(Some(owner), true));
        match &step.what {
            What::Mutate(mutation) => {
                let body = Json(mutation.clone());
                Self::answer(routes::mutate(state, auth, headers, body)).await
            }
            What::Archive {
                session,
                cmid,
                operation,
                off,
            } => {
                let (_, drafts) = self.server.hub.queue_and_drafts(session, |_| true).unwrap();
                let row = drafts.iter().find(|row| row.cmid.as_ref() == Some(cmid));
                let text = row.map(|row| row.text.clone()).unwrap_or_default();
                let body = json!({
                    "operation_id": operation,
                    "expected_text": format!("{text}{off}"),
                    "expected_content": row.map(|row| row.content.clone()).unwrap_or_default(),
                    "expected_schedule": row.and_then(|row| row.schedule.clone()),
                });
                let body = Json(serde_json::from_value(body).unwrap());
                let id = row.map_or_else(|| cmid.clone(), |row| row.id.clone());
                let path = UrlPath((session.clone(), id));
                let archive = routes::trash_session_draft(state, auth, headers, path, body);
                Self::answer(archive).await
            }
            What::Restore {
                draft,
                session,
                operation,
                expected,
            } => {
                let shown = self.shown(owner).await;
                let time = shown.iter().find(|d| d.id == *draft);
                let time = time.and_then(|d| d.trashed_at_ms).unwrap_or(1);
                // A repeat sends the same time, although the draft is gone.
                let time = *(self.known.times).entry(operation.clone()).or_insert(time);
                let body = json!({
                    "operation_id": operation,
                    "session_id": session,
                    "expected_revision": expected,
                    "expected_trashed_at_ms": time,
                });
                let body = Json(serde_json::from_value(body).unwrap());
                let path = UrlPath(draft.clone());
                Self::answer(routes::restore_to_session(state, auth, headers, path, body)).await
            }
            What::Purge { drafts, plan, off } => {
                let shown = self.shown(owner).await;
                let folders = self.server.store.load_session_folders().await.unwrap();
                let targets: Vec<_> = drafts
                    .iter()
                    .map(|id| {
                        let draft = shown.iter().find(|draft| draft.id == *id);
                        let parent = draft.and_then(|draft| draft.parent_id.as_ref());
                        let folder = folders.iter().find(|f| Some(&f.id) == parent);
                        let time = draft
                            .and_then(|draft| draft.trashed_at_ms)
                            .or_else(|| folder.and_then(|folder| folder.trashed_at_ms));
                        json!({
                            "id": id,
                            "expected_revision": draft.map_or(1, |draft| draft.revision) + off,
                            "expected_trashed_at_ms": time.unwrap_or(1),
                        })
                    })
                    .collect();
                if *plan {
                    let body = serde_json::from_value(json!({ "drafts": targets })).unwrap();
                    Self::answer(routes::purge_trash_plan(state, auth, headers, Json(body))).await
                } else {
                    let body = serde_json::from_value(json!({ "targets": targets })).unwrap();
                    let answer =
                        Self::answer(routes::purge(state, auth, headers, Json(body))).await;
                    if answer.0 == 200 {
                        let gone = drafts.iter().map(|id| (owner.to_owned(), id.clone()));
                        self.known.gone.extend(gone);
                    }
                    answer
                }
            }
            What::Expire { draft } => {
                let store = &self.server.store;
                let listed = store.list_trashed_drafts_for_retention().await.unwrap();
                let mut listed = listed.iter();
                let found = listed.find(|(of, id, _)| of == owner && id == draft);
                let Some((_, _, time)) = found else {
                    return (404, Value::Null);
                };
                let early = store.purge_expired_draft(owner, draft, time - 1).await;
                assert_eq!(early.unwrap(), None);
                let gone = store.purge_expired_draft(owner, draft, *time).await;
                self.known.gone.push((owner.to_owned(), draft.clone()));
                (200, json!(gone.unwrap()))
            }
            What::TrashFolder(folder) => {
                let path = UrlPath(folder.clone());
                let answer =
                    Self::answer(routes::trash_folder_only(state, auth, headers, path)).await;
                if answer.0 == 200 {
                    let receipt = answer.1["receipt_id"].as_str().unwrap().to_owned();
                    self.known.receipts.push((folder.clone(), receipt));
                }
                answer
            }
            What::UndoFolder(which) => {
                let Some((folder, receipt)) = self.known.receipts.get(*which).cloned() else {
                    return (404, Value::Null);
                };
                let body = serde_json::from_value(json!({ "receipt_id": receipt })).unwrap();
                let path = UrlPath(folder);
                let undo = routes::undo_trash_folder_only(state, auth, headers, path, Json(body));
                Self::answer(undo).await
            }
        }
    }

    /// Everything that can be read of the drafts of an owner.
    async fn reads(&self, owner: &str) -> Value {
        let store = &self.server.store;
        let caller = || {
            let (state, auth, _) = request(&self.routes, &actor(Some(owner), true));
            (state, auth)
        };
        let (state, auth) = caller();
        let mut read = vec![Self::answer(routes::list(state, auth)).await];
        for document in self.shown(owner).await {
            let path = || UrlPath(document.id.clone());
            let (state, auth) = caller();
            read.push(Self::answer(routes::read(state, auth, path())).await);
            let (state, auth) = caller();
            read.push(Self::answer(routes::history(state, auth, path())).await);
            let (state, auth) = caller();
            let index = Self::answer(routes::history_index(state, auth, path())).await;
            if let Some(first) = index.1.get(0) {
                let (state, auth) = caller();
                let revision = first["revision"].as_i64().unwrap();
                let path = UrlPath((document.id.clone(), revision));
                read.push(Self::answer(routes::history_snapshot(state, auth, path)).await);
            }
            read.push(index);
        }
        for (after, deleted) in [(None, true), (Some("d2"), false)] {
            let page = store.draft_documents_page(owner, after, 3, deleted).await;
            read.push((0, json!(page.unwrap())));
        }
        plain(json!(read))
    }
}

#[derive(Clone, Debug)]
struct Step {
    owner: &'static str,
    what: What,
}

#[derive(Clone, Debug)]
enum What {
    Mutate(DraftMutation),
    Archive {
        session: String,
        cmid: String,
        operation: String,
        off: &'static str,
    },
    Restore {
        draft: String,
        session: String,
        operation: String,
        expected: i64,
    },
    Purge {
        drafts: Vec<String>,
        plan: bool,
        off: i64,
    },
    Expire {
        draft: String,
    },
    TrashFolder(String),
    UndoFolder(usize),
}

impl What {
    const fn name(&self) -> &'static str {
        match self {
            Self::Mutate(_) => "mutate",
            Self::Archive { .. } => "archive",
            Self::Restore { .. } => "restore",
            Self::Purge { .. } => "purge",
            Self::Expire { .. } => "expire",
            Self::TrashFolder(_) => "trash a folder",
            Self::UndoFolder(_) => "undo a folder",
        }
    }
}

/// The next request, from what the first side shows.
async fn next(random: &mut StdRng, side: &Side, n: usize) -> Step {
    let owner = *OWNERS.choose(random).unwrap();
    let shown = side.shown(owner).await;
    let trashed: Vec<_> = shown.iter().filter(|draft| draft.deleted).collect();
    let session = format!("s{}", [0, 1, 4][random.gen_range(0..3)]);
    let what = match random.gen_range(0..14) {
        0..=2 => {
            let (_, rows) = side
                .server
                .hub
                .queue_and_drafts(&session, |_| true)
                .unwrap();
            let row = rows.choose(random).and_then(|row| row.cmid.clone());
            What::Archive {
                session,
                cmid: row.unwrap_or_else(|| "gone".into()),
                operation: format!("archive-{n}"),
                off: ["", " edited"][usize::from(random.gen_bool(0.1))],
            }
        }
        3 | 4 if !trashed.is_empty() => {
            let from_session: Vec<_> = trashed
                .iter()
                .filter(|draft| draft.source_session_id.is_some())
                .collect();
            let draft = match from_session.choose(random) {
                Some(draft) if random.gen_bool(0.9) => **draft,
                _ => *trashed.choose(random).unwrap(),
            };
            What::Restore {
                draft: draft.id.clone(),
                session: draft.source_session_id.clone().unwrap_or(session),
                operation: format!("restore-{n}"),
                expected: draft.revision + i64::from(random.gen_bool(0.1)),
            }
        }
        5 => What::Purge {
            drafts: shown
                .choose_multiple(random, 2)
                .filter(|draft| draft.deleted || draft.parent_id.is_some())
                .map(|draft| draft.id.clone())
                .chain(random.gen_bool(0.3).then(|| "d1".into()))
                .collect(),
            plan: random.gen_bool(0.5),
            off: i64::from(random.gen_bool(0.1)),
        },
        6 if !trashed.is_empty() => What::Expire {
            draft: trashed.choose(random).unwrap().id.clone(),
        },
        7 => {
            let folders = ["a0", "a1", "b0", "shared"];
            What::TrashFolder((*folders.choose(random).unwrap()).into())
        }
        8 => What::UndoFolder(random.gen_range(0..=side.known.receipts.len())),
        kind => {
            let mut mutation = random_mutation(random, &shown, n);
            let gone = side.known.gone.iter();
            let gone: Vec<_> = gone.filter(|(of, _)| of == owner).collect();
            // A client that has not heard of the deletion.
            if kind == 9
                && let Some((_, id)) = gone.choose(random)
            {
                mutation.document_id.clone_from(id);
            }
            What::Mutate(mutation)
        }
    };
    Step { owner, what }
}

/// The same requests to today's server, and to one whose library moves into the
/// ledger meanwhile. Answers, order of the news, and stored rows are the same.
#[tokio::test(flavor = "multi_thread")]
async fn both_sides_answer_the_same_requests_the_same_way() {
    let cases = [
        "mutate 200",
        "mutate 409",
        "mutate 410",
        "mutate 422",
        "archive 200",
        "archive 404",
        "archive 409",
        "restore 200",
        "restore 409",
        "restore again 200",
        "archive again 200",
        "purge 200",
        "purge 409",
        "expire 200",
        "trash a folder 200",
        "undo a folder 200",
        "undo a folder 409",
        "import of a draft folder",
    ];
    let mut seen = Seen::default();
    for number in 0..12 {
        if seen.enough(number, &cases) {
            break;
        }
        let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for dir in [&old_dir, &new_dir] {
            seed(&store(dir.path()).await).await;
        }
        let mut random = StdRng::seed_from_u64(number);
        let mut last = Vec::new();
        let mut known = [Known::default(), Known::default()];
        for round in 0..4 {
            let mut sides = [
                Side::start(old_dir.path()).await,
                Side::start(new_dir.path()).await,
            ];
            for (side, known) in sides.iter_mut().zip(&mut known) {
                side.known = std::mem::take(known);
            }
            for n in 0..45 {
                let n = 100 * round + n;
                let what = format!("seed {number}, step {n}");
                if n == 115 {
                    let [_, new] = &sides;
                    move_contents(&new.server, new_dir.path()).await.unwrap();
                }
                if n % 4 == 0 {
                    let session = format!("s{}", [0, 1, 4][random.gen_range(0..3)]);
                    let text = if n % 40 == 0 { "" } else { "text of a session" };
                    let content = (n % 8 == 0).then(|| json!({"type": "image", "data": n}));
                    for side in &sides {
                        let content = content.iter().cloned().collect();
                        let cmid = Some(format!("cm{n}"));
                        let hub = &side.server.hub;
                        hub.add_draft(&session, text.into(), content, cmid, &ME);
                    }
                }
                let again = !last.is_empty() && random.gen_bool(0.15);
                let step = if again {
                    Step::clone(last.choose(&mut random).unwrap())
                } else {
                    next(&mut random, &sides[0], n).await
                };
                let [old, new] = &mut sides;
                old.told();
                new.told();
                let theirs = old.call(&step).await;
                let ours = new.call(&step).await;
                let again = if again { " again" } else { "" };
                seen.add(&format!("{}{again} {}", step.what.name(), theirs.0), 1);
                assert_eq!(ours.0, theirs.0, "{what}: {step:?} {ours:?} {theirs:?}");
                assert_eq!(plain(ours.1), plain(theirs.1), "{what}: {step:?}");
                assert_eq!(new.told(), old.told(), "{what}: {step:?}");
                last.push(step);
                last.reverse();
                last.truncate(6);
                last.reverse();
            }
            for (n, side) in sides.iter().enumerate() {
                let moved = side.server.store.library_home().await.unwrap().is_some();
                assert_eq!(moved, n == 1 && round > 0);
            }
            let [old, new] = &sides;
            for owner in OWNERS {
                assert_eq!(new.reads(owner).await, old.reads(owner).await, "{owner}");
            }
            for session in ["s0", "s1", "s4"] {
                assert_eq!(plain(new.rows(session)), plain(old.rows(session)));
            }
            assert_eq!(new.drafts().await, old.drafts().await);
            let (ours, theirs) = (
                new.stored_rows(new_dir.path()).await,
                old.stored_rows(old_dir.path()).await,
            );
            assert_eq!(ours, theirs);
            for (side, known) in sides.into_iter().zip(&mut known) {
                let mut side = side;
                *known = std::mem::take(&mut side.known);
                let live = side.shown("alice").await;
                let mut live = live.iter();
                let folder = live.any(|d| d.kind == DraftKind::Folder && !d.deleted);
                if round > 0 && folder {
                    seen.add("import of a draft folder", 1);
                }
                side.stop().await;
            }
        }
        // The start after the last round has imported the draft folders of both.
        let sides = [
            Side::start(old_dir.path()).await,
            Side::start(new_dir.path()).await,
        ];
        let [old, new] = &sides;
        assert_eq!(new.drafts().await, old.drafts().await);
        assert_eq!(
            plain(new.server.hub.sync_value("folders")),
            plain(old.server.hub.sync_value("folders"))
        );
        for side in sides {
            side.stop().await;
        }
    }
    seen.require(&cases);
}

const BACK: &str = "MATRIX_TEST_DRAFT_ROUTE_BACK";

fn archive() -> Step {
    Step {
        owner: "alice",
        what: What::Archive {
            session: "s0".into(),
            cmid: "cm".into(),
            operation: "archive".into(),
            off: "",
        },
    }
}

fn restore(archived: &DraftDocument) -> Step {
    Step {
        owner: "alice",
        what: What::Restore {
            draft: archived.id.clone(),
            session: "s0".into(),
            operation: "restore".into(),
            expected: archived.revision,
        },
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let mut side = Side::start(&dir).await;
    let step = match std::env::var_os(BACK) {
        Some(_) => restore(&side.shown("alice").await[0]),
        None => archive(),
    };
    let answer = side.call(&step).await;
    panic!("not killed: {answer:?}");
}

/// The process gets SIGKILL between two steps of a request. The next start ends
/// it, and the same request again has the answer that it would have had.
#[tokio::test(flavor = "multi_thread")]
async fn a_killed_request_is_ended_by_the_next_start() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for back in [false, true] {
        for (point, moved) in [
            ("after the library began", false),
            ("after the answer", true),
            ("after the session", true),
            ("after the library ended", true),
        ] {
            let case = format!("back {back}, killed {point}");
            let dir = tempfile::tempdir().unwrap();
            let dir = dir.path();
            seed(&store(dir).await).await;
            let mut side = Side::start(dir).await;
            move_contents(&side.server, dir).await.unwrap();
            let hub = &side.server.hub;
            hub.add_draft("s0", "text".into(), vec![], Some("cm".into()), &ME);
            let mut request = archive();
            let mut known = Known::default();
            if back {
                assert_eq!(side.call(&request).await.0, 200, "{case}");
                let draft = side.shown("alice").await.remove(0);
                let time = draft.trashed_at_ms.unwrap();
                known.times.insert("restore".into(), time);
                request = restore(&draft);
            }
            side.server.flushed().await;
            side.stop().await;
            let mut child = Process::new(std::env::current_exe().unwrap());
            child
                .args([&format!("{module}::child"), "--exact", "--ignored"])
                .env(DIR, dir)
                .env(KILL_AT, point);
            if back {
                child.env(BACK, "1");
            }
            let ended = child.output().unwrap();
            let said = String::from_utf8_lossy(&ended.stderr);
            assert_eq!(ended.status.signal(), Some(9), "{case}: {said}");

            let mut side = Side::start(dir).await;
            side.known = known;
            for repeated in [false, true] {
                let in_trash = side.shown("alice").await.len();
                let in_session = side.rows("s0")[1].as_array().unwrap().len();
                let there = usize::from(moved || repeated);
                let expected = if back {
                    (1 - there, there)
                } else {
                    (there, 1 - there)
                };
                assert_eq!((in_trash, in_session), expected, "{case}");
                let open = side.server.store.open_draft_transfers().await.unwrap();
                assert_eq!(open, [], "{case}");
                let (status, body) = side.call(&request).await;
                assert_eq!(status, 200, "{case}: {body}");
            }
            if back {
                let id = side.rows("s0")[1][0]["id"].as_str().unwrap().to_owned();
                assert!(side.server.hub.remove_draft("s0", &id), "{case}");
            }
            side.stop().await;
        }
    }
}

/// A failure before the session has answered moves nothing. After its answer the
/// move is ended in the background.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_that_broke_off_is_given_up_or_ended() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(&store(dir).await).await;
    let side = Side::start(dir).await;
    move_contents(&side.server, dir).await.unwrap();
    let (hub, store) = (&side.server.hub, &side.server.store);
    hub.add_draft("s0", "text".into(), vec![], Some("cm".into()), &ME);
    side.server.flushed().await;
    let place = Place {
        hub: hub.clone(),
        store: store.clone(),
        home: store.library_writer().await.unwrap().unwrap(),
        session: "s0".into(),
        actors: Source::default(),
    };
    let row = || hub.queue_and_drafts("s0", |_| true).unwrap().1.remove(0);
    let mutation = DraftMutation {
        operation_id: "archive".into(),
        document_id: "document".into(),
        expected_revision: 0,
        change: DraftChange::Create {
            kind: DraftKind::Document,
            title: "T".into(),
            parent_id: None,
            body: "text".into(),
            attachments: Vec::new(),
            trashed: true,
            source_session_id: Some("s0".into()),
        },
    };
    for (point, moved) in [
        ("after the library began", false),
        ("after the session", true),
    ] {
        let options = DraftArchiveOptions {
            allow_session_provenance: true,
            ..Default::default()
        };
        let draft = Draft::new("alice", &mutation, &[], &options).unwrap();
        let reserved = hub.reserve_draft_for_transfer("s0", &row().id).unwrap();
        let (_, _, mut commit) = hub.stage_atomic_draft_removal("s0", &row().id).unwrap();
        let staged = Staged {
            lists: hub.snapshot_for_staged_transfer(&commit).unwrap(),
            commit: &mut commit,
        };
        let failed = failing_at(point, place.archive(draft, "cm", staged)).await;
        assert!(format!("{:#}", failed.unwrap_err()).contains(point));
        drop((reserved, commit));
        if moved {
            assert_eq!(side.shown("alice").await.len(), 0, "still on its way");
            let ended = async {
                while side.shown("alice").await.is_empty() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            let ended = tokio::time::timeout(Duration::from_secs(20), ended).await;
            ended.expect("nobody ended the move");
            assert_eq!(side.rows("s0")[1], json!([]));
        } else {
            assert_eq!(side.shown("alice").await.len(), 0);
            // The Hub does not keep it reserved.
            let (id, text) = (row().id, "text".to_owned());
            assert!(hub.edit_draft("s0", &id, "newer".into(), vec![], &ME));
            assert!(hub.edit_draft("s0", &id, text, vec![], &ME));
            side.server.flushed().await;
        }
        let _guard = place.lock().lock_owned().await;
        assert_eq!(store.open_draft_transfers().await.unwrap(), []);
    }
    drop(place);
    side.stop().await;
}

/// Neither side has the drafts. Nothing is guessed, and the reason is given.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_ledger_every_request_gives_the_reason_and_sessions_start() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(&store(dir).await).await;
    let mut side = Side::start(dir).await;
    let mutation = |n: usize| DraftMutation {
        operation_id: format!("op-{n}"),
        document_id: format!("doc-{n}"),
        expected_revision: 0,
        change: DraftChange::Create {
            kind: DraftKind::Document,
            title: "T".into(),
            parent_id: None,
            body: "body".into(),
            attachments: Vec::new(),
            trashed: false,
            source_session_id: None,
        },
    };
    let step = |what| Step {
        owner: "alice",
        what,
    };
    let made = side.call(&step(What::Mutate(mutation(1)))).await;
    assert_eq!(made.0, 200, "{made:?}");
    move_contents(&side.server, dir).await.unwrap();
    side.stop().await;
    let away = dir.join("away");
    std::fs::rename(super::state(dir), &away).unwrap();

    let side = Side::start(dir).await;
    assert_eq!(side.server.hub.session_list().len(), 8);
    let store = &side.server.store;
    let hub = &side.server.hub;
    hub.add_draft("s0", "text".into(), vec![], Some("cm".into()), &ME);
    side.server.flushed().await;
    let caller = || request(&side.routes, &actor(Some("alice"), true));
    let id = || UrlPath("doc-1".to_owned());
    let mut answers = Vec::new();
    let (state, auth, _) = caller();
    answers.push(Side::answer(routes::list(state, auth)).await);
    let (state, auth, _) = caller();
    answers.push(Side::answer(routes::read(state, auth, id())).await);
    let (state, auth, _) = caller();
    answers.push(Side::answer(routes::history(state, auth, id())).await);
    let (state, auth, headers) = caller();
    answers.push(Side::answer(routes::mutate(state, auth, headers, Json(mutation(2)))).await);
    let (state, auth, headers) = caller();
    let targets = json!({"targets": [
        {"id": "doc-1", "expected_revision": 1, "expected_trashed_at_ms": 1}
    ]});
    let body = Json(serde_json::from_value(targets).unwrap());
    answers.push(Side::answer(routes::purge(state, auth, headers, body)).await);
    let (state, auth, headers) = caller();
    let row = side.rows("s0")[1][0]["id"].as_str().unwrap().to_owned();
    let body = json!({
        "operation_id": "archive", "expected_text": "text",
        "expected_content": side.rows("s0")[1][0]["content"],
    });
    let body = Json(serde_json::from_value(body).unwrap());
    let path = UrlPath(("s0".to_owned(), row.clone()));
    let archive = routes::trash_session_draft(state, auth, headers, path, body);
    answers.push(Side::answer(archive).await);
    let (state, auth, headers) = caller();
    let body = json!({
        "operation_id": "restore", "session_id": "s0", "expected_revision": 1,
        "expected_trashed_at_ms": 1,
    });
    let body = Json(serde_json::from_value(body).unwrap());
    let restore = routes::restore_to_session(state, auth, headers, id(), body);
    answers.push(Side::answer(restore).await);
    for (n, (status, body)) in answers.iter().enumerate() {
        let error = body["error"].as_str().unwrap();
        assert_eq!(*status, 503, "{n}: {error}");
        assert!(error.contains("no configured Home ledger"), "{n}: {error}");
    }
    assert!(
        store
            .list_trashed_drafts_for_retention()
            .await
            .unwrap_err()
            .is::<LibraryUnavailable>()
    );
    // The draft of the session is still there, and free.
    assert!(hub.edit_draft("s0", &row, "newer".into(), vec![], &ME));
    side.stop().await;

    std::fs::remove_dir_all(super::state(dir)).unwrap();
    std::fs::rename(&away, super::state(dir)).unwrap();
    let side = Side::start(dir).await;
    assert_eq!(side.shown("alice").await.len(), 1);
    side.stop().await;
}

/// A draft in the Trash without its time, as an earlier release leaves it. The
/// move repairs it before the mark refuses that.
#[tokio::test(flavor = "multi_thread")]
async fn a_draft_of_an_earlier_release_moves_with_its_repair() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(&store(dir).await).await;
    let mut side = Side::start(dir).await;
    let hub = &side.server.hub;
    hub.add_draft("s0", "text".into(), vec![], Some("cm".into()), &ME);
    side.server.flushed().await;
    assert_eq!(side.call(&archive()).await.0, 200);
    let store = &side.server.store;
    let lost = "DELETE FROM draft_document_trash_meta";
    store.execute_for_test(lost).await.unwrap();
    move_contents(&side.server, dir).await.unwrap();
    assert!(store.library_home().await.unwrap().is_some());
    let [draft] = side.shown("alice").await.try_into().unwrap();
    assert!(draft.deleted && draft.trashed_at_ms.is_some());
    // The repair does not know the session any more, as today.
    assert_eq!(draft.source_session_id, None);
    side.stop().await;
}
