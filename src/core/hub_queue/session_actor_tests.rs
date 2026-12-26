//! The session rules as one state against the Hub: the same random commands
//! must give the same queue, drafts, holds and dispatches. The Hub's entry
//! points are the ones the Controller calls.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::agent_model::WAKEUP_PREFIX;
use crate::core::OwnerNoticeWithdrawalOp;
use crate::matrix_session_rules::session as actor;
use crate::matrix_session_rules::{Rules, Status as RuleStatus, stop};
use crate::prompt_origin::{DeliveryOrigin, RequestCaller};
use crate::scheduler::TimersForTest;
use actor::{Command, Effect, Origin, Text};
use tokio::sync::mpsc;

mod changes;
mod unshown;

const S: &str = "s";
const RUNS: u64 = 5_000;
/// These differed once: the order of the owner's drafts before an automatic prompt, and
/// a restart that no longer alone keeps the session from going on.
const DIFFERED: [u64; 2] = [43_376, 208_889];
const STEPS: usize = 60;
const HOUR: i64 = 3_600_000;

/// A small generator, so that a failing run can be repeated by its seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap() % sides
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.roll(from.len())].clone())
    }
}

fn origin(from: &DeliveryOrigin) -> Origin {
    match from {
        DeliveryOrigin::Owner => Origin::Owner,
        DeliveryOrigin::Automation => Origin::Automation,
        DeliveryOrigin::Peer { from_session } => Origin::Peer {
            from_session: from_session.clone(),
        },
        controller => {
            let source = serde_json::to_value(controller).unwrap()["source"].clone();
            Origin::controller(source.as_str().unwrap())
        }
    }
}

/// The Hub names a prompt without a message ID when it leaves.
fn own_cmid(cmid: Option<&String>) -> Option<String> {
    cmid.filter(|cmid| !cmid.starts_with(hub_dispatch_origin::DISPATCH_CMID_PREFIX))
        .map(|cmid| timer(cmid))
}

/// The message ID of a fired draft carries the draft's ID, which differs.
fn timer(cmid: &str) -> String {
    let fired = cmid.starts_with(SCHED_PREFIX);
    (if fired { SCHED_PREFIX } else { cmid }).to_owned()
}

fn same_timer(restart: stop::Restart) -> stop::Restart {
    let cmid = timer(&restart.cmid);
    stop::Restart { cmid, ..restart }
}

fn sorted(of: impl Iterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut all: Vec<_> = of.collect();
    all.sort();
    all
}

type Row = (
    String,
    Option<String>,
    Option<Origin>,
    Option<Origin>,
    Option<(i64, bool)>,
    Option<Option<String>>,
);

fn hub_row(row: &QueuedMessage) -> Row {
    let schedule = row.schedule.as_ref();
    (
        row.text.clone(),
        own_cmid(row.cmid.as_ref()),
        row.origin.as_ref().map(origin),
        row.initiator.as_ref().map(origin),
        schedule.map(|it| (it.fire_at_ms, it.delivery == Delivery::Front)),
        row.explicit.as_ref().map(|held| held.command.clone()),
    )
}

fn item_row(item: &actor::Item, texts: &HashMap<String, String>) -> Row {
    let schedule = item.schedule.as_ref();
    (
        texts[&item.id].clone(),
        own_cmid(item.cmid.as_ref()),
        item.origin.clone(),
        item.by.clone(),
        schedule.map(|it| (it.at_ms, it.delivery == actor::Delivery::Front)),
        item.request.as_ref().map(|held| held.command.clone()),
    )
}

#[derive(Debug, PartialEq)]
struct Seen {
    status: RuleStatus,
    flight: flight::State,
    stop: stop::State,
    paused: bool,
    hold: Option<String>,
    queue: Vec<Row>,
    drafts: Vec<Row>,
    deferred: Vec<String>,
    steered: Vec<(String, String)>,
    editing: Option<String>,
    editing_epoch: u64,
    restart: Option<stop::Restart>,
    /// Only a restart ended the turn, and somebody asked to stop it.
    interrupted: (bool, bool),
    /// Only the retry for the execution Machine sends the head.
    awaits_target: bool,
    /// Its time, its text and whether a timer is armed for it.
    wakeup: Option<(i64, String, bool)>,
    unattended: u32,
}

struct Pair {
    hub: Hub,
    rx: mpsc::Receiver<DispatchReq>,
    /// The Hub's prompt on its way, whose guard ends with it.
    leaving: Option<DispatchReq>,
    state: actor::State,
    texts: HashMap<String, String>,
    /// Client message IDs that left and did not come back.
    known: HashSet<String>,
    /// The stored history cannot be read, on both sides.
    unread: bool,
    count: usize,
    now: i64,
    /// The actor hears of its worker from the Hub itself, not from the test.
    reports: Option<mpsc::UnboundedReceiver<ActorReport>>,
    timers: TimersForTest,
    /// The actor asked for a wake that has not come.
    armed: bool,
    /// What the Hub says of the Trash in every turn, if the session stays there.
    trash: Option<crate::matrix_session_rules::trash::State>,
    /// Matrix tells the session of finished work as well.
    notices: bool,
}

