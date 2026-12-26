//! Clients of a session whose queue an actor has, over the real command path,
//! the real Hub and a real ledger. No prompt leaves: the effects have no
//! handler, and the Hub's dispatcher is this test.
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use super::*;
use crate::{
    actor_runtime::{
        Turn,
        tests::{Backend, Executor, Host, open, request},
    },
    core::{DispatchReq, FanoutFrame, Hub, Outbound, SessionMark},
    matrix_session_rules::{
        Status as RuleStatus,
        session::{Identity, Session, Settings, State},
        snapshot, stop,
    },
    model::SessionMeta,
    server::{
        actor_commands::NOT_STORED,
        capability_exposure::test_support::Fixture,
        peer_notices::tests::{document_fixture, document_fixture_with_hub},
        session_actor::{
            Command, SessionActor,
            commands::{Commands, Fault},
            reports::Reports,
        },
    },
    session_rows::SessionTables,
    store::fixtures::leave_one_connection,
};

pub(in crate::server) const HUB: &str = "of-the-hub";
pub(in crate::server) const ACTOR: &str = "of-an-actor";
const SCOPE: &str = "owner/session";
const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const HOUR: i64 = 3_600_000;

pub(in crate::server) struct Desk {
    pub(in crate::server) fixture: Fixture,
    host: Arc<Host>,
    pub(in crate::server) commands: Arc<Commands<Backend, Executor>>,
    principal: ProductPrincipal,
    held: Held,
    pub(in crate::server) left: mpsc::Receiver<DispatchReq>,
    heard: broadcast::Receiver<Arc<FanoutFrame>>,
    ops: u64,
    _ledger: tempfile::TempDir,
    _taken: Box<dyn std::any::Any + Send>,
}

async fn ledger(path: &std::path::Path, hub: &Hub) -> Arc<Host> {
    let host = open(path).await.unwrap();
    let actor = SessionActor::new(host.cas().clone()).shown_in(hub.clone());
    let host = host.with_rust_actor(actor);
    host.ledger().install_core::<SessionTables>().unwrap();
    Arc::new(host)
}

fn state_of(host: &Host, session: &str) -> State {
    let state = host.actor_state(&format!("session:{session}"), SCOPE);
    let state = state.unwrap().unwrap().to_string();
    snapshot::decode::<Session>(state.as_bytes()).unwrap()
}

/// A session on a named account. The default account of a Provider is retired,
/// so nothing may leave there.
async fn add(fixture: &Fixture, id: &str, provider: &str, account: &str) -> SessionMeta {
    let hub = Hub::new();
    let mut meta =
        crate::server::capability_exposure::test_support::register(&hub, id, provider, false);
    meta.provider_account_id = account.to_owned().try_into().unwrap();
    if !meta.provider_account_id.is_default() {
        // Without them no worker of a named account is taken for its own.
        meta.provider_auth_generation = Some(1);
        meta.provider_behavior = Some(crate::provider_behavior::legacy_behavior(provider));
    }
    add_meta(fixture, meta).await
}

async fn add_meta(fixture: &Fixture, meta: SessionMeta) -> SessionMeta {
    let (id, state) = (meta.id.as_str(), &fixture.state);
    let store = state.store.as_ref().unwrap();
    store.insert_session(&meta).await.unwrap();
    assert!(state.hub.project_persisted_session(meta.clone()));
    state.hub.set_status(id, Status::Running, None);
    meta
}

fn begin(hub: &Hub, session: &str, provider: &str) -> Command {
    let title = hub.session_info(session).map(|info| info.meta.title);
    let preferences = hub.config_preferences(session);
    hub.mark_session(session, SessionMark::Moved);
    Command::Begin {
        identity: Identity {
            counts_restarts: provider == "claude-code",
            timer_prefix: format!("{}{session}-", crate::agent_model::SCHED_PREFIX),
            ..Identity::default()
        },
        status: RuleStatus::Running,
        settings: Settings { title, preferences },
    }
}

fn from_the_worker(rule: Rule) -> Command {
    Command::Decide {
        rule,
        open: true,
        unread: false,
        context: Context::Open,
        text: None,
        request: None,
        again: false,
    }
}

async fn tell(host: &Host, op: &str, command: &Command) {
    tell_to(host, ACTOR, op, command).await;
}

async fn tell_to(host: &Host, session: &str, op: &str, command: &Command) {
    let op = format!("session/{session}/test/{op}");
    let scope = format!("session:{session}");
    let turn = Turn {
        component: Some("session"),
        input: serde_json::to_value(command).unwrap(),
        ..request(host.ledger().epoch(), &scope, &op, 0)
    };
    host.turn_reply(&turn, None).await.unwrap();
}

impl Desk {
    /// Two sessions that run, one of each kind, on an account that lets them.
    pub(in crate::server) async fn new(provider: &str) -> Self {
        Self::on(ACCOUNT, provider).await.opened().await
    }

