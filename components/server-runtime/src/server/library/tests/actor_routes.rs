//! The routes that take a draft out of a session or bring it back, for a session
//! of the Hub and for one whose queue an actor has.
use axum::{Json, extract::Path as UrlPath, response::Response};

use super::{
    actors::Actors,
    folder_only::{actor, answered, request, with_routes},
    folders::seed,
    side::move_contents,
    *,
};
use crate::{
    core::QueuedMessage,
    matrix_session_rules::session::{
        Command as Rule, Delivery as RuleDelivery, Kind, New, Origin as By, Text,
    },
    model::Delivery,
    prompt_origin::RequestCaller,
    server::{
        actor_commands::Answer as Said, capability_exposure::test_support::Fixture,
        draft_documents as routes, session_actor::commands::Fault,
    },
    store::draft_documents::DraftDocument,
};

const OWNER: &str = "alice";
const ME: RequestCaller = RequestCaller::Person;
/// The session of the Hub, and that of the actor.
const BOTH: [&str; 2] = ["s", "a"];
const LATER: i64 = 4_000_000_000_000;

type Answer = (u16, Value);

struct Desk {
    actors: Actors,
    routes: Fixture,
    turn: usize,
}

/// Without the IDs that differ between two sessions.
fn plain(value: Value) -> Value {
    match value {
        Value::String(text) => {
            let known = ["recovery-", "restore-", "draft-", "sd"];
            let made = known.iter().find(|start| text.starts_with(**start));
            let item = text.len() == 25 && text.starts_with('i');
            match made {
                Some(start) => json!(format!("{start}*")),
                None if item => json!("draft-*"),
                None if BOTH.contains(&&*text) => json!("session"),
                None => json!(text),
            }
        }
        Value::Array(list) => list.into_iter().map(plain).collect(),
        Value::Object(fields) => {
            let fields = fields
                .into_iter()
                .filter(|(name, _)| name != "updated_at_ms");
            let fields = fields.map(|(name, value)| {
                let time = name == "created_at_ms" || name == "trashed_at_ms";
                let id = matches!(&*name, "id" | "restored_draft_id" | "purged_draft_id");
                let value = match value {
                    _ if time => json!(0),
                    // The Hub and an actor give their rows different names.
                    Value::String(row) if id && !row.starts_with("recovery-") => json!("*"),
                    value => plain(value),
                };
                (name, value)
            });
            fields.collect::<serde_json::Map<_, _>>().into()
        }
        other => other,
    }
}

impl Desk {
    async fn start(dir: &Path) -> Self {
        seed(&store(dir).await).await;
        let (server, routes) = with_routes(dir).await;
        move_contents(&server, dir).await.unwrap();
        let actors = Actors::over(server).await;
        let commands = &routes.state.session_maintenance.commands;
        assert!(commands.install(actors.commands.clone()));
        Self {
            actors,
            routes,
            turn: 0,
        }
    }

    async fn stop(self) {
        drop(self.routes);
        self.actors.stop().await;
    }

    fn drafts(&self, session: &str) -> Vec<QueuedMessage> {
        let hub = &self.actors.server.hub;
        hub.queue_and_drafts(session, |_| true).unwrap().1
    }

    async fn tell(&mut self, rule: Rule, text: &str) {
        self.turn += 1;
        let op = format!("desk-{}", self.turn);
        let said = self.actors.tell(&op, rule, Some(text)).await;
        assert!(matches!(said, Said::Done { .. }), "{said:?}");
    }

    async fn add(&mut self, session: &str, cmid: &str, text: &str) {
        if session == "s" {
            let hub = &self.actors.server.hub;
            hub.add_draft("s", text.into(), vec![], Some(cmid.into()), &ME);
            return;
        }
        let new = New {
            id: format!("item-{cmid}"),
            cmid: Some(cmid.into()),
            kind: Kind::Prompt,
            text: Text::Given,
        };
        let by = By::Owner;
        self.tell(Rule::AddDraft { new, by }, text).await;
    }