impl Pair {
    fn new(provider: &str) -> Self {
        let hub = Hub::new();
        let (tx, rx) = mpsc::channel(64);
        hub.set_dispatch_tx(tx);
        let timers = TimersForTest::new(hub.clone());
        let new = |provider: &str| {
            hub.create_local_session(
                S.to_owned(),
                provider.to_owned(),
                "/tmp".to_owned(),
                "t".to_owned(),
                SessionOrigin::Web,
                false,
            );
        };
        new(provider);
        hub.set_status(S, Status::Running, None);
        let identity = actor::Identity {
            counts_restarts: provider == "claude-code",
            timer_prefix: format!("{SCHED_PREFIX}{S}-"),
            ..actor::Identity::default()
        };
        let mut state = actor::State::new(identity, RuleStatus::Running);
        state.flight.clone_from(&Self::flight(&hub));
        Self {
            hub,
            rx,
            leaving: None,
            state,
            texts: HashMap::new(),
            known: HashSet::new(),
            unread: false,
            count: 0,
            now: now_ms(),
            reports: None,
            timers,
            armed: false,
            trash: None,
            notices: false,
        }
    }

    /// The same, but the Hub's own reports replace what the test would say about
    /// the worker, its turns and a stop.
    fn reported(provider: &str) -> Self {
        let mut pair = Self::new(provider);
        pair.hub.keep_rows_beside_actor();
        pair.reports = Some(pair.hub.listen_for_actors());
        pair.show();
        pair
    }

    /// What the actor committed. The Hub's own doings are not for the actor.
    fn show(&mut self) {
        if let Some(reports) = &mut self.reports {
            while reports.try_recv().is_ok() {}
            let view = ActorView {
                queue: vec![None; self.state.queue.len()],
                drafts: vec![None; self.state.drafts.len()],
                paused: self.state.paused,
                ..ActorView::default()
            };
            self.hub.show_actor(S, Some(view));
        }
    }

    /// The Hub has done something with the worker. `command` says what.
    fn heard(&mut self, command: Command) -> Option<String> {
        let Some(mut reports) = self.reports.take() else {
            return self.actor(command, None);
        };
        let mut sent = None;
        while let Ok(report) = reports.try_recv() {
            assert_eq!(report.session, S);
            let left = self.actor(report.rule, None);
            assert!(
                left.is_none() || sent.is_none(),
                "one change sent two prompts"
            );
            sent = sent.or(left);
        }
        self.reports = Some(reports);
        sent
    }

    fn flight(hub: &Hub) -> flight::State {
        let sessions = hub.inner.sessions.lock();
        let s = &sessions[S];
        flight::State {
            taken: s.in_flight,
            epoch: s.in_flight_epoch,
            pending: s.dispatch_pending,
            ended: s.turn_completion_latched,
            turn: s.active_turn_id.clone(),
        }
    }

    fn fresh(&mut self, prefix: &str) -> String {
        self.count += 1;
        format!("{prefix}{}", self.count)
    }

    /// The Hub's ID of the item, found by its text, which is unique.
    fn hub_id(&self, id: &str) -> String {
        let sessions = self.hub.inner.sessions.lock();
        let (s, text) = (&sessions[S], &self.texts[id]);
        let mut rows = s.queue.iter().chain(&s.drafts);
        rows.find(|row| row.text == *text).unwrap().id.clone()
    }

    fn ids(items: &[actor::Item]) -> Vec<String> {
        items.iter().map(|item| item.id.clone()).collect()
    }

    /// Give the command to the actor. Returns the prompt it sends.
    fn actor(&mut self, command: Command, text: Option<&str>) -> Option<String> {
        let input = actor::Input {
            facts: actor::Facts {
                prompts_held: false,
                open: true,
                unread: self.unread,
                context: actor::Context::Open,
                known: self.known.iter().cloned().collect(),
            },
            command,
        };
        if let Some(trash) = &self.trash {
            self.state.trash = trash.clone();
        }
        let out = actor::Session::decide(&self.state, input, rule_now()).ok()?;
        self.state = out.state;
        let mut sent = None;
        for effect in out.effects {
            match effect {
                Effect::Put { id } => {
                    self.texts.insert(id, text.expect("a text").to_owned());
                }
                Effect::Send { id, cmid, .. } => {
                    assert!(sent.is_none(), "one command sent two prompts");
                    self.known.extend(cmid);
                    sent = Some(self.texts[&id].clone());
                }
                Effect::WakeUp { at_ms } => {
                    let held = self.state.wakeup.as_ref().map(|held| held.at_ms);
                    assert_eq!(held, Some(at_ms));
                    self.armed = true;
                }
                _ => {}
            }
        }
        sent
    }