    async fn opened(self) -> Self {
        let accounts = &self.fixture.state.accounts;
        let meta = self.hub().session_info(ACTOR).unwrap().meta;
        provider_accounts::controls::start(accounts);
        let open = async {
            while provider_accounts::controls::parked_reason(accounts, &meta).is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        let limit = std::time::Duration::from_secs(30);
        tokio::time::timeout(limit, open)
            .await
            .expect("the account");
        self
    }

    pub(in crate::server) async fn on(account: &str, provider: &str) -> Self {
        Self::with(document_fixture().await, account, provider).await
    }

    async fn with(fixture: Fixture, account: &str, provider: &str) -> Self {
        for id in [HUB, ACTOR] {
            add(&fixture, id, provider, account).await;
        }
        Self::of(fixture, provider).await
    }

    /// With the two sessions that the Hub has already.
    async fn of(fixture: Fixture, provider: &str) -> Self {
        let owner =
            (fixture.state.hub.session_info(ACTOR)).and_then(|info| info.meta.owner_user_id);
        let hub = &fixture.state.hub;
        let (tx, left) = mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        let directory = tempfile::tempdir().unwrap();
        let host = ledger(directory.path(), hub).await;
        let commands = Commands::new(Arc::clone(&host), SCOPE.into(), hub.clone());
        let commands = Arc::new(commands);
        let source = &fixture.state.session_maintenance.commands;
        assert!(source.install(commands.clone()));
        let mut desk = Self {
            heard: hub.subscribe(),
            principal: ProductPrincipal {
                user_id: owner.unwrap(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            held: Held::new(),
            ops: 0,
            _ledger: directory,
            _taken: Box::new(()),
            fixture,
            host,
            commands,
            left,
        };
        let begin = begin(desk.hub(), ACTOR, provider);
        desk.tell(&begin).await;
        // No command may need a second connection while it holds the first one:
        // it would wait in vain when all of them are in use.
        let store = desk.fixture.state.store.clone().unwrap();
        desk._taken = Box::new(leave_one_connection(&store).await);
        desk
    }

    pub(in crate::server) fn hub(&self) -> &Hub {
        &self.fixture.state.hub
    }

    /// What the Controller tells the actor about its worker.
    async fn tell(&mut self, command: &Command) {
        self.ops += 1;
        tell(&self.host, &self.ops.to_string(), command).await;
    }

    async fn worker(&mut self, rule: Rule) {
        self.tell(&from_the_worker(rule)).await;
    }

    /// The agent shows the prompt that has this message ID. Only then its place is
    /// free at the end of its turn.
    async fn shows(&mut self, cmid: &str) {
        let (cmid, origin) = (cmid.to_owned(), None);
        self.worker(Rule::Shown { cmid, origin }).await;
    }

    /// What the actor hears of its worker by and by.
    pub(in crate::server) fn later(
        &self,
        rule: Rule,
        after: std::time::Duration,
    ) -> tokio::task::JoinHandle<()> {
        let host = Arc::clone(&self.host);
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            tell(&host, "later", &from_the_worker(rule)).await;
        })
    }

    /// An actor has this session too, which runs.
    pub(in crate::server) async fn move_in(&self, session: &str, provider: &str) {
        let begin = begin(self.hub(), session, provider);
        tell_to(&self.host, session, "begin", &begin).await;
    }

    /// The queue goes on if it can.
    pub(in crate::server) async fn drain(&mut self) {
        let by = crate::matrix_session_rules::queue::Drain::Automatic;
        let (row, revive) = (None, false);
        self.worker(Rule::Drain { by, row, revive }).await;
    }

    async fn ask_as(&mut self, session: &str, caller: &RequestCaller, command: &Value) -> bool {
        let mut command = command.clone();
        command["session_id"] = json!(session);
        crate::server::client_ws::handle_command(
            &self.fixture.state,
            &self.principal,
            caller,
            &command.to_string(),
            &mut self.held,
            None,
        )
        .await
    }

    pub(in crate::server) async fn ask(&mut self, session: &str, command: &Value) -> bool {
        self.ask_as(session, &RequestCaller::Person, command).await
    }

    /// What every client gets of the queue.
    pub(in crate::server) fn value(&self, session: &str) -> Value {
        match self.hub().queue_resync(session) {
            Some(Outbound::SyncPatch { value, .. }) => value,
            other => panic!("{session}: {other:?}"),
        }
    }

    /// The same without the IDs, which only the server makes.
    pub(in crate::server) fn seen(&self, session: &str) -> Value {
        let mut value = self.value(session);
        let editing = value["editing"].take();
        let mut at = Value::Null;
        for list in ["queue", "drafts"] {
            let rows = value[list].as_array_mut().unwrap();
            for (place, row) in rows.iter_mut().enumerate() {
                if list == "drafts" {
                    // One way of the Hub keeps who sent a prompt on the draft
                    // that it makes of it. Sending the draft replaces it.
                    row.as_object_mut().unwrap().remove("initiator");
                }
                let id = row["id"].take();
                if id == editing {
                    at = json!([list, place]);
                }
                if id.as_str().unwrap().starts_with(RECOVERY) {
                    row["id"] = json!(RECOVERY);
                }
            }
        }
        if at.is_null() {
            // The Hub can leave the token of an editor that is closed.
            value["editing_token"] = Value::Null;
        }
        value["editing"] = at;
        let info = self.hub().session_info(session).unwrap();
        value["paused"] = json!(info.meta.paused);
        value["count"] = json!(info.queue_count);
        value
    }

    fn waiting_cmids(&self) -> Vec<String> {
        let value = self.value(HUB);
        let lists = ["queue", "drafts"].into_iter();
        let rows = lists.flat_map(|list| value[list].as_array().unwrap().clone());
        rows.filter_map(|row| Some(row["cmid"].as_str()?.to_owned()))
            .collect()
    }

    /// Who wrote the queued row that this command changes. A change by somebody
    /// else differs: the actor makes them the author and drops the message ID.
    /// The way of the clients to the Hub's rows keeps the ID, and the author too
    /// unless somebody else than the owner edits. The name is "nobody" if
    /// somebody else than the author sent it.
    fn author(&self, command: &Value) -> Option<String> {
        let kind = command["type"].as_str().unwrap();
        if !matches!(kind, "edit_queued" | "queued_to_draft") {
            return None;
        }
        let value = self.value(HUB);
        let mut rows = value["queue"].as_array().unwrap().iter();
        let row = rows.find(|row| row["id"] == command["id"])?;
        if row["origin"] != row["initiator"] {
            return Some("nobody".to_owned());
        }
        Some(row["origin"]["kind"].as_str().unwrap().to_owned())
    }

    pub(in crate::server) fn ids(&self, session: &str, list: &str) -> Vec<String> {
        let value = self.value(session);
        let ids = value[list].as_array().unwrap().iter();
        ids.map(|row| row["id"].as_str().unwrap().to_owned())
            .collect()
    }

    pub(in crate::server) fn state(&self) -> State {
        state_of(&self.host, ACTOR)
    }

    /// The answers that name a client's message ID, since the last call.
    fn results(&mut self) -> Vec<(String, CommandOutcome, String)> {
        let mut results = Vec::new();
        while let Ok(frame) = self.heard.try_recv() {
            if let Outbound::CommandResult {
                cmid,
                outcome,
                message,
                ..
            } = frame.outbound()
            {
                results.push((cmid.clone(), *outcome, message.clone()));
            }
        }
        results
    }

    /// The message IDs that a client may forget now.
    fn confirmed(&mut self) -> Vec<String> {
        let mut all = Vec::new();
        while let Ok(frame) = self.heard.try_recv() {
            if let Outbound::SyncPatch {
                state, confirmed, ..
            } = frame.outbound()
                && *state == format!("queue:{ACTOR}")
            {
                all.extend(confirmed.iter().cloned());
            }
        }
        all
    }

    pub(in crate::server) fn fail(&self, faults: &[Fault]) {
        self.commands.faults.lock().extend(faults);
    }

    /// The sender of the message that holds the queue is gone, as an import says it.
    pub(in crate::server) fn never_resolved(&self) {
        let write = "UPDATE actors SET state=CAST(json_set(CAST(state AS TEXT),
             '$.state.state.unresolved', json('{}')) AS BLOB) WHERE actor=?";
        let actor = format!("session:{ACTOR}");
        let path = self._ledger.path().join("home.sqlite3");
        let db = crate::actor_ledger::Connection::open(path).unwrap();
        assert_eq!(db.execute(write, [&actor]).unwrap(), 1);
        assert!(state_of(&self.host, ACTOR).unresolved.is_some());
    }

    pub(in crate::server) fn scalar(&self, sql: &str) -> i64 {
        let read = |db: &crate::actor_ledger::Connection| Ok(db.query_row(sql, [], |r| r.get(0))?);
        self.host.ledger().read(read).unwrap()
    }
}

