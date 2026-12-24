//! Moving only a folder into the Trash, and back: today's routes in one server,
//! and one commit of the library in another Home.
use super::{
    drafts::import_drafts,
    folders::{command, import, ledger_folders, timeless},
    *,
};
use axum::{
    Extension, Json,
    extract::{Path as UrlPath, State},
    http::{HeaderMap, HeaderName, StatusCode},
    response::Response,
};

use crate::{
    admin::AdminRole,
    product_auth::ProductPrincipal,
    server::{
        AppState, AuthenticatedProductRequest, capability_exposure::test_support::Fixture,
        draft_documents, sync_dataset,
    },
    store::{
        draft_documents::{
            DraftArchiveOptions, DraftChange, DraftDocument, DraftKind, DraftMutation, DraftResult,
            FolderTrashOnlyReceiptPayload,
        },
        library::{
            documents::Drafts,
            folder_only::{Request, Undo},
            folders::{Change, Contents, Refused},
            trash::{self, Sessions},
        },
    },
};

/// In every draft, to look for it where it must not be.
pub(super) const TEXT: &str = "private-text";
/// Session, owner, folder, and whether it is in the Trash. All have the project
/// `tmp`.
const SESSIONS: [(&str, Option<&str>, Option<&str>, bool); 7] = [
    ("s0", None, None, false),
    ("s1", Some("alice"), None, false),
    ("s2", Some("alice"), Some("a0"), false),
    ("s3", Some("bob"), None, false),
    ("s4", Some("bob"), Some("shared"), false),
    ("s5", Some("alice"), Some("a0"), true),
    ("s6", Some("alice"), Some(""), false),
];

pub(super) fn actor(user: Option<&str>, sees_all: bool) -> FolderActor {
    FolderActor {
        user_id: user.map(Into::into),
        sees_all,
    }
}

pub(super) struct Pair {
    pub(super) today: Server,
    /// Today's routes over that server.
    routes: Fixture,
    old: PathBuf,
    new: PathBuf,
    pub(super) store: Store,
    pub(super) home: OpenedHomeAdmission,
    pub(super) turn: usize,
}

type Moved = Vec<(String, DraftDocument)>;
type Outcome = std::result::Result<(FolderTrashOnlyReceiptPayload, Moved), String>;

/// The answer of today with its lists of sessions and drafts in one order.
fn sorted(mut body: Value) -> Value {
    for list in ["moved_sessions", "moved_drafts"] {
        let list = body[list].as_array_mut().unwrap();
        list.sort_by_key(ToString::to_string);
    }
    body
}

pub(super) async fn with_routes(dir: &Path) -> (Server, Fixture) {
    let server = Server::start(dir).await;
    let routes = Fixture::over(server.store.clone(), server.hub.clone());
    let routes = Box::pin(routes).await;
    (server, routes)
}