    fn check(&mut self, sent: Option<String>, step: &str) {
        let left = self.rx.try_recv().ok();
        assert!(self.rx.try_recv().is_err(), "the Hub sent two prompts");
        assert_eq!(left.as_ref().map(|req| req.text.clone()), sent, "{step}");
        if left.is_some() {
            assert!(self.leaving.is_none(), "{step}: two prompts on their way");
            // As `begin_actor_prompt` does it for a prompt of the actor.
            let epoch = left.as_ref().map(|req| req.ownership.epoch());
            (self.hub).actor_takes_slot(
                S,
                epoch.unwrap(),
                epoch.filter(|_| self.reports.is_some()),
            );
            self.leaving = left;
        }
        // Maintenance ends the wait of an empty queue.
        if self.state.queue.is_empty() {
            self.hub.clear_idle_resource_wait(S);
        }
        let restart = self.hub.setting(&format!(
            "{}{S}",
            settings_keys::SESSION_AUTOMATIC_RESTART_PREFIX
        ));
        let hub = {
            let text = |s: &Session, id: &String| {
                let mut rows = s.queue.iter().chain(&s.drafts);
                rows.find(|row| row.id == *id).map(|row| row.text.clone())
            };
            let sessions = self.hub.inner.sessions.lock();
            let s = &sessions[S];
            Seen {
                status: rule_status(s.meta.status),
                flight: flight::State::default(),
                stop: s.exit_flags,
                paused: s.meta.paused,
                hold: s.delivery_hold.clone(),
                queue: s.queue.iter().map(hub_row).collect(),
                drafts: s.drafts.iter().map(hub_row).collect(),
                deferred: (s.deferred_scheduled_drafts.iter())
                    .filter_map(|id| text(s, id))
                    .collect(),
                steered: sorted(s.steer_reservations.iter().filter_map(|(operation, held)| {
                    Some((operation.clone(), text(s, &held.row_id)?))
                })),
                editing: s.editing.as_ref().and_then(|id| text(s, id)),
                editing_epoch: s.editing_epoch,
                restart: (restart.and_then(|value| serde_json::from_value(value).ok()))
                    .map(same_timer),
                interrupted: (self.hub.cut_off_by_restart(s), self.hub.is_stop_asked(S)),
                awaits_target: s.explicit.awaits_target(),
                wakeup: (s.committed_wakeup.clone())
                    .map(|(_, at_ms, prompt)| (at_ms, prompt, false)),
                unattended: 0,
            }
        };
        let (armed, unattended) = self.timers.wakeup(S);
        let hub = Seen {
            flight: Self::flight(&self.hub),
            wakeup: hub.wakeup.map(|(at_ms, text, _)| (at_ms, text, armed)),
            unattended: unattended.unwrap_or(0),
            ..hub
        };
        let item = |item: &actor::Item| item_row(item, &self.texts);
        let s = &self.state;
        let listed = |id: &String| {
            let mut items = s.queue.iter().chain(&s.drafts);
            items.any(|item| item.id == *id)
        };
        let actor = Seen {
            status: s.status,
            flight: s.flight.clone(),
            stop: s.stop,
            paused: s.paused,
            hold: s.delivery_hold.clone(),
            queue: s.queue.iter().map(item).collect(),
            drafts: s.drafts.iter().map(item).collect(),
            deferred: s.deferred.iter().map(|id| self.texts[id].clone()).collect(),
            steered: sorted(
                (s.steered.iter())
                    .map(|held| (held.operation.clone(), self.texts[&held.id].clone())),
            ),
            editing: (s.editing.as_ref())
                .filter(|open| listed(&open.id))
                .map(|open| self.texts[&open.id].clone()),
            editing_epoch: s.editing_epoch,
            restart: s.restart.clone().map(same_timer),
            interrupted: (s.cut_off(), s.stop_asked),
            awaits_target: s.requests.awaits_target,
            wakeup: (s.wakeup.as_ref())
                .map(|held| (held.at_ms, self.texts[&held.id].clone(), self.armed)),
            unattended: s.unattended,
        };
        assert_eq!(hub, actor, "{step}: left is the Hub, right the actor");
    }

    fn wrap_up(
        &mut self,
        dice: &mut Dice,
        queued: Option<String>,
        draft: Option<String>,
        caller: &RequestCaller,
        by: Origin,
    ) -> Option<String> {
        let cmid = (dice.roll(2) == 0).then(|| self.fresh("wrap-"));
        let (id, cmid) = match (queued, draft) {
            // On its way to the Trash the Hub still moves the row to the front.
            // The actor refuses, and nothing leaves on either side.
            (Some(_), _) if self.trash.as_ref().is_some_and(|it| it.moving) => return None,
            (Some(id), _) if dice.roll(2) == 0 => {
                self.hub
                    .wrap_up_queued_row(S, &self.hub_id(&id), caller, None);
                (id, None)
            }
            (_, Some(id)) => {
                let row = self.hub_id(&id);
                self.hub
                    .activate_draft_wrap_up(S, &row, cmid.clone(), caller, None);
                (id, cmid)
            }
            _ => return None,
        };
        let token = None;
        let command = Command::WrapUp {
            id,
            cmid,
            by,
            token,
        };
        self.actor(command, None)
    }

    fn caller(dice: &mut Dice) -> (RequestCaller, Origin) {
        if dice.roll(4) == 0 {
            (RequestCaller::Automation, Origin::Automation)
        } else {
            (RequestCaller::Person, Origin::Owner)
        }
    }

    fn new_text(&mut self) -> (String, String, actor::New) {
        let (id, text) = (self.fresh("i"), self.fresh("text "));
        let new = actor::New {
            id: id.clone(),
            cmid: Some(format!("c-{id}")),
            kind: actor::Kind::Prompt,
            text: Text::Given,
        };
        (id, text, new)
    }