    async fn edit(&mut self, session: &str, id: &str, text: &str) {
        let hub = &self.actors.server.hub;
        if session == "s" {
            assert!(hub.edit_draft("s", id, text.into(), vec![], &ME));
            return;
        }
        let edit = Rule::EditDraft {
            id: hub.actor_item("a", id),
            text: Text::Given,
            by: By::Owner,
        };
        self.tell(edit, text).await;
    }

    async fn schedule(&mut self, session: &str, row: &QueuedMessage) {
        let hub = &self.actors.server.hub;
        let (id, cmid) = (Some(row.id.clone()), row.cmid.clone());
        if session == "s" {
            let text = row.text.clone();
            hub.schedule_draft("s", id, cmid, text, vec![], LATER, Delivery::Back, &ME);
            return;
        }
        let item = hub.actor_item("a", &row.id);
        let rule = Rule::ScheduleDraft {
            id: Some(item.clone()),
            new: New {
                id: item,
                cmid,
                kind: Kind::Prompt,
                text: Text::Given,
            },
            at_ms: LATER,
            delivery: RuleDelivery::Queue,
            by: By::Owner,
        };
        self.tell(rule, &row.text).await;
    }

    async fn answer(response: impl Future<Output = Response>) -> Answer {
        let (status, body) = answered(response.await).await;
        (status.as_u16(), body)
    }

    async fn archive(&self, session: &str, row: &QueuedMessage, op: &str) -> Answer {
        let (state, auth, headers) = request(&self.routes, &actor(Some(OWNER), true));
        let body = json!({
            "operation_id": format!("{op}-{session}"),
            "expected_text": row.text,
            "expected_content": row.content,
            "expected_schedule": row.schedule,
        });
        let body = Json(serde_json::from_value(body).unwrap());
        let path = UrlPath((session.to_owned(), row.id.clone()));
        Self::answer(routes::trash_session_draft(
            state, auth, headers, path, body,
        ))
        .await
    }

    async fn restore(&self, session: &str, document: &DraftDocument, op: &str) -> Answer {
        let (state, auth, headers) = request(&self.routes, &actor(Some(OWNER), true));
        let body = json!({
            "operation_id": format!("{op}-{session}"),
            "session_id": session,
            "expected_revision": document.revision,
            "expected_trashed_at_ms": document.trashed_at_ms,
        });
        let body = Json(serde_json::from_value(body).unwrap());
        let path = UrlPath(document.id.clone());
        Self::answer(routes::restore_to_session(state, auth, headers, path, body)).await
    }

    async fn undo(&self, session: &str, cmid: &str, text: &str) -> Answer {
        let (state, ..) = request(&self.routes, &actor(Some(OWNER), true));
        let body = serde_json::from_value(json!({"text": text, "content": []})).unwrap();
        let path = UrlPath((session.to_owned(), cmid.to_owned()));
        let response = routes::undo_copy(state, path, Json(body)).await;
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
        (
            status,
            serde_json::from_slice(&body.unwrap()).unwrap_or_default(),
        )
    }

    /// What of the session is in the Trash.
    async fn trash(&self, session: &str) -> Vec<DraftDocument> {
        let store = &self.actors.server.store;
        let mut all = store.draft_documents(OWNER).await.unwrap();
        all.retain(|draft| draft.source_session_id.as_deref() == Some(session));
        all.sort_by(|a, b| a.title.cmp(&b.title));
        all
    }

    /// Nothing is on its way, and nothing was sent.
    async fn at_rest(&self) {
        let open = self.actors.server.store.open_draft_transfers();
        assert_eq!(open.await.unwrap(), []);
        let actors = self.actors.source.actors().unwrap();
        assert_eq!(actors.open_transfers().unwrap(), []);
        let sent = |db: &crate::actor_ledger::Connection| {
            Ok(db.query_row("SELECT count(*) FROM effects", [], |row| row.get(0))?)
        };
        let sent: i64 = self.actors.host.ledger().read(sent).unwrap();
        assert_eq!(sent, 0);
    }
}

