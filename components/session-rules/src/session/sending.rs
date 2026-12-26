//! How prompts leave and what becomes of them.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use super::super::{Rules, Status, flight, queue, request, restart, settled, stop};
use super::items::{CameBack, has_cmid, position};
use super::{
    Effect, Event, Item, Kind, New, Origin, PauseReason, Refusal, Sent, Stage, State, Turn,
};

type Done = Result<(), Refusal>;

/// A recovery draft as it was made, and what its prompt left under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Untouched {
    pub id: String,
    /// Message IDs that were certainly its own when it left.
    pub left_as: Vec<String>,
    /// The transcript did not have it before the draft was made. If it does now,
    /// the agent showed the prompt later.
    #[serde(default)]
    pub sought: bool,
}

/// What waits in the queue and a new prompt may pass.
#[derive(Clone, Copy)]
enum Passed {
    Nothing,
    /// What nobody asked for, while the session is restarted for it.
    Unasked,
    /// What is no person's, while the automatic prompts are held or wait behind a
    /// refused notice.
    Automatic,
}

impl Passed {
    fn has(self, item: &Item) -> bool {
        match self {
            Self::Nothing => false,
            Self::Unasked => item.kind.unasked() && item.cmid.is_some(),
            Self::Automatic => !item.is_persons(),
        }
    }
}

/// Whether an echo of `cmid` from `origin` is that of this item. It can have left
/// under the ID of the attempt, and then the item ID names it.
fn names(item: &Item, cmid: &str, origin: Option<&Origin>) -> bool {
    let its = origin.is_none_or(|by| item.origin.as_ref() == Some(by));
    item.id == cmid || item.cmid.as_deref() == Some(cmid) && its
}

impl State {
    /// What stands between the session and its next prompt. `unread` is
    /// [`super::Facts::unread`].
    #[must_use]
    pub fn gate(&self, unread: bool) -> queue::Gate {
        queue::Gate {
            status: self.status,
            // An unconfirmed prompt may still run, whatever the worker said.
            free: self.flight.free() && !self.unconfirmed() && !self.unshown(),
            trashed: self.trash.refuses_work() || self.trash.closing,
            delivery_hold: self.delivery_hold.is_some(),
            clearing: self.clear.is_some(),
            moving: self.moving,
            fork_staging: self.fork_staging,
            unread,
        }
    }

    #[must_use]
    pub fn unconfirmed(&self) -> bool {
        (self.sent.as_ref()).is_some_and(|sent| sent.stage == Stage::Unconfirmed)
    }

    /// Whether the last prompt arrived and its turn is over, but nobody has said yet
    /// whether the agent showed it. [`super::Command::Shown`] or
    /// [`super::Command::NoTrace`] lets the next one go.
    #[must_use]
    pub fn unshown(&self) -> bool {
        let over = |sent: &Sent| sent.stage == Stage::Delivered && sent.over;
        self.sent.as_ref().is_some_and(over)
    }

    /// The head, if it left before and came back.
    #[must_use]
    pub fn returned_head(&self) -> Option<&CameBack> {
        self.returned(self.queue.first()?)
    }

    /// How this item came back, if it left before.
    pub(super) fn returned(&self, item: &Item) -> Option<&CameBack> {
        let mut known = self.came_back.iter().chain(&self.still_refused);
        known.find(|back| back.id == item.id)
    }

    /// Whether only a restart ended the turn ([`restart::cut_off`]).
    #[must_use]
    pub fn cut_off(&self) -> bool {
        let by = self.interrupted.unwrap_or(restart::Interruption::Other);
        restart::cut_off(self.status, by, self.stop_asked)
    }

    /// Whether the head is an automatic prompt that came back, and more than a
    /// restart interrupted the session: only a person sends it. The return of
    /// its execution Machine outweighs that, but not a stop.
    #[must_use]
    pub fn waits_for_a_person(&self) -> bool {
        let head = self.queue.first();
        self.status == Status::Interrupted
            && !self.cut_off()
            && (self.stop_asked || !self.requests.awaits_target)
            && self.returned_head().is_some()
            && head.is_some_and(|head| head.request.is_none())
    }

    /// Whether the head is an automatic prompt that waits because the session
    /// failed again after an automatic restart ([`stop::Unasked::Held`]). What
    /// the owner asked for does not wait.
    #[must_use]
    pub fn holds_unasked_head(&self) -> bool {
        self.identity.counts_restarts
            && self.queue.first().is_some_and(|head| {
                let cmid = head.cmid.as_deref().filter(|_| head.kind.unasked());
                let unasked = |cmid| (self.stop).unasked(self.status, self.restart.as_ref(), cmid);
                let asked =
                    head.request.is_some() && head.by.as_ref().is_some_and(Origin::is_owner);
                !asked && cmid.map(unasked) == Some(stop::Unasked::Held)
            })
    }

    #[must_use]
    pub fn is_steered(&self, id: &str) -> bool {
        self.steered.iter().any(|held| held.id == id)
    }