    /// One random step on both sides.
    fn step(&mut self, dice: &mut Dice) -> String {
        let choice = dice.roll(39);
        let (caller, by) = Self::caller(dice);
        let queued = dice.pick(&Self::ids(&self.state.queue));
        let draft = dice.pick(&Self::ids(&self.state.drafts));
        let name = format!("{choice} {caller:?} {queued:?} {draft:?}");
        let sent = match choice {
            0..=4 if self.notices && dice.roll(3) == 0 => {
                let (id, text, new) = self.new_text();
                let cmid = format!("call-notice:{id}");
                let new = actor::New {
                    cmid: Some(cmid.clone()),
                    kind: actor::Kind::Notice,
                    ..new
                };
                (self.hub).submit_automatic(S, text.clone(), cmid, "managed_call");
                let by = Origin::controller("managed_call");
                let command = Command::Submit {
                    new,
                    origin: Some(by.clone()),
                    by,
                    front: false,
                    managed: false,
                };
                self.actor(command, Some(&text))
            }
            0..=4 => {
                let (_, text, mut new) = self.new_text();
                match dice.roll(8) {
                    // A client repeats something it sent before.
                    0 => {
                        // The ID of a timer differs on both sides, and no
                        // client sends one.
                        let own = |id: &&String| {
                            !id.starts_with(SCHED_PREFIX) && !id.starts_with(WAKEUP_PREFIX)
                        };
                        let mut known: Vec<_> = self.known.iter().filter(own).cloned().collect();
                        known.sort();
                        new.cmid = dice.pick(&known).or(new.cmid);
                    }
                    1 => new.cmid = None,
                    _ => {}
                }
                let cmid = new.cmid.clone();
                self.hub.submit(S, text.clone(), vec![], cmid, &caller);
                let command = Command::Submit {
                    new,
                    origin: Some(by.clone()),
                    by,
                    front: false,
                    managed: false,
                };
                self.actor(command, Some(&text))
            }
            5 | 6 => self.edit_queued(choice == 5, queued, &caller, by),
            7 => self.reorder(dice),
            8 => {
                let Some(id) = queued else { return name };
                let command = (dice.roll(2) == 0).then(|| self.fresh("send-"));
                let row = self.hub_id(&id);
                self.hub
                    .request_send_queued_as(S, &row, &caller, command.as_deref());
                self.actor(Command::SendNow { id, by, command }, None)
            }
            9 => {
                let Some(id) = queued else { return name };
                self.hub.queued_to_draft(S, &self.hub_id(&id), &caller);
                self.actor(Command::QueuedToDraft { id, by }, None)
            }
            10 => {
                let (_, text, new) = self.new_text();
                self.hub
                    .add_draft(S, text.clone(), vec![], new.cmid.clone(), &caller);
                self.actor(Command::AddDraft { new, by }, Some(&text))
            }
            11 | 12 => self.schedule(dice, draft, &caller, by),
            13 => self.due(draft),
            14 => {
                let Some(id) = draft else { return name };
                let front = dice.roll(2) == 0;
                let row = self.hub_id(&id);
                self.hub
                    .activate_draft_with_front(S, &row, None, front, &caller);
                let cmid = None;
                self.actor(
                    Command::SendDraft {
                        id,
                        cmid,
                        front,
                        by,
                    },
                    None,
                )
            }
            15 => self.edit_draft(dice, draft, &caller, by),
            16 => {
                let id = if dice.roll(2) == 0 { queued } else { draft };
                let row = id.as_ref().map(|id| self.hub_id(id));
                self.hub.set_queue_editing(S, row);
                self.actor(Command::Edit { id, token: None }, None)
            }
            17 => {
                self.hub.set_queue_editing(S, None);
                let id = None;
                self.actor(Command::Edit { id, token: None }, None)
            }
            18 => {
                let on = dice.roll(3) == 0;
                self.hub.set_paused(S, on);
                self.actor(Command::Pause { on }, None)
            }
            19 | 20 => self.outcome(dice),
            21 => self.turn(dice),
            22 => self.status(dice),
            23 | 24 => self.steer(dice, queued, draft),
            25 => self.cancel(dice),
            26 => {
                // As `cancel_session_command`, and then the supervisor.
                if caller == RequestCaller::Person {
                    self.hub.lift_automatic_hold(S);
                }
                self.hub.note_stop_asked(S);
                self.heard(Command::AskStop { by })
            }
            // A person resumes a queue that may not even be paused.
            27 => {
                self.hub.end_stop(S);
                self.heard(Command::StopOver)
            }
            28 | 29 => self.maintain(),
            30 | 31 => self.first(dice, &caller, by),
            33 => self.wrap_up(dice, queued, draft, &caller, by),
            34 | 35 => self.arms(dice),
            36 => self.wakes(),
            37 => self.trash(dice),
            38 => self.human_turn(),
            _ => self.hold_or_clear(dice, &caller, by),
        };
        self.check(sent, &name);
        self.show();
        name
    }

    /// Before everything that waits, and `now` as `submit_command` does it.
    fn first(&mut self, dice: &mut Dice, caller: &RequestCaller, by: Origin) -> Option<String> {
        let (_, text, new) = self.new_text();
        if let Some(cmid) = new.cmid.clone().filter(|_| dice.roll(3) == 0) {
            // A message with links.
            self.hub
                .submit_context(S, text.clone(), vec![], cmid, caller);
            let command = Command::Submit {
                new,
                origin: Some(by.clone()),
                by,
                front: true,
                managed: false,
            };
            return self.actor(command, Some(&text));
        }
        let now = dice.roll(2) == 0;
        let (given, cmid) = (text.clone(), new.cmid.clone());
        let taken = (self.hub).force_submit_admission(S, given, vec![], cmid, now, caller);
        if now {
            let runs = matches!(self.state.status, RuleStatus::Busy | RuleStatus::Starting);
            if !(runs && taken == PromptAdmission::Accepted { interrupt: true }) {
                self.hub.drain_now(S, caller);
            }
        }
        let command = Command::SubmitFirst {
            new,
            origin: Some(by.clone()),
            by,
            now,
        };
        self.actor(command, Some(&text))
    }

    fn edit_queued(
        &mut self,
        rewrite: bool,
        queued: Option<String>,
        caller: &RequestCaller,
        by: Origin,
    ) -> Option<String> {
        let id = queued?;
        let row = self.hub_id(&id);
        if rewrite {
            let text = self.fresh("text ");
            self.hub.edit_queued(S, &row, text.clone(), vec![], caller);
            let given = Text::Given;
            return self.actor(
                Command::EditQueued {
                    id,
                    text: given,
                    by,
                },
                Some(&text),
            );
        }
        self.hub.remove_queued(S, &row);
        self.actor(Command::RemoveQueued { id }, None)
    }