/// The same requests at random have the same answers and leave the same drafts.
#[tokio::test(flavor = "multi_thread")]
async fn both_kinds_of_sessions_answer_the_same_requests_the_same_way() {
    let dir = tempfile::tempdir().unwrap();
    let mut desk = Desk::start(dir.path()).await;
    let mut random = StdRng::seed_from_u64(11);
    let mut seen = HashMap::<(usize, u16), usize>::new();
    // A repeat of the last request that moved something.
    let mut last: [Option<(QueuedMessage, String)>; 2] = [None, None];
    let mut back: [Option<(DraftDocument, String)>; 2] = [None, None];
    for n in 0..220 {
        let op = format!("op-{n}");
        let drafts = BOTH.map(|session| desk.drafts(session));
        let at = random.gen_range(0..drafts[0].len().max(1));
        let trash = [desk.trash("s").await, desk.trash("a").await];
        let of = random.gen_range(0..trash[0].len().max(1));
        let (what, off) = (random.gen_range(0..14), random.gen_bool(0.15));
        let mut answers = Vec::new();
        for (side, session) in BOTH.into_iter().enumerate() {
            let row = drafts[side].get(at).cloned();
            let document = trash[side].get(of).cloned();
            answers.push(match (what, row, document) {
                (0..=2, ..) => {
                    let text = if n % 9 == 0 { "" } else { &op };
                    desk.add(session, &format!("c-{n}"), text).await;
                    None
                }
                (3, Some(row), _) => {
                    desk.edit(session, &row.id, &format!("edited {n}")).await;
                    None
                }
                (4, Some(row), _) if row.schedule.is_none() => {
                    desk.schedule(session, &row).await;
                    None
                }
                (5..=7, Some(mut row), _) => {
                    last[side] = Some((row.clone(), op.clone()));
                    if off {
                        row.text.push('!');
                    }
                    Some(desk.archive(session, &row, &op).await)
                }
                (8, ..) => match &last[side] {
                    Some((row, op)) => Some(desk.archive(session, row, op).await),
                    None => None,
                },
                (9..=10, _, Some(document)) => {
                    let mut document = document;
                    document.revision += i64::from(off);
                    let answer = desk.restore(session, &document, &op).await;
                    back[side] = Some((document, op.clone()));
                    Some(answer)
                }
                (11, ..) => match &back[side] {
                    Some((document, op)) => Some(desk.restore(session, document, op).await),
                    None => None,
                },
                (12..=13, Some(row), _) => {
                    let cmid = row.cmid.clone().unwrap();
                    let text = if off { "other" } else { &row.text };
                    Some(desk.undo(session, &cmid, text).await)
                }
                _ => None,
            });
        }
        let [hub, actor] = &answers[..] else {
            unreachable!()
        };
        let bare = |answer: &Option<Answer>| answer.clone().map(|(code, body)| (code, plain(body)));
        assert_eq!(bare(hub), bare(actor), "request {n}, {what}");
        if let Some((code, _)) = hub {
            *seen.entry((what, *code)).or_default() += 1;
        }
        let [hub, actor] = BOTH.map(|session| plain(json!(desk.drafts(session))));
        assert_eq!(hub, actor, "after {n}, {what}");
        let documents = [desk.trash("s").await, desk.trash("a").await];
        let [hub, actor] = documents.map(|documents| plain(json!(documents)));
        assert_eq!(hub, actor, "Trash after {n}, {what}");
    }
    for expected in [
        (5, 200),
        (5, 409),
        (8, 200),
        (9, 200),
        (9, 409),
        (11, 200),
        (12, 204),
        (12, 409),
    ] {
        assert!(
            seen.contains_key(&expected),
            "never seen: {expected:?} in {seen:?}"
        );
    }
    desk.at_rest().await;
    desk.stop().await;
}