/// What every route gets from this user.
pub(super) fn request(
    routes: &Fixture,
    actor: &FolderActor,
) -> (
    State<Arc<AppState>>,
    Extension<AuthenticatedProductRequest>,
    HeaderMap,
) {
    let state = &routes.state;
    let user = actor.user_id.clone().unwrap();
    let role = if actor.sees_all {
        AdminRole::Owner
    } else {
        AdminRole::Operator
    };
    let auth = AuthenticatedProductRequest {
        principal: ProductPrincipal {
            username: user.clone(),
            user_id: user,
            role,
        },
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let dataset = sync_dataset::descriptor(&state.service_id, &auth.principal);
    let dataset = json!(dataset)["dataset_id"].as_str().unwrap().to_owned();
    let headers = HeaderMap::from_iter([(
        HeaderName::from_static(draft_documents::DATASET_HEADER),
        dataset.parse().unwrap(),
    )]);
    (State(Arc::clone(state)), Extension(auth), headers)
}

pub(super) async fn answered(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    (status, serde_json::from_slice(&body.unwrap()).unwrap())
}

/// Call a route of today as this user. Err is the reason it gives.
pub(super) async fn route(
    routes: &Fixture,
    actor: &FolderActor,
    folder: &str,
    undo: Option<&str>,
) -> std::result::Result<Value, String> {
    let (state, auth, headers) = request(routes, actor);
    let folder = UrlPath(folder.to_owned());
    let response = match undo {
        None => draft_documents::trash_folder_only(state, auth, headers, folder).await,
        Some(receipt) => {
            let body = serde_json::from_value(json!({"receipt_id": receipt})).unwrap();
            draft_documents::undo_trash_folder_only(state, auth, headers, folder, Json(body)).await
        }
    };
    let (status, body) = answered(response).await;
    if status.is_success() {
        return Ok(body);
    }
    assert!(
        [StatusCode::CONFLICT, StatusCode::FORBIDDEN].contains(&status),
        "{status}: {body}"
    );
    Err(body["error"].as_str().unwrap().to_owned())
}

/// How often each case came up in the random changes.
#[derive(Default)]
pub(super) struct Seen(std::collections::BTreeMap<String, usize>);

impl Seen {
    pub(super) fn add(&mut self, case: &str, times: usize) {
        *self.0.entry(case.to_owned()).or_default() += times;
    }

    /// Go on after four rounds only while a case is missing.
    pub(super) fn enough(&self, round: u64, cases: &[&str]) -> bool {
        round >= 4
            && cases
                .iter()
                .all(|case| self.0.get(*case).is_some_and(|times| *times > 0))
    }

    /// Every one of these cases came up.
    pub(super) fn require(&self, cases: &[&str]) {
        println!("seen {:?}", self.0);
        let missing: Vec<_> = cases
            .iter()
            .filter(|case| self.0.get(**case).is_none_or(|times| *times == 0))
            .collect();
        assert!(
            missing.is_empty(),
            "never seen: {missing:?} in {:?}",
            self.0
        );
    }
}

impl Pair {
    pub(super) async fn new(old: &Path, new: &Path) -> Self {
        let server = Server::start(old).await;
        for (id, ..) in SESSIONS {
            server.create(id);
        }
        for (user, id, parent, project) in [
            (Some("alice"), "a0", None, None),
            (Some("alice"), "a1", Some("a0"), Some("tmp")),
            (Some("bob"), "b0", None, Some("tmp")),
            (None, "shared", None, None),
            (Some("bob"), "b1", Some("shared"), None),
            (Some("alice"), "a2", Some("shared"), None),
        ] {
            let args = json!({"id": id, "name": id, "parent": parent, "project": project});
            let id = format!("seed-{id}");
            let made = server
                .hub
                .sync_apply_as(&actor(user, true), "folders", id, "create", &args);
            made.unwrap();
        }
        server.flushed().await;
        users(&server.store).await;
        for (id, owner, folder, trashed) in SESSIONS {
            let text = |value: Option<&str>| value.map_or("NULL".into(), |v| format!("'{v}'"));
            server
                .store
                .execute_for_test(&format!(
                    "UPDATE sessions SET workspace_name='tmp',owner_user_id={},folder_id={},trashed_at_ms={}
                     WHERE id='{id}'",
                    text(owner),
                    text(folder),
                    if trashed { "5" } else { "NULL" }
                ))
                .await
                .unwrap();
        }
        server.stop().await;
        let copy = new.join("main.sqlite").display().to_string();
        let source = Connection::open(old.join("main.sqlite")).unwrap();
        source.execute("VACUUM INTO ?", [copy]).unwrap();
        drop(source);
        let (store, home) = (store(new).await, open(new).await);
        import(&store, &home).await;
        import_drafts(&store, &home).await;
        let (today, routes) = with_routes(old).await;
        Self {
            today,
            routes,
            old: old.into(),
            new: new.into(),
            store,
            home,
            turn: 0,
        }
    }

    pub(super) async fn restart(self) -> Self {
        let Self {
            today,
            routes,
            old,
            new,
            store,
            home,
            turn,
        } = self;
        drop(routes);
        today.stop().await;
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        home.shutdown().await.unwrap();
        drop((home, store));
        gone(&runtime).await;
        let (store, home) = (super::store(&new).await, open(&new).await);
        let (today, routes) = with_routes(&old).await;
        Self {
            today,
            routes,
            old,
            new,
            store,
            home,
            turn,
        }
    }

    pub(super) async fn close(self) {
        drop(self.routes);
        self.home.shutdown().await.unwrap();
        self.today.stop().await;
    }

    pub(super) async fn try_command(&mut self, step: Command) -> Result<Reply> {
        self.turn += 1;
        let reply = command(&self.home, &format!("turn-{}", self.turn), step).await?;
        Ok(serde_json::from_value(reply.expect("each ID is new")).unwrap())
    }

    pub(super) async fn command(&mut self, step: Command) -> std::result::Result<Reply, String> {
        match self.try_command(step).await {
            Ok(reply) => Ok(reply),
            Err(error) => match error.downcast_ref::<Refused>() {
                Some(refused) => Err(refused.0.clone()),
                None => panic!("{error:#}"),
            },
        }
    }

    async fn moved(&mut self, step: Command) -> Outcome {
        match self.command(step).await? {
            Reply::FolderOnly { receipt, drafts } => Ok((*receipt, drafts)),
            other => panic!("{other:?}"),
        }
    }

    pub(super) async fn contents(&self) -> (Contents, Drafts) {
        let ledger = self.home.service.ledger().await.unwrap();
        let folders = timeless(ledger_folders(&self.home).await);
        (folders, ledger.read(Drafts::read).unwrap())
    }

    pub(super) async fn agree(&self, what: &str) {
        self.today.flushed().await;
        let (folders, mut drafts) = self.contents().await;
        let store = &self.today.store;
        assert_eq!(
            folders,
            timeless(store.main_folders().await.unwrap()),
            "{what}"
        );
        let mut theirs = store.main_drafts().await.unwrap();
        drafts.forget_times();
        theirs.forget_times();
        assert_eq!(drafts, theirs, "{what}");
    }

    pub(super) async fn folders(&mut self, user: Option<&str>, mutation: &str, args: Value) {
        let id = format!("today-{}", self.turn);
        let theirs =
            self.today
                .hub
                .sync_apply_as(&actor(user, true), "folders", id, mutation, &args);
        self.today.flushed().await;
        let change = Change {
            user: user.map(Into::into),
            sees_all: true,
            mutation: mutation.into(),
            args,
        };
        let ours = self.command(Command::Folders(change)).await;
        assert_eq!(ours.map(drop), theirs.map(drop));
    }

    pub(super) async fn draft(
        &mut self,
        owner: &str,
        id: &str,
        revision: i64,
        change: DraftChange,
    ) -> bool {
        let shared: Vec<_> = self
            .today
            .store
            .main_folders()
            .await
            .unwrap()
            .tree()
            .unwrap()
            .folders()
            .iter()
            .filter(|f| f.owner_user_id.as_deref().is_none_or(|id| id == owner))
            .cloned()
            .collect();
        let mutation = DraftMutation {
            operation_id: format!("draft-{}", self.turn),
            document_id: id.into(),
            expected_revision: revision,
            change,
        };
        let options = DraftArchiveOptions::default();
        let theirs = self
            .today
            .store
            .mutate_draft_document_with_options(owner, &mutation, &shared, &options)
            .await
            .unwrap();
        let draft = Draft {
            owner: owner.into(),
            request_hash: hex_sha256(&serde_json::to_vec(&mutation).unwrap()),
            mutation,
            origin: None,
            folders: Vec::new(),
        };
        let (named, _kept) = self.home.service.drafts.put(draft).unwrap();
        let ours = self.command(Command::Draft(named)).await.unwrap();
        let Reply::Draft { result, .. } = ours else {
            panic!("{ours:?}");
        };
        let applied = |result: &DraftResult| matches!(result, DraftResult::Applied(_));
        assert_eq!(applied(&result), applied(&theirs.result));
        applied(&result)
    }

    /// What the Hub will tell the library about its sessions.
    async fn request(&self, actor: &FolderActor, id: &str, folder: &str, now: i64) -> Request {
        let tree = ledger_folders(&self.home).await.tree().unwrap();
        let by_project = SESSIONS.iter().filter(|(session, owner, _, trashed)| {
            let own = self::actor(*owner, owner.is_none());
            !trashed && tree.display_folder(&own, session, Some("tmp")).as_deref() == Some(folder)
        });
        let forbidden = SESSIONS
            .iter()
            .filter(|(_, owner, ..)| !actor.sees_all && *owner != actor.user_id.as_deref());
        Request {
            receipt: id.into(),
            user: actor.user_id.clone(),
            sees_all: actor.sees_all,
            folder: folder.into(),
            at_ms: now,
            by_project: by_project.map(|(id, ..)| (*id).to_owned()).collect(),
            forbidden: forbidden.map(|(id, ..)| (*id).to_owned()).collect(),
        }
    }

    /// The receipt, if the folder went into the Trash.
    async fn trash(
        &mut self,
        actor: &FolderActor,
        folder: &str,
    ) -> std::result::Result<Value, String> {
        let theirs = route(&self.routes, actor, folder, None).await;
        let (id, now) = match &theirs {
            Ok(body) => (
                body["receipt_id"].as_str().unwrap().to_owned(),
                body["trashed_at_ms"].as_i64().unwrap(),
            ),
            Err(_) => (format!("refused-{}", self.turn), 1),
        };
        let request = self.request(actor, &id, folder, now).await;
        let ours = self.moved(Command::TrashFolderOnly(request)).await;
        let ours = ours.map(|(receipt, moved)| {
            let named = moved.iter().map(|(owner, draft)| (owner, &draft.id));
            let receipts = receipt.moved_drafts.iter();
            assert!(named.eq(receipts.map(|draft| (&draft.owner, &draft.id))));
            let mut body = serde_json::to_value(receipt).unwrap();
            // The route does not show it.
            body.as_object_mut().unwrap().remove("owner").unwrap();
            body
        });
        assert_eq!(ours.map(sorted), theirs.clone().map(sorted), "{folder}");
        theirs
    }

    /// The drafts that came back.
    async fn undo(
        &mut self,
        actor: &FolderActor,
        id: &str,
        folder: &str,
    ) -> std::result::Result<Vec<String>, String> {
        let sessions = SESSIONS.iter().filter(|(_, owner, _, trashed)| {
            !trashed && (actor.sees_all || *owner == actor.user_id.as_deref())
        });
        let undo = Undo {
            receipt: id.into(),
            user: actor.user_id.clone(),
            sees_all: actor.sees_all,
            caller: actor.user_id.clone().unwrap(),
            folder: folder.into(),
            sessions: sessions.map(|(id, ..)| (*id).to_owned()).collect(),
        };
        let theirs = route(&self.routes, actor, folder, Some(id))
            .await
            .map(|body| {
                assert_eq!(body["restored_folder_id"], json!(folder));
                let mut drafts: Vec<String> =
                    serde_json::from_value(body["restored_drafts"].clone()).unwrap();
                drafts.sort();
                drafts
            });
        let ours = self.moved(Command::UndoFolderOnly(undo)).await;
        let ours = ours.map(|(_, moved)| {
            let mut drafts: Vec<_> = moved.into_iter().map(|(_, draft)| draft.id).collect();
            drafts.sort();
            drafts
        });
        assert_eq!(ours, theirs, "{folder}");
        ours
    }

    async fn drafts_of(&self, owner: &str) -> Vec<DraftDocument> {
        let mut drafts = self.today.store.draft_documents(owner).await.unwrap();
        drafts.retain(|draft| !draft.deleted);
        drafts
    }
}

pub(super) fn new_draft(folder: &str) -> DraftChange {
    DraftChange::Create {
        kind: DraftKind::Document,
        title: "Draft".into(),
        parent_id: Some(folder.into()),
        body: TEXT.into(),
        attachments: Vec::new(),
        trashed: false,
        source_session_id: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_goes_alone_and_comes_back_like_today_over_random_changes() {
    const CASES: &[&str] = &[
        "trashed",
        "sessions by project",
        "placed sessions",
        "moved_folders",
        "moved_drafts",
        "undone",
        "drafts back",
        "Folder is already in Trash",
        "not allowed to change this folder",
        "Not allowed to move another user's session in this folder",
        "This folder Trash action was already undone",
        "Undo receipt does not match this folder",
        "Not allowed to restore another user's drafts",
    ];
    let mut seen = Seen::default();
    for seed in 0..20 {
        if seen.enough(seed, CASES) {
            break;
        }
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut pair = Box::pin(Pair::new(old.path(), new.path())).await;
        let mut random = StdRng::seed_from_u64(seed);
        let mut receipts: Vec<(String, String)> = Vec::new();
        for n in 0..90 {
            let what = format!("seed {seed} step {n}");
            let known = pair.contents().await.0.folders;
            let folder = known.choose(&mut random).unwrap().id.clone();
            let other = known.choose(&mut random).unwrap().id.clone();
            let caller = ["alice", "bob"][random.gen_range(0..2)];
            let actor = actor(Some(caller), random.gen_bool(0.6));
            match random.gen_range(0..12) {
                0 => {
                    let args = json!({"id": format!("f{n}"), "name": "F", "parent": folder});
                    let user = [Some("alice"), Some("bob"), None][random.gen_range(0..3)];
                    pair.folders(user, "create", args).await;
                }
                1 => {
                    let args = json!({"id": folder, "parent": other});
                    pair.folders(Some("alice"), "move", args).await;
                }
                2 => {
                    let project = ["tmp", "p"].choose(&mut random);
                    let args = json!({"id": folder, "project": project});
                    pair.folders(Some("alice"), "bind", args).await;
                }
                3 => {
                    let session = SESSIONS.choose(&mut random).unwrap().0;
                    let args = json!({"folder": folder, "session_ids": [session]});
                    pair.folders(Some("alice"), "place", args).await;
                }
                4 | 5 => {
                    let id = format!("d{n}");
                    pair.draft(caller, &id, 0, new_draft(&folder)).await;
                }
                6 => {
                    let known = pair.drafts_of(caller).await;
                    if let Some(draft) = known.choose(&mut random) {
                        let (revision, change) = match random.gen_range(0..3) {
                            0 => (draft.revision, DraftChange::Trash),
                            1 => {
                                let body = format!("{TEXT} {n}");
                                (draft.body_revision, DraftChange::WriteText { body })
                            }
                            _ => {
                                let parent_id = Some(folder);
                                (draft.metadata_revision, DraftChange::Move { parent_id })
                            }
                        };
                        pair.draft(caller, &draft.id, revision, change).await;
                    }
                }
                7..=9 => match pair.trash(&actor, &folder).await {
                    Ok(body) => {
                        seen.add("trashed", 1);
                        let sessions = body["moved_sessions"].as_array().unwrap();
                        let by_project = |one: &&Value| one["was_implicit"] == json!(true);
                        let by_project = sessions.iter().filter(by_project).count();
                        seen.add("sessions by project", by_project);
                        seen.add("placed sessions", sessions.len() - by_project);
                        for list in ["moved_folders", "moved_drafts"] {
                            seen.add(list, body[list].as_array().unwrap().len());
                        }
                        let id = body["receipt_id"].as_str().unwrap().to_owned();
                        receipts.push((id, folder));
                    }
                    Err(reason) => seen.add(&reason, 1),
                },
                _ => {
                    let unknown = ("fto-unknown".to_owned(), folder.clone());
                    let (id, own) = match receipts.last() {
                        Some(last) if random.gen_bool(0.7) => last.clone(),
                        _ => receipts.choose(&mut random).cloned().unwrap_or(unknown),
                    };
                    let wrong = random.gen_bool(0.05);
                    let of = if wrong { &other } else { &own };
                    match pair.undo(&actor, &id, of).await {
                        Ok(moved) => {
                            seen.add("undone", 1);
                            seen.add("drafts back", moved.len());
                        }
                        Err(reason) => seen.add(&reason, 1),
                    }
                }
            }
            pair.agree(&what).await;
            if n % 30 == 29 {
                pair = Box::pin(pair.restart()).await;
                pair.agree(&what).await;
            }
        }
        pair.close().await;
        let kept = rows(
            &state(new.path()).join("home.sqlite3"),
            &format!(
                "SELECT CAST(coalesce(sum(instr(CAST(record AS TEXT),'{TEXT}')>0
                     OR instr(CAST(state AS TEXT),'{TEXT}')>0),0) AS TEXT) FROM history"
            ),
        );
        assert_eq!(kept[0][0], "0");
    }
    seen.require(CASES);
}