fn submit(cmid: &str) -> Value {
    json!({"type": "submit", "text": format!("text of {cmid}"), "cmid": cmid})
}

/// The prompts of the two sessions that are on their way.
#[derive(Default)]
struct Way {
    of_the_hub: Option<DispatchReq>,
    turns: u64,
    arrived: usize,
}

/// A small generator, so that a failing run can be repeated by its seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap() % sides
    }

    /// A place in a list, or one that is not there.
    fn place(&mut self, ids: &[String]) -> usize {
        self.roll(ids.len() + 1)
    }
}

const ONE_ROW: [(&str, &str); 9] = [
    ("remove_queued", "queue"),
    ("edit_queued", "queue"),
    ("request_send_queued", "queue"),
    ("force_push_queued", "queue"),
    ("queued_to_draft", "queue"),
    ("edit_draft", "drafts"),
    ("remove_draft", "drafts"),
    ("activate_draft", "drafts"),
    ("unschedule_draft", "drafts"),
];

/// One command of a client. None of its fields differs between the sessions,
/// except the rows that it names by their place.
fn command(dice: &mut Dice, desk: &Desk, step: usize) -> [Value; 2] {
    let fresh = format!("c{step}");
    let earlier = format!("c{}", dice.roll(step + 1));
    let named = |desk: &Desk, list: &str, place: usize, command: &Value| {
        [HUB, ACTOR].map(|session| {
            let mut command = command.clone();
            let ids = desk.ids(session, list);
            command["id"] = json!(ids.get(place).map_or("gone", |id| id));
            command
        })
    };
    let text = format!("text {step}");
    let one = match dice.roll(24) {
        0..=5 => {
            // One of a prompt that is gone is another matter: the actor still
            // knows that it was used.
            let used = desk.waiting_cmids();
            let again = dice.roll(6) == 0 && !used.is_empty();
            let cmid = if again {
                used[dice.roll(used.len())].clone()
            } else {
                fresh
            };
            let mut submit = json!({"type": "submit", "text": text, "cmid": cmid});
            match dice.roll(5) {
                0 => submit["front"] = json!(true),
                1 => submit["force"] = json!(true),
                2 => submit["content"] = json!([{"type": "text", "text": text}]),
                _ => {}
            }
            submit
        }
        choice @ 6..=16 => {
            let (kind, list) = ONE_ROW[(choice * 7 + dice.roll(9)) % ONE_ROW.len()];
            let place = dice.place(&desk.ids(HUB, list));
            let mut command = json!({"type": kind});
            if kind.starts_with("edit") {
                // One without any text removes the row.
                command["text"] = json!(if dice.roll(5) == 0 { "" } else { &text });
            }
            if !matches!(kind, "queued_to_draft" | "unschedule_draft") {
                command["cmid"] = json!(fresh);
            }
            if kind.ends_with("send_queued") || kind.starts_with("force") {
                command["issued_ms"] = json!(chrono::Utc::now().timestamp_millis());
            }
            return named(desk, list, place, &command);
        }
        17 => {
            let list = ["queue", "drafts"][dice.roll(2)];
            let first = dice.place(&desk.ids(HUB, list));
            return [HUB, ACTOR].map(|session| {
                let mut order = desk.ids(session, list);
                let by = first.min(order.len());
                order.rotate_left(by);
                let kind = if list == "queue" { list } else { "drafts" };
                json!({"type": format!("reorder_{kind}"), "order": order})
            });
        }
        18 => match dice.roll(3) {
            0 => json!({"type": "clear_queue"}),
            1 => json!({"type": "clear_drafts"}),
            _ => json!({"type": "activate_all_drafts"}),
        },
        19 => json!({"type": "add_draft", "text": text, "cmid": fresh}),
        20 => {
            let at = chrono::Utc::now().timestamp_millis() / HOUR * HOUR + 2 * HOUR;
            json!({"type": "schedule_draft", "text": text, "cmid": fresh, "fire_at_ms": at})
        }
        21 => json!({"type": "set_paused", "paused": dice.roll(2) == 0}),
        22 => {
            let list = ["queue", "drafts"][dice.roll(2)];
            let place = dice.place(&desk.ids(HUB, list));
            if dice.roll(3) == 0 || place == desk.ids(HUB, list).len() {
                json!({"type": "set_queue_editing", "id": null})
            } else {
                let command = json!({"type": "set_queue_editing", "token": "mine"});
                return named(desk, list, place, &command);
            }
        }
        _ => json!({"type": "cancel_submitted", "cmid": earlier}),
    };
    [one.clone(), one]
}