    fn reorder(&mut self, dice: &mut Dice) -> Option<String> {
        let drafts = dice.roll(2) == 0;
        let items = if drafts {
            &self.state.drafts
        } else {
            &self.state.queue
        };
        let mut order = Self::ids(items);
        order.reverse();
        // An incomplete order loses nothing.
        order.truncate(1 + dice.roll(3));
        let rows: Vec<_> = order.iter().map(|id| self.hub_id(id)).collect();
        if drafts {
            self.hub.reorder_drafts(S, &rows);
            self.actor(Command::ReorderDrafts { order }, None)
        } else {
            self.hub.reorder_queue(S, &rows);
            self.actor(Command::ReorderQueue { order }, None)
        }
    }

    fn schedule(
        &mut self,
        dice: &mut Dice,
        draft: Option<String>,
        caller: &RequestCaller,
        by: Origin,
    ) -> Option<String> {
        let front = dice.roll(3) == 0;
        let at_ms = self.now + if dice.roll(3) == 0 { HOUR } else { -HOUR };
        let (_, text, mut new) = self.new_text();
        let row = draft.as_ref().map(|id| self.hub_id(id));
        let mut given = text.clone();
        if draft.is_some() {
            new.cmid = None;
            new.text = Text::Empty;
            given.clear();
        }
        let cmid = new.cmid.clone();
        let hub_delivery = if front {
            Delivery::Front
        } else {
            Delivery::default()
        };
        self.hub
            .schedule_draft(S, row, cmid, given, vec![], at_ms, hub_delivery, caller);
        let delivery = if front {
            actor::Delivery::Front
        } else {
            actor::Delivery::Queue
        };
        let command = Command::ScheduleDraft {
            id: draft,
            new,
            at_ms,
            delivery,
            by,
        };
        self.actor(command, Some(&text))
    }

    fn due(&mut self, draft: Option<String>) -> Option<String> {
        let id = draft?;
        let item = self.state.drafts.iter().find(|item| item.id == id)?;
        let at_ms = item.schedule.as_ref().map(|it| it.at_ms);
        let row = self.hub_id(&id);
        self.hub.fire_scheduled_draft_at(S, &row, at_ms);
        if self.is_closing() {
            return None;
        }
        if self.stays_in_trash() {
            return self.actor(Command::KeepMissed, None);
        }
        self.actor(Command::DraftDue { id, at_ms }, None)
    }

    /// The agent asks to be woken, for a time that may have passed.
    fn arms(&mut self, dice: &mut Dice) -> Option<String> {
        // There the Store refuses it for the Hub, and this Hub has no Store.
        if self.trash.as_ref().is_some_and(|it| it.trashed.is_some()) {
            return None;
        }
        let (id, text) = (self.fresh("w"), self.fresh("text "));
        let ahead = if dice.roll(3) == 0 { HOUR } else { -HOUR };
        // A time of its own, and so a message ID of its own.
        let at_ms = self.now + ahead + i64::try_from(self.count).unwrap();
        self.hub.schedule_wakeup_at(S, at_ms, text.clone());
        self.actor(
            Command::ArmWakeup {
                id,
                at_ms,
                asked: None,
            },
            Some(&text),
        )
    }

    fn wakes(&mut self) -> Option<String> {
        // The same timers must be armed.
        self.timers.wake(S);
        if !std::mem::take(&mut self.armed) {
            return None;
        }
        if self.is_closing() {
            return None;
        }
        if self.stays_in_trash() {
            return self.actor(Command::KeepMissed, None);
        }
        let held = self.state.wakeup.clone()?;
        if self.hub.wakes_itself(S) {
            let (id, at_ms) = (held.id, held.at_ms);
            return self.actor(Command::RetireWakeup { id, at_ms }, None);
        }
        let cmid = format!("{WAKEUP_PREFIX}{S}-{}", held.at_ms);
        let due = Command::WakeupDue {
            id: held.id,
            at_ms: held.at_ms,
            cmid,
        };
        self.actor(due, None)
    }

    /// The owner steers a message of its own into the turn.
    fn human_turn(&mut self) -> Option<String> {
        self.hub.notify_human_turn(S);
        let sent = self.actor(Command::LiftHold, None);
        assert!(sent.is_none());
        self.actor(Command::HumanTurn, None)
    }

    /// A timer comes again when that has ended.
    fn is_closing(&self) -> bool {
        self.trash.as_ref().is_some_and(|it| it.closing)
    }

    fn stays_in_trash(&self) -> bool {
        self.trash.as_ref().is_some_and(|it| it.trashed.is_some())
    }