/// Whatever fails, the draft is in one place, no answer says more than happened,
/// and the same request can be sent again.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_leaves_the_draft_in_one_place() {
    let dir = tempfile::tempdir().unwrap();
    let mut desk = Desk::start(dir.path()).await;
    // Where the library stops, how the ledger of the actor fails, and whether
    // the draft has moved all the same.
    let gone = [Fault::Before, Fault::Before, Fault::Gone];
    let cases: [(&'static str, &[Fault], bool); 6] = [
        ("after the library began", &[], false),
        ("after the session", &[], true),
        ("", &[Fault::Before, Fault::Before], false),
        ("", &[Fault::After], true),
        ("", &[Fault::After, Fault::After], true),
        ("", &gone, false),
    ];
    for (n, (point, faults, moves)) in cases.into_iter().enumerate() {
        let case = format!("{n}: {point} {faults:?}");
        let fail = |desk: &Desk| desk.actors.commands.faults.lock().extend(faults);
        let whole = |desk: &Desk| desk.actors.commands.faults.lock().clear();
        desk.add("a", &format!("c-{n}"), "text").await;
        let row = desk.drafts("a").remove(0);

        for restore in [false, true] {
            let document = desk.trash("a").await.pop();
            let ask = async || match &document {
                Some(document) if restore => desk.restore("a", document, &format!("b-{n}")).await,
                _ => desk.archive("a", &row, &format!("r-{n}")).await,
            };
            fail(&desk);
            let (status, body) = failing_at(point, ask()).await;
            whole(&desk);
            let ended = async {
                while desk.drafts("a").len() + desk.trash("a").await.len() != 1 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            let ended = tokio::time::timeout(Duration::from_secs(20), ended).await;
            ended.unwrap_or_else(|_| panic!("{case}, {restore}: the draft is lost or twice"));
            let here = usize::from(moves == restore);
            // An error says nothing about where the draft is.
            if status == 200 {
                assert_eq!(
                    desk.drafts("a").len(),
                    usize::from(restore),
                    "{case}: {body}"
                );
            } else {
                assert_eq!(
                    desk.drafts("a").len(),
                    here,
                    "{case}, {restore}: {status} {body}"
                );
                assert!(status >= 409, "{case}: {status} {body}");
            }
            let (status, body) = ask().await;
            assert_eq!(status, 200, "{case}, {restore}: {body}");
            assert_eq!(desk.drafts("a").len(), usize::from(restore), "{case}");
            assert_eq!(desk.trash("a").await.len(), usize::from(!restore), "{case}");
            desk.at_rest().await;
        }

        // The copy goes, or it is there and the answer does not claim more.
        let row = desk.drafts("a").remove(0);
        fail(&desk);
        let (status, _) = desk.undo("a", row.cmid.as_ref().unwrap(), &row.text).await;
        whole(&desk);
        let left = desk.drafts("a").len();
        assert!(status == 204 || status >= 409, "{case}: {status}");
        assert!(status != 204 || left == 0, "{case}");
        assert!(status != 409 || left == 1, "{case}");
        if left == 1 {
            let (status, _) = desk.undo("a", row.cmid.as_ref().unwrap(), &row.text).await;
            assert_eq!(status, 204, "{case}");
        }
        desk.actors.settle().await;
        desk.at_rest().await;
    }
    desk.stop().await;
}

/// Two clients want the same draft. One gets it.
#[tokio::test(flavor = "multi_thread")]
async fn one_of_many_requests_moves_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let mut desk = Desk::start(dir.path()).await;
    for n in 0..5 {
        desk.add("a", &format!("c-{n}"), "text").await;
        let row = desk.drafts("a").remove(0);
        let ops = [0, 1, 2].map(|client| format!("r-{n}-{client}"));
        let requests = ops.iter().map(|op| desk.archive("a", &row, op));
        let undo = desk.undo("a", row.cmid.as_ref().unwrap(), "text");
        let (moved, undone) = tokio::join!(::futures::future::join_all(requests), undo);
        let done = moved.iter().filter(|(status, _)| *status == 200).count();
        let done = done + usize::from(undone.0 == 204);
        assert_eq!(done, 1, "{moved:?} {undone:?}");
        assert!(desk.drafts("a").is_empty());
        desk.at_rest().await;
    }
    desk.stop().await;
}