impl Desk {
    /// The same happens to both workers.
    pub(in crate::server) async fn both(
        &mut self,
        status: Status,
        detail: Option<&str>,
        reason: stop::Reason,
    ) {
        for id in [HUB, ACTOR] {
            (self.hub()).set_status(id, status, detail.map(str::to_owned));
        }
        let to = match status {
            Status::Busy => RuleStatus::Busy,
            Status::Running => RuleStatus::Running,
            Status::Crashed => RuleStatus::Crashed,
            _ => RuleStatus::Exited,
        };
        let changed = Rule::StatusChanged {
            to,
            reason,
            by_restart: false,
        };
        self.worker(changed).await;
    }

    /// The prompt on its way arrives, its turn ends, or the worker stops.
    async fn worker_step(&mut self, dice: &mut Dice, way: &mut Way) {
        let turn = format!("turn-{}", way.turns);
        if let Some(leaves) = way.of_the_hub.take() {
            way.arrived += 1;
            let epoch = self.state().sent.expect("both sent one").epoch;
            let shown = leaves.cmid.clone();
            drop(leaves);
            self.hub().clear_resource_wait_unless_held(HUB);
            self.worker(Rule::Delivered {
                epoch,
                from_seq: None,
            })
            .await;
            self.both(Status::Busy, None, stop::Reason::Other).await;
            self.hub().note_turn_started(HUB, &turn);
            self.worker(Rule::TurnStarted { turn }).await;
            if let Some(cmid) = shown {
                let update = json!({"sessionUpdate": "user_message_chunk",
                    "content": {"type": "text", "text": "shown"}});
                let event = crate::core::Event::Update { update };
                self.hub().push_tagged(HUB, event, Some(cmid.clone()));
                self.shows(&cmid).await;
            }
            return;
        }
        match dice.roll(5) {
            0 => (self.both(Status::Crashed, Some("boom"), stop::Reason::Other)).await,
            1 => {
                let detail = Some("hibernated");
                (self.both(Status::Exited, detail, stop::Reason::Hibernated)).await;
            }
            _ => {
                way.turns += 1;
                self.hub().end_turn(HUB, Some(&turn), true);
                let turn = Some(turn);
                let normal = true;
                self.worker(Rule::TurnEnded { turn, normal }).await;
                // The next one is on its way already.
                if self.state().sent.is_none() {
                    self.both(Status::Running, None, stop::Reason::Other).await;
                }
            }
        }
    }

    /// Both sessions look the same, and the same prompt left them.
    fn same(&mut self, way: &mut Way, step: &str) {
        while let Ok(leaves) = self.left.try_recv() {
            assert!(way.of_the_hub.replace(leaves).is_none(), "{step}: two left");
        }
        let (hub, actor) = (self.seen(HUB), self.seen(ACTOR));
        assert_eq!(hub, actor, "{step}: left is the Hub");
        let state = self.state();
        let leaving = state.sent.filter(|_| state.flight.pending.is_some());
        let text = leaving.map(|sent| {
            let read = |db: &_| {
                let cas = self.host.cas();
                crate::session_rows::item(db, cas, ACTOR, &sent.item.id)
            };
            let json = self.host.ledger().read(read).unwrap().unwrap();
            let text: Value = serde_json::from_str(&json).unwrap();
            text["text"].as_str().unwrap().to_owned()
        });
        let hubs = way.of_the_hub.as_ref().map(|leaves| leaves.text.clone());
        assert_eq!(hubs, text, "{step}: what left");
    }
}