    /// Into the Trash and out of it, or only almost.
    fn trash(&mut self, dice: &mut Dice) -> Option<String> {
        if self.trash.is_some() {
            return None;
        }
        use crate::matrix_session_rules::trash;
        let gate = {
            let sessions = self.hub.inner.sessions.lock();
            let gate = Hub::gate(&sessions[S]);
            // A history that cannot be read keeps nothing out of the Trash.
            queue::Gate {
                unread: false,
                ..gate
            }
        };
        let standing = trash::Standing {
            status: gate.status,
            changing: gate.changing(),
            orchestrated: false,
            system: false,
            in_flight: !gate.free,
            background: false,
        };
        let settle = |hub: &Hub, command| {
            let mut sessions = hub.inner.sessions.lock();
            sessions.get_mut(S).unwrap().settle_trash(command).is_ok()
        };
        let reserve = |operation: &str| Command::Reserve {
            operation: operation.to_owned(),
            changing: false,
            orchestrated: false,
            system: false,
            background: false,
        };
        let goes = settle(&self.hub, trash::Command::Reserve { standing });
        self.actor(reserve("trash"), None);
        assert_eq!(self.state.trash.moving, goes);
        if !goes {
            return None;
        }
        // One that comes due now is not lost.
        let due = |held: &actor::Wakeup| held.at_ms <= self.now;
        if self.state.wakeup.as_ref().is_some_and(due) && dice.roll(2) == 0 {
            assert!(self.wakes().is_none());
        }
        let release = |operation: &str, to| Command::Release {
            operation: operation.to_owned(),
            to,
        };
        if dice.roll(2) == 0 {
            self.hub.give_up_trash(&[S.to_owned()]);
            return self.actor(release("trash", actor::Release::GiveUp), None);
        }
        let (at_ms, with) = (self.now, None);
        let commit = trash::Command::Commit {
            at_ms,
            with: with.clone(),
        };
        assert!(settle(&self.hub, commit));
        self.actor(
            release("trash", actor::Release::Trash { at_ms, with }),
            None,
        );
        // Nothing is armed there.
        let armed = (self.state.wakeup.clone(), self.armed);
        let (id, text) = (self.fresh("w"), self.fresh("text "));
        self.actor(
            Command::ArmWakeup {
                id,
                at_ms,
                asked: None,
            },
            Some(&text),
        );
        assert_eq!((self.state.wakeup.clone(), self.armed), armed);
        assert!(settle(&self.hub, trash::Command::Restore));
        let timers = {
            let mut sessions = self.hub.inner.sessions.lock();
            self.hub.settle_restored(sessions.get_mut(S).unwrap())
        };
        self.hub.settle_timers(S, timers);
        self.actor(reserve("restore"), None);
        self.actor(release("restore", actor::Release::Restore), None)
    }

    fn edit_draft(
        &mut self,
        dice: &mut Dice,
        draft: Option<String>,
        caller: &RequestCaller,
        by: Origin,
    ) -> Option<String> {
        let id = draft?;
        let row = self.hub_id(&id);
        match dice.roll(4) {
            0 => {
                self.hub.remove_draft(S, &row);
                self.actor(Command::RemoveDraft { id }, None)
            }
            1 => {
                self.hub.unschedule_draft(S, &row);
                self.actor(Command::UnscheduleDraft { id }, None)
            }
            _ => {
                let text = self.fresh("text ");
                self.hub.edit_draft(S, &row, text.clone(), vec![], caller);
                let given = Text::Given;
                self.actor(
                    Command::EditDraft {
                        id,
                        text: given,
                        by,
                    },
                    Some(&text),
                )
            }
        }
    }

    /// The worker has the prompt. If the agent shows it, both sides hear so here: the
    /// Hub by the echo, and the actor before or after it hears that the prompt arrived.
    fn arrives(&mut self, req: DispatchReq, shows: bool) -> Option<String> {
        let sent = self.state.sent.as_ref().map(|sent| &sent.item);
        let named = sent.map(|item| item.cmid.clone().unwrap_or_else(|| item.id.clone()));
        let shown = named.filter(|_| shows).map(|cmid| {
            let update = serde_json::json!({"sessionUpdate": "user_message_chunk",
                "content": {"type": "text", "text": req.text}});
            (self.hub).push_tagged(S, Event::Update { update }, req.cmid.clone());
            Command::Shown { cmid, origin: None }
        });
        let epoch = req.ownership.epoch();
        drop(req);
        // As `finish_dispatch_outcome`.
        self.hub.clear_resource_wait_unless_held(S);
        let arrived = Command::Delivered {
            epoch,
            from_seq: None,
        };
        // The contract (`Command::Shown`): "While the prompt still leaves this only says
        // that it arrived, so it is said again after that." Before the arrival the echo can
        // be that of an earlier attempt, so the actor keeps the text. `Hub::repeat_echo`
        // says it again, and so does this. What both sides are compared by is unchanged;
        // `unshown` has the case without the second word.
        let early = shown.clone().filter(|_| self.count % 2 == 0);
        let said = [early, Some(arrived), shown].into_iter().flatten();
        let left: Vec<_> = said
            .filter_map(|command| self.actor(command, None))
            .collect();
        assert!(left.len() < 2, "one prompt that arrived sent two");
        left.into_iter().next()
    }

    /// The prompt on its way arrives, or comes back.
    fn outcome(&mut self, dice: &mut Dice) -> Option<String> {
        let req = self.leaving.take()?;
        let epoch = req.ownership.epoch();
        // The Hub gives a returned prompt a new ID, so an open editor loses it.
        // The actor keeps the ID.
        let sent = self.state.sent.as_ref().map(|sent| sent.item.id.as_str());
        let open = self.state.editing.as_ref().map(|open| open.id.as_str());
        if (open.is_some() && open == sent) || dice.roll(3) > 0 {
            return self.arrives(req, true);
        }
        // By the actor's own ID: that of a fired draft differs from the Hub's.
        let returned = self.state.sent.as_ref();
        if let Some(cmid) = returned.and_then(|sent| sent.item.cmid.as_ref()) {
            self.known.remove(cmid);
        }
        // As `retain_failed_dispatch`: a reason that passes is kept as a wait,
        // and a lasting refusal ends the wait and the request.
        let passes = dice.roll(2) == 0;
        let reason = if dice.roll(2) == 0 {
            TARGET_WAIT_REASON
        } else {
            "waiting for memory"
        };
        let (text, cmid) = (req.text.clone(), req.cmid.clone());
        let (origin, by) = (req.origin.clone(), req.initiator.clone());
        if passes {
            let named = cmid.as_deref().filter(|_| !req.explicit);
            self.hub.wait_for_dispatch(S, reason, named);
            let explicit = req.explicit;
            (self.hub).requeue_dispatch(S, text, vec![], cmid, origin, by, explicit);
        } else {
            self.hub.requeue_prompt(S, text, vec![], cmid, origin, by);
            self.hub.clear_resource_wait_unless_held(S);
        }
        let returned = Command::Returned {
            epoch,
            keeps_request: req.explicit && passes,
            passes,
            reason: Some(reason.to_owned()),
        };
        self.actor(returned, None)
    }