/// Sessions and drafts of two owners in one shared folder, with folders of both.
#[tokio::test(flavor = "multi_thread")]
async fn an_undo_brings_back_only_what_has_not_moved_since_and_only_once() {
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut pair = Pair::new(old.path(), new.path()).await;
    for (owner, id) in [
        ("alice", "da"),
        ("alice", "again"),
        ("alice", "written"),
        ("bob", "db"),
    ] {
        assert!(pair.draft(owner, id, 0, new_draft("shared")).await);
        pair.turn += 1;
    }
    let all = actor(Some("alice"), true);
    let bob = actor(Some("bob"), false);
    let one = pair.trash(&all, "shared").await.unwrap();
    let one = one["receipt_id"].as_str().unwrap().to_owned();
    pair.agree("trashed").await;

    let find = |drafts: Vec<DraftDocument>, id: &str| {
        let mut drafts = drafts.into_iter();
        drafts.find(|draft| draft.id == id).unwrap()
    };
    // Moved away by its owner, and one whose text alone has changed.
    let again = find(pair.drafts_of("alice").await, "again");
    let parent_id = Some("a0".to_owned());
    let change = DraftChange::Move { parent_id };
    assert!(
        pair.draft("alice", "again", again.metadata_revision, change)
            .await
    );
    let written = find(pair.drafts_of("alice").await, "written");
    let body = format!("{TEXT} new");
    let change = DraftChange::WriteText { body };
    assert!(
        pair.draft("alice", "written", written.body_revision, change)
            .await
    );
    pair = pair.restart().await;

    let refused = pair.undo(&bob, &one, "shared").await;
    assert_eq!(
        refused.unwrap_err(),
        "Not allowed to restore another user's drafts"
    );
    let refused = pair.undo(&all, &one, "a0").await;
    assert_eq!(
        refused.unwrap_err(),
        "Undo receipt does not match this folder"
    );
    let moved = pair.undo(&all, &one, "shared").await.unwrap();
    assert_eq!(moved, ["da", "db", "written"]);
    pair.agree("undone").await;
    let written = pair.today.store.draft_document("alice", "written").await;
    assert_eq!(written.unwrap().unwrap().body, format!("{TEXT} new"));

    pair = pair.restart().await;
    let again = pair.undo(&all, &one, "shared").await;
    assert_eq!(
        again.unwrap_err(),
        "This folder Trash action was already undone"
    );
    pair.agree("undone twice").await;
    pair.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_goes_alone_once_and_not_while_an_operation_is_open() {
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut pair = Pair::new(old.path(), new.path()).await;
    let all = actor(Some("alice"), true);
    let request = pair.request(&all, "one", "a0", 1_000).await;
    let trash = || Command::TrashFolderOnly(request.clone());
    let undo = Undo {
        receipt: "one".into(),
        user: Some("alice".into()),
        sees_all: true,
        caller: "alice".into(),
        folder: "a0".into(),
        sessions: Vec::new(),
    };
    let open = trash::Request {
        user: Some("alice".into()),
        sees_all: true,
        folders: vec!["b0".into()],
        sessions: Sessions::Trash {
            at_ms: 5,
            members: Vec::new(),
        },
    };
    let busy = "A folder Trash operation is in progress; try again";
    for step in [trash(), Command::UndoFolderOnly(undo)] {
        let operation = format!("op-{}", pair.turn);
        let record = Command::Record {
            operation: operation.clone(),
            request: open.clone(),
        };
        pair.command(record).await.unwrap();
        let before = pair.contents().await;
        assert_eq!(pair.moved(step.clone()).await.unwrap_err(), busy);
        assert_eq!(pair.contents().await, before);
        let commit = false;
        let end = Command::Decide { operation, commit };
        pair.command(end).await.unwrap();
        pair.moved(step).await.unwrap();
    }

    // The same request again, as after a lost answer.
    let before = pair.contents().await;
    let twice = pair.request(&all, "two", "a0", 2_000).await;
    let twice = Command::TrashFolderOnly(twice);
    let first = command(&pair.home, "two", twice.clone()).await.unwrap();
    assert!(first.is_some());
    let after = pair.contents().await;
    assert_ne!(after, before);
    assert_eq!(command(&pair.home, "two", twice).await.unwrap(), None);
    // No receipt is ever replaced.
    let reused = command(&pair.home, "three", trash()).await;
    assert!(!reused.unwrap_err().is::<Refused>());
    assert_eq!(pair.contents().await, after);
    pair.close().await;
}