#[tokio::test]
async fn random_commands_of_a_client_do_the_same_for_both_kinds_of_session() {
    for provider in ["codex", "claude-code"] {
        let mut arrived = 0;
        for seed in 1..=24_u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut desk = Desk::new(provider).await;
            let mut way = Way::default();
            for step in 0..60 {
                let name;
                if dice.roll(4) == 0 {
                    name = "the worker".to_owned();
                    desk.worker_step(&mut dice, &mut way).await;
                } else {
                    let [hubs, actors] = command(&mut dice, &desk, step);
                    let of_automation = match desk.author(&hubs) {
                        Some(author) if author == "nobody" => continue,
                        Some(author) => author == "automation",
                        None => dice.roll(5) == 0,
                    };
                    let caller = if of_automation {
                        RequestCaller::Automation
                    } else {
                        RequestCaller::Person
                    };
                    let before = desk.value(HUB);
                    name = format!("{actors} and {hubs} by {caller:?} after {before}");
                    let first = desk.ask_as(HUB, &caller, &hubs).await;
                    let second = desk.ask_as(ACTOR, &caller, &actors).await;
                    // No worker is there to stop. The Hub calls that a failure
                    // of the command, although the prompt is queued.
                    let forces = hubs["force"] == true || hubs["type"] == "force_push_queued";
                    let same = first == second || (forces && second);
                    assert!(same, "{provider}, seed {seed}, step {step}, {name}");
                }
                desk.same(
                    &mut way,
                    &format!("{provider}, seed {seed}, step {step}, {name}"),
                );
            }
            arrived += way.arrived;
            desk.host.shutdown().await.unwrap();
        }
        assert!(arrived > 72, "hardly anything was sent: {arrived}");
    }
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&to).unwrap();
            let mode = entry.metadata().unwrap().permissions();
            std::fs::set_permissions(&to, mode).unwrap();
            copy(&entry.path(), &to);
        } else if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

/// The rows are still there after a restart, with their texts, and an editor
/// whose client is gone lets the queue go on.
#[tokio::test]
async fn a_new_process_shows_the_same_rows() {
    let mut desk = Desk::new("codex").await;
    for cmid in ["a", "b", "c"] {
        assert!(desk.ask(ACTOR, &submit(cmid)).await);
    }
    let draft = json!({"type": "add_draft", "text": "later", "cmid": "d",
        "content": [{"type": "text", "text": "later"}]});
    assert!(desk.ask(ACTOR, &draft).await);
    let before = desk.value(ACTOR);
    assert_eq!(before["queue"][0]["text"], "text of b");
    assert_eq!(before["drafts"][0]["content"], draft["content"]);
    let edited = desk.ids(ACTOR, "queue")[0].clone();
    let edit = json!({"type": "set_queue_editing", "id": edited, "token": "t"});
    assert!(desk.ask(ACTOR, &edit).await);
    desk.host.shutdown().await.unwrap();

    let next = document_fixture_with_hub(Hub::new()).await;
    next.add(ACTOR, "codex", false).await;
    let hub = &next.state.hub;
    hub.mark_session(ACTOR, SessionMark::Moved);
    let (tx, _left) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    // The old process may still have its files open.
    let directory = tempfile::tempdir().unwrap();
    copy(desk._ledger.path(), directory.path());
    let host = open(directory.path()).await.unwrap();
    let actor = SessionActor::new(host.cas().clone()).shown_in(hub.clone());
    let host = Arc::new(host.with_rust_actor(actor));
    host.ledger().install_core::<SessionTables>().unwrap();
    let reports = Reports::new(Arc::clone(&host), SCOPE.into(), hub.clone());
    hub.show_actor(ACTOR, None);
    // Nobody may take rows that nobody has read for no rows.
    assert!(hub.queue_resync(ACTOR).is_none());
    assert!(!hub.has_actor_rows(ACTOR));
    reports.show_all().unwrap();
    let Some(Outbound::SyncPatch { value, .. }) = hub.queue_resync(ACTOR) else {
        panic!("no rows");
    };
    assert_eq!(value["queue"], before["queue"]);
    assert_eq!(value["drafts"], before["drafts"]);
    assert_eq!(value["editing"], json!(edited));
    assert_eq!(hub.editing_id(ACTOR), Some(edited));

    let (stop, stopped) = tokio::sync::watch::channel(false);
    let run = tokio::spawn(reports.run(stopped));
    for _ in 0..200 {
        if state_of(&host, ACTOR).editing.is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(state_of(&host, ACTOR).editing.is_none());
    assert_eq!(hub.editing_id(ACTOR), None);
    stop.send_replace(true);
    run.await.unwrap();
    host.shutdown().await.unwrap();
}

/// A client that did not hear the answer gives the same command again, and by
/// then the Controller sees other facts.
#[tokio::test]
async fn a_repeated_command_has_one_effect() {
    let mut desk = Desk::new("claude-code").await;
    assert!(desk.ask(ACTOR, &submit("first")).await);
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    let pause = json!({"type": "set_paused", "paused": true});
    assert!(desk.ask(ACTOR, &pause).await);
    assert!(desk.ask(ACTOR, &submit("second")).await);
    let draft = json!({"type": "add_draft", "text": "d", "cmid": "draft"});
    assert!(desk.ask(ACTOR, &draft).await);
    let before = desk.value(ACTOR);
    desk.confirmed();

    // On its way it may still come back: no word yet.
    assert!(desk.ask(ACTOR, &submit("first")).await);
    assert!(!desk.confirmed().contains(&"first".to_owned()));
    let (tx, _gone) = mpsc::channel(1);
    desk.hub().set_dispatch_tx(tx);
    for command in [submit("second"), draft] {
        assert!(desk.ask(ACTOR, &command).await);
        let cmid = command["cmid"].as_str().unwrap().to_owned();
        assert!(desk.confirmed().contains(&cmid), "{cmid}");
    }
    assert_eq!(desk.value(ACTOR), before);

    // An edit that is repeated late does not undo the one after it.
    let id = desk.ids(ACTOR, "queue")[0].clone();
    let edit = |cmid: &str| json!({"type": "edit_queued", "id": id, "text": cmid, "cmid": cmid});
    for cmid in ["one", "two", "one"] {
        assert!(desk.ask(ACTOR, &edit(cmid)).await);
    }
    assert_eq!(desk.value(ACTOR)["queue"][0]["text"], "two");
    desk.results();

    // One Send now, asked for twice while another prompt is on its way.
    let id = desk.ids(ACTOR, "queue")[0].clone();
    let send = json!({"type": "request_send_queued", "id": id, "cmid": "now",
        "issued_ms": chrono::Utc::now().timestamp_millis()});
    assert!(desk.ask(ACTOR, &send).await);
    assert!(desk.results().is_empty());
    let waits = desk.value(ACTOR);
    assert!(desk.ask(ACTOR, &send).await);
    let expected = (
        "now".to_owned(),
        CommandOutcome::Rejected,
        SEND_NOW_HANDLED_REPLY.to_owned(),
    );
    assert_eq!(desk.results(), [expected]);
    assert_eq!(desk.value(ACTOR), waits);
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    desk.host.shutdown().await.unwrap();
}

/// The prompt was shown, as `cmid` in the Hub, and then the session failed.
async fn fails_after(desk: &mut Desk, cmid: &str) {
    let sent = desk.state().sent.unwrap();
    let (epoch, from_seq) = (sent.epoch, None);
    desk.worker(Rule::Delivered { epoch, from_seq }).await;
    desk.shows(&sent.item.cmid.unwrap()).await;
    let update = json!({"sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": "wake"}});
    let event = crate::core::Event::Update { update };
    let hub = desk.hub().clone();
    hub.push_tagged(ACTOR, event, Some(cmid.into()));
    for (shown, to) in [
        (Status::Starting, RuleStatus::Starting),
        (Status::Crashed, RuleStatus::Crashed),
    ] {
        hub.set_status(ACTOR, shown, None);
        let reason = crate::matrix_session_rules::stop::Reason::Other;
        let by_restart = false;
        desk.worker(Rule::StatusChanged {
            to,
            reason,
            by_restart,
        })
        .await;
    }
}