    /// Maintenance finds the way free for a prompt that came back. The Hub
    /// needs a wait on record; the actor's own rules must know by themselves.
    fn maintain(&mut self) -> Option<String> {
        let awaits_target = self.state.requests.awaits_target;
        let back = self.state.queue.first()?.id.clone();
        let ready = matches!(
            self.state.status,
            RuleStatus::Running | RuleStatus::Exited | RuleStatus::Interrupted
        );
        if self.state.queue[0].request.is_some()
            || !(awaits_target || ready && self.state.returned_head().is_some())
        {
            return None;
        }
        // An interrupted session goes on only after a restart, or when its
        // execution Machine is back and nobody stopped it.
        let named = self.hub.returned_row_at_head(S);
        let stopped = self.state.status == RuleStatus::Interrupted
            && named.is_some()
            && self.hub.returned_dispatch_head(S).is_none()
            && (!awaits_target || self.hub.is_stop_asked(S));
        if !stopped && (awaits_target || named.is_some()) {
            self.hub.retry_connected_head(S, named.as_deref());
        }
        let retry = Command::Drain {
            by: queue::Drain::Retry,
            row: Some(back),
            revive: true,
        };
        self.actor(retry, None)
    }

    fn turn(&mut self, dice: &mut Dice) -> Option<String> {
        let turn = format!("turn-{}", dice.roll(2));
        if dice.roll(3) == 0 {
            self.hub.note_turn_started(S, &turn);
            return self.heard(Command::TurnStarted { turn });
        }
        let normal = dice.roll(2) == 0;
        self.hub.end_turn(S, Some(&turn), normal);
        let turn = Some(turn);
        self.heard(Command::TurnEnded { turn, normal })
    }

    fn status(&mut self, dice: &mut Dice) -> Option<String> {
        const RESTARTED: Option<&str> = Some(crate::core::RESTART_DETAIL);
        const STOPS: [(Status, Option<&str>, stop::Reason); 10] = [
            (Status::Running, None, stop::Reason::Other),
            (Status::Busy, None, stop::Reason::Other),
            (Status::Busy, None, stop::Reason::Other),
            (Status::Starting, None, stop::Reason::Other),
            (Status::Exited, Some("hibernated"), stop::Reason::Hibernated),
            (
                Status::Exited,
                Some(crate::acp_wrap_up::CLEAN_RECYCLE_EXIT_DETAIL),
                stop::Reason::CleanRecycle,
            ),
            (Status::Crashed, Some("boom"), stop::Reason::Other),
            (Status::Interrupted, None, stop::Reason::Other),
            (Status::Interrupted, RESTARTED, stop::Reason::Other),
            (Status::Interrupted, RESTARTED, stop::Reason::Other),
        ];
        let (status, detail, reason) = STOPS[dice.roll(STOPS.len())];
        self.hub.set_status(S, status, detail.map(str::to_owned));
        let to = rule_status(status);
        let changed = Command::StatusChanged {
            to,
            reason,
            by_restart: detail == RESTARTED,
        };
        self.heard(changed)
    }

    fn steer(
        &mut self,
        dice: &mut Dice,
        queued: Option<String>,
        draft: Option<String>,
    ) -> Option<String> {
        let operation = format!("steer-{}", dice.roll(3));
        let ends = dice.roll(4);
        if ends < 2 {
            let delivered = ends == 0;
            if delivered {
                self.hub.commit_steer_reservation(S, &operation);
            } else {
                self.hub.release_steer_reservation(S, &operation);
            }
            let ended = Command::Steered {
                operation,
                delivered,
            };
            return self.actor(ended, None);
        }
        let from_queue = dice.roll(2) == 0;
        let id = if from_queue { queued } else { draft }?;
        let source = SteerSource {
            kind: if from_queue {
                SteerSourceKind::Queued
            } else {
                SteerSourceKind::Draft
            },
            id: self.hub_id(&id),
        };
        let text = self.texts[&id].clone();
        // The Hub would take the new row and free the first one. No client gets
        // there: `send_native` refuses an ID that names another message.
        let used = |held: &actor::Steered| held.operation == operation && held.id != id;
        if !self.state.steered.iter().any(used) {
            let _ = (self.hub).reserve_steer_source(S, &operation, &source, &text, &[]);
        }
        let id = Some(id);
        self.actor(Command::Steer { id, operation }, None)
    }