    #[must_use]
    pub fn queue_facts(&self) -> queue::Queue {
        let head = self.queue.first();
        let editing = match self.editing.as_ref().map(|open| open.id.as_str()) {
            None => queue::Editing::Nothing,
            Some(id) if position(&self.drafts, id).is_some() => queue::Editing::Draft,
            Some(id) if head.is_some_and(|head| head.id == id) => queue::Editing::Head,
            Some(_) => queue::Editing::Row,
        };
        queue::Queue {
            paused: self.is_paused(),
            held: self.pause_reason.is_some(),
            empty: head.is_none(),
            editing,
            awaits_target: self.requests.awaits_target,
            head_requested: head.is_some_and(|head| head.request.is_some()),
        }
    }
}

impl Turn<'_> {
    pub(super) fn submit(
        &mut self,
        new: New,
        origin: Option<Origin>,
        by: Origin,
        front: bool,
        managed: bool,
    ) -> Done {
        if !managed && (self.s.identity.managed || self.s.identity.automated) {
            return Err(Refusal::Controlled);
        }
        // What the Controller itself sends is queued and waits for the restore.
        if !matches!(by, Origin::Controller { .. }) {
            self.refuse_trashed()?;
        }
        if let Some(cmid) = new.cmid.clone()
            && self.accepted(&cmid)
        {
            self.events.push(Event::Duplicate { cmid });
            return Ok(());
        }
        let owner = origin.as_ref().is_some_and(Origin::is_owner) && by.is_owner();
        let requested = !managed && !matches!(by, Origin::Controller { .. });
        self.put(&new.id);
        let item = Item {
            id: new.id,
            cmid: new.cmid,
            kind: new.kind,
            origin,
            by: Some(by.clone()),
            schedule: None,
            request: None,
        };
        let passes = self.passes_notices(owner);
        let first = front.then(|| (item.id.clone(), by.clone()));
        self.place(item, by, front, passes, requested);
        if let Some((id, by)) = first {
            // Others may wait although nothing holds this one.
            self.settle_requests();
            let automatic = queue::Drain::Automatic;
            self.drain(automatic, true, Some(&id), Some(&by), None);
        }
        if owner {
            self.owner_turn();
        }
        Ok(())
    }

    pub(super) fn submit_first(
        &mut self,
        new: New,
        origin: Option<Origin>,
        by: Origin,
        now: bool,
    ) -> Done {
        if self.s.identity.managed || self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        self.refuse_trashed()?;
        if let Some(cmid) = new.cmid.clone()
            && self.accepted(&cmid)
        {
            self.events.push(Event::Duplicate { cmid });
            return Ok(());
        }
        self.passes_pause(&by)?;
        // A program's retry of a prompt that nobody asked for is a start as well.
        if !by.is_owner() && !self.starts_unasked(new.kind, new.cmid.as_deref(), false) {
            return Err(Refusal::StartsFail);
        }
        let owner = origin.as_ref().is_some_and(Origin::is_owner) && by.is_owner();
        self.put(&new.id);
        let item = Item {
            id: new.id,
            cmid: new.cmid,
            kind: new.kind,
            origin,
            by: Some(by.clone()),
            schedule: None,
            request: None,
        };
        let admission = queue::Admission {
            wired: self.facts.open,
            front: true,
            forced: true,
        };
        let cmid = item.cmid.as_deref();
        let allowed = self.facts.context.allows(cmid);
        let queued = self.s.queue_for(by.is_owner());
        let gate = self.s.gate(self.facts.unread);
        let placed = queue::place(gate, queued, admission, || allowed);
        if placed == queue::Placement::Direct && !self.facts.holds(&item, Some(&by)) {
            if !by.is_owner() {
                self.starts_unasked(item.kind, item.cmid.as_deref(), true);
            }
            self.send(item, by, true);
        } else {
            let id = item.id.clone();
            self.s.queue.insert(0, item);
            self.settle_requests();
            let runs = matches!(self.s.status, Status::Busy | Status::Starting);
            if now && !(runs && allowed) {
                let requested = queue::Drain::Requested;
                self.drain(requested, true, Some(&id), Some(&by), None);
            }
        }
        if owner {
            self.owner_turn();
        }
        Ok(())
    }

    pub(super) fn accepted(&self, cmid: &str) -> bool {
        self.facts.knows(cmid)
            || has_cmid(&self.s.queue, cmid)
            || has_cmid(&self.s.drafts, cmid)
            || self.on_its_way(cmid)
    }

    pub(super) fn on_its_way(&self, cmid: &str) -> bool {
        let sent = self.s.sent.as_ref();
        sent.is_some_and(|sent| sent.item.cmid.as_deref() == Some(cmid))
    }

    /// An owner acted: automatic prompts may start a worker again.
    pub(super) fn owner_turn(&mut self) {
        self.lift_hold();
        self.s.unattended = 0;
        self.events.push(Event::OwnerTurn);
    }

    /// The count of starts begins again, an earlier stop is over, and the
    /// timers that waited are due.
    pub(super) fn lift_hold(&mut self) {
        self.s.stop_asked = false;
        if self.s.restart.take().is_some_and(|restart| restart.held) {
            self.wake_due();
        }
    }

    /// The timers that went off while nothing could leave are due again.
    pub(super) fn wake_due(&mut self) {
        let now = self.now.unix_ms();
        let due = self.s.drafts.iter().filter_map(|draft| {
            let at_ms = draft.schedule.as_ref()?.at_ms;
            let id = draft.id.clone();
            (at_ms <= now).then_some(Effect::Wake { id, at_ms })
        });
        self.effects.extend(due);
        self.wakeup_is_due_again();
    }

    /// Only a stop of something that runs, or was cut off, means anything.
    pub(super) fn ask_stop(&mut self, by: &Origin) {
        if by.is_owner() {
            self.lift_hold();
        }
        let works = [Status::Busy, Status::Starting, Status::Interrupted];
        self.s.stop_asked |= works.contains(&self.s.status);
    }

    pub(super) fn passes_notices(&self, owner: bool) -> bool {
        owner && self.s.restart.is_some()
    }

    /// Ask for a start that nobody asked for. One that `leaves` now is counted.
    pub(super) fn starts_unasked(&mut self, kind: Kind, cmid: Option<&str>, leaves: bool) -> bool {
        let Some(cmid) = cmid.filter(|_| kind.unasked() && self.s.identity.counts_restarts) else {
            return true;
        };
        let restart = self.s.restart.as_ref();
        match self.s.stop.unasked(self.s.status, restart, cmid) {
            stop::Unasked::Free => true,
            stop::Unasked::Counted => {
                if leaves {
                    self.s.restart = Some(stop::Restart {
                        cmid: cmid.to_owned(),
                        started: false,
                        held: false,
                    });
                }
                true
            }
            stop::Unasked::Held => {
                if let Some(start) = self.s.restart.as_mut().filter(|start| !start.held) {
                    start.held = true;
                    // From now on more than a restart keeps the session from going on.
                    if let Some(by) = &mut self.s.interrupted {
                        *by = restart::Interruption::Other;
                    }
                    self.events.push(Event::AutomaticPromptsWait);
                }
                false
            }
        }
    }

    fn placement(&self, cmid: Option<&str>, front: bool, passed: Passed) -> queue::Placement {
        let mut queued = self.s.queue_facts();
        queued.empty |= self.s.queue.iter().all(|item| passed.has(item));
        let admission = queue::Admission {
            wired: self.facts.open,
            front,
            forced: false,
        };
        let context = || self.facts.context.allows(cmid);
        queue::place(self.s.gate(self.facts.unread), queued, admission, context)
    }

    /// Whether `by`, who is not the owner, may not send this draft, a prompt
    /// that nobody asked for. After a failure it only takes the one start: in
    /// the queue a new message ID would hide what it is. One that may have been
    /// delivered is for a person then.
    pub(super) fn refuses_draft(
        &self,
        at: usize,
        cmid: Option<&str>,
        front: bool,
        by: &Origin,
    ) -> bool {
        let draft = &self.s.drafts[at];
        let recovery = draft.kind == Kind::Recovery;
        let own = draft.cmid.as_deref().filter(|_| {
            !by.is_owner() && self.s.identity.counts_restarts && (recovery || draft.kind.unasked())
        });
        let Some(own) = own else { return false };
        let restart = self.s.restart.as_ref();
        match self.s.stop.unasked(self.s.status, restart, own) {
            stop::Unasked::Free => false,
            stop::Unasked::Counted => {
                recovery
                    || self.facts.prompts_held
                    || self.placement(cmid, front, Passed::Nothing) != queue::Placement::Direct
            }
            stop::Unasked::Held => true,
        }
    }

    /// Whether `by`, who is not the owner, may not send the head now, a prompt
    /// that nobody asked for: after a failure it is the one start, or it stays.
    fn refuses_send_now(&self, by: &Origin) -> bool {
        let Some(head) = self.s.queue.first() else {
            return false;
        };
        let counts = !by.is_owner() && self.s.identity.counts_restarts && head.kind.unasked();
        let Some(cmid) = head.cmid.as_deref().filter(|_| counts) else {
            return false;
        };
        let restart = self.s.restart.as_ref();
        match self.s.stop.unasked(self.s.status, restart, cmid) {
            stop::Unasked::Free => false,
            stop::Unasked::Counted => !self.facts.open || !self.head_may_leave(),
            stop::Unasked::Held => true,
        }
    }

    fn head_may_leave(&self) -> bool {
        let Some(head) = self.s.queue.first() else {
            return false;
        };
        let (gate, facts) = (self.s.gate(self.facts.unread), self.s.queue_facts());
        let context = || self.facts.context.lets_go(head);
        let steered = || self.s.is_steered(&head.id);
        let asked = queue::Drain::Requested;
        queue::drain(gate, facts, asked, true, context, steered) == queue::Decision::Dispatch
    }

    /// Send a new item now, or queue it.
    pub(super) fn place(
        &mut self,
        item: Item,
        by: Origin,
        front: bool,
        passes: bool,
        requested: bool,
    ) {
        let waits = self.facts.prompts_held || self.s.refused_notice();
        let passed = match (passes, waits && item.is_persons()) {
            (_, true) => Passed::Automatic,
            (true, false) => Passed::Unasked,
            (false, false) => Passed::Nothing,
        };
        let mut placed = self.placement(item.cmid.as_deref(), front, passed);
        if placed == queue::Placement::Direct && self.facts.holds(&item, Some(&by)) {
            placed = queue::Placement::Back;
        }
        let leaves = placed == queue::Placement::Direct;
        if !by.is_owner() && !self.starts_unasked(item.kind, item.cmid.as_deref(), leaves) {
            placed = queue::Placement::Back;
        }
        match placed {
            queue::Placement::Direct => self.send(item, by, requested),
            queue::Placement::Front => self.s.queue.insert(0, item),
            queue::Placement::Back => {
                let queue = &mut self.s.queue;
                let at = if front {
                    0
                } else {
                    let asked = queue
                        .iter()
                        .rposition(|item| !(passes && Passed::Unasked.has(item)));
                    asked.map_or(0, |last| last + 1)
                };
                queue.insert(at, item);
            }
        }
    }

    /// The next one comes back, or leaves. The refusal of another notice stays with it.
    fn last_back(&mut self, next: Option<CameBack>) {
        let before = std::mem::replace(&mut self.s.came_back, next);
        (self.s.still_refused).extend(before.filter(|back| !back.passes));
    }

    pub(super) fn send(&mut self, item: Item, by: Origin, requested: bool) {
        self.last_back(None);
        self.fly(flight::Command::Dispatch);
        let epoch = self.s.flight.epoch;
        self.effects.push(Effect::Send {
            id: item.id.clone(),
            cmid: item.cmid.clone(),
            epoch,
            origin: item.origin.clone(),
            by,
        });
        self.s.sent = Some(Sent {
            item,
            epoch,
            stage: Stage::Leaving,
            requested,
            cancelled: false,
            over: false,
            shown: false,
        });
    }

    /// Returns whether the command applied, and whether the slot came free.
    fn fly(&mut self, command: flight::Command) -> Option<bool> {
        let decided = flight::Flight::decide(&self.s.flight, command, self.now).ok()?;
        self.s.flight = decided.state;
        Some(decided.events.contains(&flight::Event::Freed))
    }

    /// A turn ended, or something changed.
    pub(super) fn drain_automatic(&mut self) {
        self.drain(queue::Drain::Automatic, false, None, None, None);
    }

    /// Send the head if it may leave: the one named by `only`, for `person`.
    pub(super) fn drain(
        &mut self,
        by: queue::Drain,
        revive: bool,
        only: Option<&str>,
        asked: Option<&Origin>,
        command: Option<String>,
    ) {
        let person = asked.is_some_and(Origin::is_owner);
        let view = if person && by.requested() && !self.facts.prompts_held {
            // Whoever asks for the first one gets that one.
            Cow::Borrowed(&self.s)
        } else {
            self.s.leaving(self.facts.prompts_held)
        };
        let Some(head) = view.queue.first() else {
            return;
        };
        if !self.facts.open || only.is_some_and(|id| head.id != id) {
            return;
        }
        if view.head_is_unwanted() {
            return;
        }
        if view.stays(by, person) {
            return;
        }
        let revive = revive || (self.s.stop.may_revive() && self.s.status == Status::Exited);
        let context = || self.facts.context.lets_go(head);
        // An owner's withdrawal is one turn here, so only a steer holds a row.
        let steered = || view.is_steered(&head.id);
        // A repeated request is still the one of whoever asked.
        let by_owner = match asked {
            Some(asked) => asked.is_owner(),
            None => by.requested() && head.by.as_ref().is_some_and(Origin::is_owner),
        };
        let (gate, facts) = (view.gate(self.facts.unread), view.queue_for(by_owner));
        if queue::drain(gate, facts, by, revive, context, steered) != queue::Decision::Dispatch {
            return;
        }
        if self.facts.holds(head, asked.or(head.by.as_ref())) {
            return;
        }
        let (id, kind, cmid) = (head.id.clone(), head.kind, head.cmid.clone());
        if !by.requested() && !person && view.waits_for_a_person() {
            return;
        }
        if !by_owner && !self.starts_unasked(kind, cmid.as_deref(), true) {
            return;
        }
        let Some(at) = position(&self.s.queue, &id) else {
            return;
        };
        let mut item = self.s.queue.remove(at);
        let request = item.request.take();
        let requested = by.requested() || request.is_some();
        let command = request.and_then(|request| request.command).or(command);
        self.request(request::Command::Dispatched {
            cmid: item.id.clone(),
            command,
        });
        let trigger = asked.cloned().or_else(|| item.by.clone());
        item.by.clone_from(&trigger);
        let trigger = trigger.unwrap_or_else(|| Origin::controller("legacy_queue"));
        let owner = item.origin.as_ref().is_some_and(Origin::is_owner) && trigger.is_owner();
        self.send(item, trigger, requested);
        if owner {
            self.owner_turn();
        } else if person {
            self.lift_hold();
        }
    }

    pub(super) fn send_now(&mut self, id: &str, by: Origin, command: Option<String>) -> Done {
        if self.s.identity.managed {
            return Err(Refusal::Controlled);
        }
        self.passes_pause(&by)?;
        self.refuse(queue::Edit::Promote, Some(id))?;
        let at = position(&self.s.queue, id).ok_or(Refusal::Missing)?;
        let refused = self.s.is_refused_notice(&self.s.queue[at]);
        // Only a person may ask for a refused notice.
        if (self.facts.prompts_held || refused) && !by.is_owner() {
            return Err(Refusal::PromptsHeld);
        }
        let mut item = self.s.queue.remove(at);
        item.by = Some(by.clone());
        self.s.queue.insert(0, item);
        self.settle_requests();
        if self.refuses_send_now(&by) {
            return Err(Refusal::StartsFail);
        }
        let requested = queue::Drain::Requested;
        self.drain(requested, true, Some(id), Some(&by), command);
        Ok(())
    }

    fn request(&mut self, command: request::Command) -> Option<request::Request> {
        let decided = settled(request::Requests::decide(
            &self.s.requests,
            command,
            self.now,
        ));
        self.s.requests = decided.state;
        for effect in decided.effects {
            self.effects.push(match effect {
                request::Effect::End { command } => Effect::CommandEnded { command },
                request::Effect::Reopen { command } => Effect::CommandReopened { command },
            });
        }
        decided.events.into_iter().next().map(|event| match event {
            request::Event::Restored { request } => request,
        })
    }

    /// Only the head keeps a request. The rows and the receipts are one commit
    /// here, so the order of their writes does not matter.
    pub(super) fn settle_requests(&mut self) {
        // A prompt that came back with a request waits for it alone.
        if let Some(back) = &self.s.came_back
            && (self.s.queue.iter().skip(1))
                .chain(&self.s.drafts)
                .any(|item| item.id == back.id && item.request.is_some())
        {
            self.s.came_back = None;
        }
        let queue = &self.s.queue;
        self.s.still_refused.retain(|back| {
            let same = |item: &&Item| item.id == back.id && item.kind == Kind::Notice;
            queue
                .iter()
                .find(same)
                .is_some_and(|it| it.request.is_none())
        });
        let displaced = (self.s.queue.iter_mut().skip(1))
            .chain(&mut self.s.drafts)
            .filter_map(|item| item.request.take()?.command)
            .collect();
        let head = self.s.queue.first();
        let head = head.and_then(|head| head.request.as_ref()?.command.clone());
        self.request(request::Command::QueueChanged { displaced, head });
        self.request(request::Command::ReceiptsWritten);
    }

    /// A request passes a pause, so none may stay. A prompt on its way may have
    /// left before, and is not sent from here.
    pub(super) fn after_hold(&mut self) {
        self.s.paused = true;
        (self.s.pause_reason).get_or_insert(PauseReason::MayHaveBeenSent);
        if let Some(head) = self.s.queue.first_mut() {
            head.request = None;
        }
        self.settle_requests();
        if let Some(epoch) = self.s.sent.as_ref().map(|sent| sent.epoch) {
            // It is this one, so nothing refuses it.
            let _: Done = self.unconfirmed(epoch);
        }
    }

    fn sent(&mut self, epoch: u64) -> Result<&mut Sent, Refusal> {
        let sent = self.s.sent.as_mut().filter(|sent| sent.epoch == epoch);
        sent.ok_or(Refusal::NotCurrent)
    }

    pub(super) fn delivered(&mut self, epoch: u64) -> Done {
        // Late evidence counts as well: the prompt did arrive.
        let sent = self.sent(epoch)?;
        sent.stage = Stage::Delivered;
        sent.cancelled = false;
        let over = sent.over;
        self.fly(flight::Command::HandedOver { epoch });
        if !self.s.queue_facts().head_requested {
            self.awaits_target(false);
        }
        // The queue goes on by the next drain.
        if over && self.fly(flight::Command::Over { epoch }).is_some() {
            self.turn_is_over();
        }
        Ok(())
    }

    /// The turn that the prompt started is over. Until it is known that the
    /// prompt arrived, that is only remembered: the end may be that of an
    /// earlier turn.
    pub(super) fn over(&mut self, epoch: Option<u64>) -> Done {
        let sent = self.s.sent.as_mut();
        if let Some(sent) = sent.filter(|sent| sent.stage != Stage::Delivered) {
            if Some(sent.epoch) != epoch {
                return Err(Refusal::NotCurrent);
            }
            sent.over = true;
            return Ok(());
        }
        // One whose own turn is over says nothing about later work.
        if epoch.is_none() && self.s.sent.is_some() && !self.s.unshown() {
            return Err(Refusal::NotCurrent);
        }
        let epoch = epoch.unwrap_or(self.s.flight.epoch);
        let over = flight::Command::Over { epoch };
        self.fly(over).ok_or(Refusal::NotCurrent)?;
        self.turn_is_over();
        self.drain_automatic();
        Ok(())
    }

    pub(super) fn turn_observed(&mut self, turn: Option<String>) {
        self.fly(flight::Command::TurnObserved { turn });
    }

    pub(super) fn worker_holds_prompt(&mut self) {
        self.fly(flight::Command::WorkerHoldsPrompt);
    }

    /// The prompt leaves now or is refused. Nothing that waits is overtaken,
    /// and neither a pause nor a stop is overruled.
    pub(super) fn supervise(&mut self, new: New, by: Origin, pair: bool) -> Done {
        if self.s.identity.managed || self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        self.refuse_trashed()?;
        let cmid = new.cmid.ok_or(Refusal::Missing)?;
        if self.accepted(&cmid) {
            return Err(Refusal::IdInUse);
        }
        let idle = pair
            && self.facts.open
            && !self.facts.prompts_held
            && !self.s.is_paused()
            && self.s.queue.is_empty()
            && self.s.gate(self.facts.unread).ready(false)
            && self.facts.context.allows(Some(&cmid));
        if !idle {
            return Err(Refusal::NotIdle);
        }
        self.put(&new.id);
        let item = Item {
            id: new.id,
            cmid: Some(cmid),
            kind: Kind::Supervised,
            origin: Some(by.clone()),
            by: Some(by.clone()),
            schedule: None,
            request: None,
        };
        self.send(item, by, false);
        Ok(())
    }

    /// The prompts wait for the execution Machine of the session, as the Hub's
    /// stored wait says it: until one was delivered, until a lasting refusal,
    /// or until nothing is left to send. Only a retry sends one meanwhile.
    fn awaits_target(&mut self, awaits_target: bool) {
        self.request(request::Command::WaitChanged { awaits_target });
    }

    /// Nothing waits when the queue is empty and nothing is on its way.
    pub(super) fn settle_wait(&mut self) {
        if self.s.queue.is_empty() && !self.s.flight.taken && self.s.requests.awaits_target {
            self.awaits_target(false);
        }
    }

    pub(super) fn returned(
        &mut self,
        epoch: u64,
        keeps_request: bool,
        passes: bool,
        reason: Option<String>,
    ) -> Done {
        let returns = |sent: &Sent| {
            let prompts = sent.item.kind != Kind::Supervised;
            sent.epoch == epoch && prompts && !sent.shown
        };
        if !self.s.sent.as_ref().is_some_and(returns) {
            return self.never_leaves(epoch);
        }
        let Some(sent) = self.s.sent.take() else {
            return Err(Refusal::NotCurrent);
        };
        let owner = flight::Owner::Epoch(epoch);
        self.fly(flight::Command::Return { owner });
        let head_requested = self.s.queue_facts().head_requested;
        if passes && reason.as_deref() == Some(request::TARGET_REASON) {
            self.awaits_target(true);
        }
        let over = !passes && !head_requested;
        if sent.cancelled {
            let Item { id, cmid, .. } = sent.item;
            self.effects.push(Effect::Drop { id });
            self.cancelled(cmid);
            self.drain_automatic();
            // As in the Hub, only after the queue had its chance.
            if over {
                self.awaits_target(false);
            }
            return Ok(());
        }
        if over {
            self.awaits_target(false);
        }
        // The Trash came while a timer's prompt was about to leave. It is one that
        // came due there, so a restore does not send it.
        if self.s.trash.refuses_work() && sent.item.kind == Kind::Timer {
            self.s.drafts.push(Item {
                kind: Kind::Prompt,
                by: None,
                request: None,
                ..sent.item
            });
            self.events.push(Event::TimersMissed);
            return Ok(());
        }
        let at = queue::return_position(head_requested).min(self.s.queue.len());
        let request = self.request(request::Command::Returned {
            cmid: Some(sent.item.id.clone()),
            first: at == 0,
            requested: sent.requested && keeps_request && passes,
            occupied: false,
        });
        let item = Item {
            request,
            ..sent.item
        };
        self.last_back(Some(CameBack {
            id: item.id.clone(),
            passes,
            reason: reason.filter(|reason| passes || reason == request::NOT_STORED),
        }));
        self.s.queue.insert(at, item);
        Ok(())
    }

    /// This attempt did not leave, and nothing sends the prompt again. If the agent
    /// showed it all the same, that was an earlier attempt.
    pub(super) fn never_leaves(&mut self, epoch: u64) -> Done {
        let owner = flight::Owner::Epoch(epoch);
        // The echo was told twice, so its text is gone already.
        if self.s.sent.is_none() && self.s.flight.running() == Some(epoch) {
            self.fly(flight::Command::Return { owner });
            self.turn_is_over();
            self.drain_automatic();
            return Ok(());
        }
        let shown = self.sent(epoch)?.shown;
        self.fly(flight::Command::Return { owner });
        if let Some(sent) = self.s.sent.take() {
            self.effects.push(Effect::Drop { id: sent.item.id });
            if shown {
                self.left.over.extend(sent.item.cmid);
                self.drain_automatic();
            } else {
                self.cancelled(sent.item.cmid.filter(|_| sent.cancelled));
            }
        }
        Ok(())
    }

    pub(super) fn unconfirmed(&mut self, epoch: u64) -> Done {
        let sent = self.sent(epoch)?;
        if sent.stage == Stage::Leaving {
            sent.stage = Stage::Unconfirmed;
            if std::mem::take(&mut sent.cancelled) {
                let cmid = sent.item.cmid.clone();
                (self.events).extend(cmid.map(|cmid| Event::CancelUncertain { cmid }));
            }
        }
        Ok(())
    }

    /// The only way out of "unconfirmed" without evidence of the prompt. It
    /// sends nothing: the text becomes a draft that only a person can send. The
    /// same holds for a prompt that the Machine accepted and no agent showed.
    pub(super) fn no_trace(&mut self, epoch: u64, absent: &[String], left_as: Vec<String>) -> Done {
        let sent = self.sent(epoch)?;
        if sent.stage == Stage::Leaving {
            return Err(Refusal::NotUnconfirmed);
        }
        if (sent.item.cmid.as_ref()).is_some_and(|cmid| !absent.contains(cmid)) {
            return Err(Refusal::NotSought);
        }
        if sent.item.kind == Kind::Supervised {
            return self.never_leaves(epoch);
        }
        self.keep_sent(epoch, left_as, true)
    }

    /// There was nothing to send. Of a prompt that arrived that cannot be true, so its
    /// text is kept, unless the agent has shown it.
    pub(super) fn had_nothing(&mut self, epoch: u64) -> Done {
        let arrived = |sent: &Sent| sent.stage == Stage::Delivered && !sent.shown;
        if self.s.sent.as_ref().is_some_and(arrived) {
            return self.retired(epoch);
        }
        self.never_leaves(epoch)
    }

    /// Its message ID was used up before it left, so it cannot leave as it is.
    pub(super) fn retired(&mut self, epoch: u64) -> Done {
        if self.sent(epoch)?.item.kind == Kind::Supervised {
            return self.never_leaves(epoch);
        }
        // Whoever cancelled it hears that it may still be sent, by a person.
        self.unconfirmed(epoch)?;
        // The ID can be that of another prompt, so an echo says nothing about it.
        self.keep_sent(epoch, Vec::new(), false)
    }

    /// The prompt that left becomes a draft, and the next one may leave.
    fn keep_sent(&mut self, epoch: u64, left_as: Vec<String>, sought: bool) -> Done {
        let Some(sent) = self.s.sent.take() else {
            return Err(Refusal::NotCurrent);
        };
        let owner = flight::Owner::Epoch(epoch);
        self.fly(flight::Command::Return { owner });
        let id = sent.item.id.clone();
        self.s.drafts.push(Item {
            kind: Kind::Recovery,
            by: None,
            ..sent.item
        });
        self.parked(id, left_as, sought);
        self.drain_automatic();
        Ok(())
    }

    fn parked(&mut self, id: String, left_as: Vec<String>, sought: bool) {
        let draft = Untouched {
            id: id.clone(),
            left_as,
            sought,
        };
        self.s.untouched.push(draft);
        self.events.push(Event::Parked { id });
    }

    /// The agent has the prompt on its way, so nobody needs its text any more. Its
    /// turn may go on.
    fn shown_on_its_way(&mut self, cmid: &str, origin: Option<&Origin>) -> bool {
        let Some(sent) = self
            .s
            .sent
            .as_mut()
            .filter(|sent| names(&sent.item, cmid, origin))
        else {
            return false;
        };
        let (epoch, stage) = (sent.epoch, sent.stage);
        sent.shown |= stage == Stage::Leaving;
        // It is this one, so nothing refuses it.
        let _: Done = self.delivered(epoch);
        // The word that it arrived still brings where its turn begins.
        if stage == Stage::Leaving {
            return true;
        }
        let Some(sent) = self.s.sent.take() else {
            return true;
        };
        self.effects.push(Effect::Drop { id: sent.item.id });
        if sent.over {
            self.left.over.extend(sent.item.cmid);
            self.drain_automatic();
        } else {
            // From here on the notice ends with the turn that runs.
            self.left.joined.extend(sent.item.cmid);
        }
        true
    }

    /// It came back and waits to leave again, but the agent has it. A person may have
    /// written something else there, so only the text of a notice goes: an edit makes
    /// another prompt of it. The rest is a draft from now on.
    fn shown_in_queue(&mut self, cmid: &str, origin: Option<&Origin>) -> bool {
        let this = |item: &Item| names(item, cmid, origin);
        let Some(at) = self.s.queue.iter().position(this) else {
            return false;
        };
        let item = &self.s.queue[at];
        let (id, notice) = (item.id.clone(), item.kind == Kind::Notice);
        // It is decided when the message that was made of it ends.
        if let Some(held) = self.s.steered.iter_mut().find(|held| held.id == id) {
            held.shown = true;
            return true;
        }
        self.s.came_back.take_if(|back| back.id == id);
        if notice && (self.s.editing.as_ref()).is_none_or(|open| open.id != id) {
            self.left.joined.extend(self.s.queue[at].cmid.clone());
            self.take_queued(at);
            self.settle_requests();
        } else {
            self.park(&id);
        }
        self.drain_automatic();
        true
    }

    /// See [`super::Command::Shown`].
    pub(super) fn shown(&mut self, cmid: &str, origin: Option<&Origin>) {
        if self.shown_on_its_way(cmid, origin) || self.shown_in_queue(cmid, origin) {
            return;
        }
        let at = self.s.drafts.iter().position(|item| {
            let left = |draft: &Untouched| {
                draft.id == item.id && draft.left_as.iter().any(|left| left == cmid)
            };
            // Another prompt can use the message ID as well.
            let its = origin.is_none_or(|by| item.origin.as_ref() == Some(by));
            let own = item.cmid.as_deref() != Some(cmid) || its;
            item.kind == Kind::Recovery
                && own
                && self.s.untouched.iter().any(left)
                && !self.s.is_steered(&item.id)
                && !self.s.is_held(&item.id)
                && (self.s.editing.as_ref()).is_none_or(|open| open.id != item.id)
        });
        if let Some(at) = at {
            let item = self.take_draft(at);
            self.dropped(&item);
        }
    }

    /// See [`super::Command::CameBack`].
    pub(super) fn came_back(
        &mut self,
        epoch: u64,
        new: New,
        origin: Option<Origin>,
        by: Option<Origin>,
        parked: bool,
    ) -> Done {
        if self.sent(epoch).is_ok() {
            return Err(Refusal::NotCurrent);
        }
        if let Some(cmid) = new.cmid.clone()
            && self.accepted(&cmid)
        {
            self.events.push(Event::Duplicate { cmid });
            return Ok(());
        }
        // The superagent never repeats one.
        if new.kind == Kind::Supervised {
            return Ok(());
        }
        self.put(&new.id);
        let mut item = Item {
            id: new.id,
            cmid: new.cmid,
            kind: new.kind,
            origin,
            by,
            schedule: None,
            request: None,
        };
        if parked {
            item.kind = Kind::Recovery;
            item.by = None;
            let id = item.id.clone();
            let left_as = item.cmid.iter().chain([&id]).cloned().collect();
            self.s.drafts.push(item);
            self.parked(id, left_as, true);
            return Ok(());
        }
        let at = queue::return_position(self.s.queue_facts().head_requested);
        self.last_back(Some(CameBack {
            id: item.id.clone(),
            passes: false,
            reason: None,
        }));
        self.s.queue.insert(at.min(self.s.queue.len()), item);
        Ok(())
    }

    /// See [`super::Command::Inherited`].
    pub(super) fn inherited(&mut self, new: New, origin: Option<Origin>, sought: bool) {
        let held = |items: &[Item]| position(items, &new.id).is_some();
        let known = (new.cmid.as_ref()).is_some_and(|cmid| self.accepted(cmid));
        if known || held(&self.s.drafts) || held(&self.s.queue) {
            let cmid = new.cmid.unwrap_or(new.id);
            self.events.push(Event::Duplicate { cmid });
            return;
        }
        // The superagent never repeats one.
        if new.kind == Kind::Supervised {
            return;
        }
        self.put(&new.id);
        let id = new.id.clone();
        let left_as = new.cmid.iter().cloned().collect();
        self.s.drafts.push(Item {
            id: new.id,
            cmid: new.cmid,
            kind: Kind::Recovery,
            origin,
            by: None,
            schedule: None,
            request: None,
        });
        self.parked(id, left_as, sought);
    }

    /// The turn is over. That does not show that the agent had the prompt, so its
    /// text stays until somebody has looked ([`State::unshown`]).
    fn turn_is_over(&mut self) {
        let joined = self.s.notices.iter().filter(|told| told.joined);
        self.left
            .over
            .extend(joined.map(|told| told.notice.clone()));
        // An unconfirmed prompt stays as it is: an end may be that of an earlier turn.
        let arrived = |sent: &&mut Sent| sent.stage == Stage::Delivered;
        let Some(sent) = self.s.sent.as_mut().filter(arrived) else {
            return;
        };
        sent.over = true;
        // The superagent never repeats one, so nobody looks for it.
        if sent.item.kind == Kind::Supervised
            && let Some(sent) = self.s.sent.take()
        {
            self.effects.push(Effect::Drop { id: sent.item.id });
            self.left.over.extend(sent.item.cmid);
        }
    }

    pub(super) fn turn_started(&mut self, turn: String) -> Done {
        self.fly(flight::Command::TurnStarted { turn });
        Ok(())
    }

    pub(super) fn turn_ended(&mut self, turn: Option<String>, normal: bool) -> Done {
        let freed = self.fly(flight::Command::TurnEnded { turn });
        // As in the Hub, the normal end of any turn lifts the hold.
        if freed.is_none() && !normal {
            return Err(Refusal::NotCurrent);
        }
        if let Some(freed) = freed {
            if restart::ends_stop(self.s.status, normal) {
                self.s.stop_asked = false;
            }
            if freed {
                self.turn_is_over();
                self.drain_automatic();
            }
        }
        if normal {
            self.lift_hold();
        }
        Ok(())
    }

    pub(super) fn worker_idle(&mut self, epoch: u64) -> Done {
        let status = self.s.status;
        let idle = flight::Command::WorkerIdle { status, epoch };
        self.fly(idle).ok_or(Refusal::NotCurrent)?;
        self.turn_is_over();
        self.drain_automatic();
        Ok(())
    }

    pub(super) fn status_changed(&mut self, to: Status, reason: stop::Reason, by_restart: bool) {
        let from = self.s.status;
        let changed = stop::StatusChanged { from, to, reason };
        let Ok(stopped) = stop::Stop::decide(&self.s.stop, changed, self.now) else {
            if self.fly(flight::Command::StoppedAfterFailure) == Some(true) {
                self.turn_is_over();
            }
            return;
        };
        if self.fly(flight::Command::StatusChanged { from, to }) == Some(true) {
            self.turn_is_over();
        }
        self.s.stop = stopped.state;
        if stopped.events.contains(&stop::Event::Failed(false))
            && let Some(restart) = self.s.restart.as_mut()
        {
            restart.started = true;
        }
        if to == Status::Starting && from != Status::Starting {
            self.s.stop_asked = false;
        }
        self.s.interrupted = (to == Status::Interrupted).then_some(if by_restart {
            restart::Interruption::Restart
        } else {
            restart::Interruption::Other
        });
        self.s.status = to;
        let live = |status| matches!(status, Status::Running | Status::Busy);
        let by = if !live(from) && live(to) {
            queue::Drain::WorkerBack
        } else {
            queue::Drain::Automatic
        };
        self.drain(by, false, None, None, None);
    }
}