/// The one start is used then, so its retry stays out whatever was shown last.
#[tokio::test]
async fn a_program_retries_an_automatic_prompt_of_an_actor_once() {
    let mut desk = Desk::new("claude-code").await;
    let (program, retry) = (RequestCaller::Automation, json!({"type": "retry_turn"}));
    assert!(desk.ask(ACTOR, &submit("a")).await);
    let wakeup = format!("{}1", crate::agent_model::WAKEUP_PREFIX);
    fails_after(&mut desk, &wakeup).await;
    assert!(desk.ask_as(ACTOR, &program, &retry).await);
    let state = desk.state();
    let sent = state.sent.unwrap().item.cmid.unwrap();
    assert_eq!(state.restart.unwrap().cmid, sent);

    for shown in [sent.as_str(), "of the program"] {
        if desk.state().sent.is_some() {
            fails_after(&mut desk, shown).await;
        } else {
            let update = json!({"sessionUpdate": "user_message_chunk",
                "content": {"type": "text", "text": "mine"}});
            let event = crate::core::Event::Update { update };
            (desk.hub()).push_tagged(ACTOR, event, Some(shown.into()));
        }
        let before = desk.state();
        desk.ask_as(ACTOR, &program, &retry).await;
        assert_eq!(desk.state(), before, "{shown}");
        assert!(desk.ids(ACTOR, "queue").is_empty());
        assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 2);
    }
    desk.host.shutdown().await.unwrap();
}