    /// A client takes back a prompt that waits, or that is on its way.
    fn cancel(&mut self, dice: &mut Dice) -> Option<String> {
        let way = self.state.sent.as_ref().filter(|_| self.leaving.is_some());
        let mut cmids: Vec<_> = (self.state.queue.iter())
            .chain(way.map(|sent| &sent.item))
            .filter_map(|item| item.cmid.clone())
            // The ID of a timer differs on both sides.
            .filter(|cmid| !cmid.starts_with(SCHED_PREFIX))
            // No client sent a notice, so none cancels it.
            .filter(|cmid| !cmid.starts_with("call-notice:"))
            .collect();
        cmids.sort();
        let cmid = dice.pick(&cmids)?;
        // Intended: the Hub keeps the editor of a row that is cancelled, and so
        // holds the queue for nobody. The actor closes it with the row.
        let open = self.state.editing.as_ref().map(|open| open.id.as_str());
        let row = (self.state.queue.iter()).find(|item| item.cmid.as_ref() == Some(&cmid));
        let edited = |item: &&actor::Item| open == Some(&item.id);
        if row.is_some_and(|item| edited(&item) && !self.state.is_steered(&item.id)) {
            let mut sessions = self.hub.inner.sessions.lock();
            let s = sessions.get_mut(S).unwrap();
            (s.editing, s.editing_token) = (None, None);
        }
        let op = OwnerNoticeWithdrawalOp::CancelSubmitted { cmid: &cmid };
        let _ = self.hub.apply_or_preview_owner_notice_withdrawal(S, &op);
        self.actor(Command::CancelQueued { cmid }, None)
    }

    fn hold_or_clear(
        &mut self,
        dice: &mut Dice,
        caller: &RequestCaller,
        by: Origin,
    ) -> Option<String> {
        match dice.roll(8) {
            0 => {
                self.hub.clear_queue(S);
                self.actor(Command::ClearQueue, None)
            }
            1 => {
                self.hub.clear_drafts(S);
                self.actor(Command::ClearDrafts, None)
            }
            2 => {
                self.hub.activate_all_drafts(S, caller);
                self.actor(Command::SendAllDrafts { by }, None)
            }
            3 | 4 => {
                // The next command finds it so; the change itself sends nothing.
                self.unread = !self.unread;
                let mut sessions = self.hub.inner.sessions.lock();
                sessions.get_mut(S).unwrap().history_unavailable = self.unread;
                None
            }
            // The Hub's caller looks for the Trash before this.
            5 if self.trash.is_some() => None,
            5 => {
                let operation = "interrupt".to_owned();
                self.hub.publish_delivery_hold(S, Some(operation.clone()));
                self.actor(Command::HoldDelivery { operation }, None)
            }
            _ => {
                self.hub.publish_delivery_hold(S, None);
                let operation = "interrupt".to_owned();
                self.actor(
                    Command::ReleaseDelivery {
                        operation,
                        by_person: true,
                    },
                    None,
                )
            }
        }
    }
}

fn compare(new: impl Fn() -> Pair) {
    // Every seed that differs, so that one run shows them all.
    let mut differ = Vec::new();
    for seed in (1..=RUNS).chain(DIFFERED) {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut pair = new();
        for step in 0..STEPS {
            let done = std::panic::AssertUnwindSafe(|| pair.step(&mut dice));
            if std::panic::catch_unwind(done).is_err() {
                eprintln!("seed {seed}, step {step}");
                differ.push(seed);
                break;
            }
        }
    }
    assert!(differ.is_empty(), "these seeds differ: {differ:?}");
}

/// Near the limit of wakeups that no person saw.
#[test]
fn random_commands_stop_the_wakeups_as_in_the_hub() {
    let near = |provider: &str| {
        let mut pair = Pair::new(provider);
        let count = schedule::MAX_UNATTENDED - 2;
        pair.hub.returned_wakeup(S, None, count);
        pair.state.unattended = count;
        pair
    };
    compare(|| near("codex"));
    compare(|| near("claude-code"));
}

#[test]
fn random_commands_decide_the_same_as_in_the_hub() {
    compare(|| Pair::new("codex"));
}

#[test]
fn random_commands_hold_automatic_restarts_as_in_the_hub() {
    compare(|| Pair::new("claude-code"));
}

/// A notice to Claude that was refused has no slow retry. It leaves as in the Hub.
#[test]
fn random_commands_treat_notices_to_claude_as_in_the_hub() {
    let with_notices = |pair: Pair| Pair {
        notices: true,
        ..pair
    };
    compare(|| with_notices(Pair::new("claude-code")));
    compare(|| with_notices(Pair::reported("claude-code")));
}

/// What a session in the Trash, on its way there or to its deletion still does.
#[test]
fn random_commands_in_the_trash_do_the_same_as_in_the_hub() {
    use crate::matrix_session_rules::trash;
    let trashed = trash::Trashed {
        at_ms: 1,
        with: None,
    };
    let [mut moving, mut there, mut closing] = [(); 3].map(|()| trash::State::default());
    moving.moving = true;
    there.trashed = Some(trashed.clone());
    // A deletion begins in the Trash.
    (closing.trashed, closing.closing) = (Some(trashed), true);
    for (name, state) in [("moving", moving), ("there", there), ("closing", closing)] {
        eprintln!("{name}");
        compare(|| {
            let mut pair = Pair::new("codex");
            let mut dice = Dice(7);
            // Something is there already.
            for _ in 0..40 {
                pair.step(&mut dice);
            }
            {
                let mut sessions = pair.hub.inner.sessions.lock();
                let s = sessions.get_mut(S).unwrap();
                (s.trash_pending, s.meta.closing) = (state.moving, state.closing);
                s.meta.trashed_at_ms = state.trashed.as_ref().map(|it| it.at_ms);
            }
            pair.trash = Some(state.clone());
            pair
        });
    }
}

/// The Hub's reports alone keep the actor in step.
#[test]
fn an_actor_that_hears_of_its_worker_decides_the_same_as_the_hub() {
    compare(|| Pair::reported("codex"));
    compare(|| Pair::reported("claude-code"));
}