/// The account takes no prompt now. The dispatcher gives the prompt back, and it
/// waits first in the queue with the request of the person.
#[tokio::test]
async fn a_send_now_for_a_held_account_waits_with_its_request() {
    let mut desk = Desk::on("default", "claude-code").await;
    let pause = json!({"type": "set_paused", "paused": true});
    assert!(desk.ask(ACTOR, &pause).await);
    for cmid in ["a", "b"] {
        assert!(desk.ask(ACTOR, &submit(cmid)).await);
    }
    let id = desk.ids(ACTOR, "queue")[1].clone();
    let send = json!({"type": "request_send_queued", "id": id, "cmid": "now",
        "issued_ms": chrono::Utc::now().timestamp_millis()});
    desk.results();
    let held = [(
        "now".to_owned(),
        CommandOutcome::Rejected,
        HELD_SEND_REPLY.to_owned(),
    )];
    assert!(desk.ask(ACTOR, &send).await);
    assert_eq!(desk.results(), held);
    let epoch = desk.state().sent.unwrap().epoch;
    let back = Rule::Returned {
        epoch,
        keeps_request: true,
        passes: true,
        reason: Some("the account is held".into()),
    };
    desk.worker(back).await;
    let waits = desk.value(ACTOR);
    assert_eq!(waits["queue"][0]["text"], "text of b");
    assert_eq!(waits["queue"][0]["explicit"]["command"], "now");
    assert_eq!(waits["queue"].as_array().unwrap().len(), 2);
    // The answer was lost: the client hears it again, and nothing leaves.
    assert!(desk.ask(ACTOR, &send).await);
    assert_eq!(desk.results(), held);
    assert_eq!(desk.value(ACTOR), waits);
    assert!(desk.state().sent.is_none());
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    desk.host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_clients_at_once_send_one_prompt_and_queue_each_other_once() {
    let desk = Desk::new("codex").await;
    let mut tasks = tokio::task::JoinSet::new();
    for client in 0..24 {
        let state = Arc::clone(&desk.fixture.state);
        let principal = desk.principal.clone();
        tasks.spawn(async move {
            // Each prompt comes over three sockets.
            let mut command = submit(&format!("c{}", client % 8));
            command["session_id"] = json!(ACTOR);
            crate::server::client_ws::handle_command(
                &state,
                &principal,
                &RequestCaller::Person,
                &command.to_string(),
                &mut Held::new(),
                None,
            )
            .await
        });
    }
    while let Some(accepted) = tasks.join_next().await {
        assert!(accepted.unwrap());
    }
    let state = desk.state();
    let mut all: Vec<_> = (state.queue.iter())
        .chain(state.sent.as_ref().map(|sent| &sent.item))
        .map(|item| item.cmid.clone().unwrap())
        .collect();
    all.sort();
    let expected: Vec<_> = (0..8).map(|client| format!("c{client}")).collect();
    assert_eq!(all, expected);
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    assert_eq!(desk.ids(ACTOR, "queue").len(), 7);
    desk.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_ledger_that_fails_queues_nothing_anywhere_and_the_client_hears_so() {
    let mut desk = Desk::new("claude-code").await;
    let pause = json!({"type": "set_paused", "paused": true});
    assert!(desk.ask(ACTOR, &pause).await);
    let before = desk.value(ACTOR);
    desk.results();

    // Certainly not stored.
    desk.fail(&[Fault::Before, Fault::Before]);
    assert!(!desk.ask(ACTOR, &submit("a")).await);
    let refused = (
        "a".to_owned(),
        CommandOutcome::Rejected,
        NOT_STORED.to_owned(),
    );
    assert_eq!(desk.results(), [refused]);
    assert_eq!(desk.value(ACTOR), before);

    // Nobody knows: no word about the message ID, so the client asks again.
    desk.fail(&[Fault::Before, Fault::Before, Fault::Gone]);
    assert!(!desk.ask(ACTOR, &submit("a")).await);
    assert_eq!(desk.results(), []);
    assert_eq!(desk.value(ACTOR), before);
    desk.commands.faults.lock().clear();

    // It is stored, and only the word of it was lost, once and then twice.
    for (cmid, faults) in [
        ("a", &[Fault::After][..]),
        ("b", &[Fault::After, Fault::After]),
        ("c", &[Fault::Before, Fault::After]),
    ] {
        desk.fail(faults);
        assert!(desk.ask(ACTOR, &submit(cmid)).await, "{cmid}");
        assert!(desk.results().is_empty());
    }
    let texts = desk.value(ACTOR)["queue"].as_array().unwrap().clone();
    let texts: Vec<_> = texts.iter().map(|row| row["text"].clone()).collect();
    assert_eq!(texts, ["text of a", "text of b", "text of c"]);
    assert!(desk.left.try_recv().is_err(), "the Hub sent it instead");
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 0);

    // An editor whose number was lost is taken again, so that it can end.
    let id = desk.ids(ACTOR, "queue")[0].clone();
    desk.fail(&[Fault::After]);
    let edit = json!({"type": "set_queue_editing", "id": id});
    assert!(desk.ask(ACTOR, &edit).await);
    let open = json!({"type": "set_queue_editing", "id": null});
    assert!(desk.ask(ACTOR, &open).await);
    assert!(desk.state().editing.is_none());
    desk.host.shutdown().await.unwrap();
}

/// What a client sees is what the ledger has, also when nobody told the Hub.
#[tokio::test]
async fn a_repeat_shows_the_rows_that_the_hub_did_not_hear_of() {
    let mut desk = Desk::new("codex").await;
    let pause = json!({"type": "set_paused", "paused": true});
    assert!(desk.ask(ACTOR, &pause).await);
    assert!(desk.ask(ACTOR, &submit("a")).await);
    let rows = desk.value(ACTOR);
    (desk.hub()).show_actor_rows(ACTOR, crate::core::ActorRows::default());
    assert_ne!(desk.value(ACTOR), rows);
    assert!(desk.ask(ACTOR, &submit("a")).await);
    assert_eq!(desk.value(ACTOR), rows);
    desk.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_prompt_waits_in_a_pause_until_somebody_sends_it() {
    for provider in ["codex", "claude-code"] {
        let mut desk = Desk::new(provider).await;
        let pause = |paused: bool| json!({"type": "set_paused", "paused": paused});
        assert!(desk.ask(ACTOR, &pause(true)).await);
        assert!(desk.hub().session_info(ACTOR).unwrap().meta.paused);
        assert!(desk.ask(ACTOR, &submit("a")).await);
        assert!(desk.ask(ACTOR, &submit("b")).await);
        let front = json!({"type": "submit", "text": "f", "cmid": "f", "front": true});
        assert!(desk.ask(ACTOR, &front).await);
        let state = desk.state();
        let cmids: Vec<_> = state.queue.iter().map(|item| item.cmid.clone()).collect();
        assert_eq!(cmids, ["f", "a", "b"].map(|cmid| Some(cmid.to_owned())));
        assert!(state.sent.is_none());
        // A force push passes the pause, alone.
        let id = desk.ids(ACTOR, "queue")[1].clone();
        let push = json!({"type": "force_push_queued", "id": id, "cmid": "p"});
        assert!(desk.ask(ACTOR, &push).await);
        let state = desk.state();
        assert_eq!(state.sent.unwrap().item.cmid.as_deref(), Some("a"));
        assert_eq!(state.queue.len(), 2);
        assert!(state.paused);
        assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
        desk.host.shutdown().await.unwrap();
    }
}

/// What an actor does not offer changes nothing, and the client hears why.
#[tokio::test]
async fn what_an_actor_does_not_offer_is_refused_with_a_reason() {
    let mut desk = Desk::new("codex").await;
    let pause = json!({"type": "set_paused", "paused": true});
    assert!(desk.ask(ACTOR, &pause).await);
    assert!(desk.ask(ACTOR, &submit("a")).await);
    let draft = json!({"type": "add_draft", "text": "d", "cmid": "draft"});
    assert!(desk.ask(ACTOR, &draft).await);
    assert!(desk.ask(HUB, &draft).await);
    let before = (desk.value(HUB), desk.value(ACTOR));
    let id = desk.ids(ACTOR, "drafts")[0].clone();
    desk.results();
    // Neither from an actor to the Hub nor back.
    let hubs = desk.ids(HUB, "drafts")[0].clone();
    for (from, to, id) in [(ACTOR, HUB, id), (HUB, ACTOR, hubs)] {
        let command = json!({"type": "move_draft", "id": id, "to_session": to});
        assert!(!desk.ask(from, &command).await);
    }
    assert_eq!((desk.value(HUB), desk.value(ACTOR)), before);
    desk.host.shutdown().await.unwrap();
}

/// A client saves a prompt that it could not deliver as a draft.
#[tokio::test]
async fn a_saved_prompt_is_not_kept_twice_and_leaves_only_as_a_new_one() {
    let mut desk = Desk::new("claude-code").await;
    let pause = json!({"type": "set_paused", "paused": true});
    assert!(desk.ask(ACTOR, &pause).await);
    assert!(desk.ask(ACTOR, &submit("here")).await);
    let saved = |cmid: &str| {
        json!({"type": "add_draft", "text": format!("text of {cmid}"),
            "cmid": format!("recovery-{cmid}")})
    };
    desk.confirmed();
    // The session has the prompt, so the client may forget both.
    assert!(desk.ask(ACTOR, &saved("here")).await);
    let confirmed = desk.confirmed();
    for cmid in ["here", "recovery-here"] {
        assert!(confirmed.contains(&cmid.to_owned()), "{confirmed:?}");
    }
    assert!(desk.ids(ACTOR, "drafts").is_empty());

    // From here on both kinds of sessions do the same.
    assert!(desk.ask(HUB, &pause).await);
    assert!(desk.ask(HUB, &submit("here")).await);
    for session in [HUB, ACTOR] {
        assert!(desk.ask(session, &saved("lost")).await);
        let id = desk.ids(session, "drafts")[0].clone();
        assert!(id.starts_with(RECOVERY), "{id}");
        // The prompt comes after all. It is the draft now.
        assert!(desk.ask(session, &submit("lost")).await);
        assert_eq!(desk.ids(session, "queue").len(), 1);
        desk.results();
        let send = |cmid: Value| json!({"type": "activate_draft", "id": id, "cmid": cmid});
        for no_new_id in [Value::Null, json!("recovery-lost")] {
            desk.ask(session, &send(no_new_id)).await;
            let rows = ["drafts", "queue"].map(|list| desk.ids(session, list).len());
            assert_eq!(rows, [1, 1], "{session}: {}", desk.value(session));
        }
        assert!(desk.ask(session, &send(json!("again"))).await);
        assert_eq!(desk.ids(session, "queue").len(), 2);
        assert!(desk.ids(session, "drafts").is_empty());
    }
    assert_eq!(desk.seen(HUB), desk.seen(ACTOR));
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 0);
    desk.host.shutdown().await.unwrap();
}

/// A session whose actor nobody can reach takes no prompt at all.
#[tokio::test]
async fn without_a_way_to_the_actor_nothing_is_queued() {
    let fixture = document_fixture().await;
    let meta = fixture.add(ACTOR, "codex", false).await;
    let hub = &fixture.state.hub;
    let (tx, mut left) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    hub.set_status(ACTOR, Status::Running, None);
    hub.show_actor(ACTOR, None);
    let admission = submit_prompt(&fixture.state, &RequestCaller::Person).await;
    assert_eq!(admission, Admission::NotStored);
    assert!(left.try_recv().is_err());
    assert!(meta.owner_user_id.is_some());
    assert!(
        hub.queue_resync(ACTOR).is_none(),
        "an empty queue is no answer"
    );
}

async fn submit_prompt(state: &Arc<AppState>, caller: &RequestCaller) -> Admission {
    let text = ("x".to_owned(), Vec::new());
    let cmid = Some("a".to_owned());
    super::submit(state, caller, ACTOR, text, cmid, Place::Back).await
}

#[path = "clear_tests.rs"]
mod clears;
#[path = "context_tests.rs"]
mod contexts;
#[path = "fork_tests.rs"]
pub(in crate::server) mod forks;
#[path = "held_prompt_tests.rs"]
mod held_prompts;
#[path = "intake_tests.rs"]
mod intake;
#[path = "maintenance_tests.rs"]
mod maintenance;
#[path = "moved_draft_tests.rs"]
mod moved_drafts;
#[path = "settings_tests.rs"]
mod settings;
#[path = "timer_tests.rs"]
mod timers;
#[path = "upgrade_tests.rs"]
mod upgrades;
#[path = "widget_tests.rs"]
mod widgets;
#[path = "wrap_up_tests.rs"]
mod wrap_ups;
