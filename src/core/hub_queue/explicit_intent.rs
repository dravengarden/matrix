//! The explicit send intent a held queue row carries through a resource wait,
//! and the wait on an execution Machine that only maintenance may end.
//!
//! The intent lives on the row itself ([`QueuedMessage::explicit`]), so the
//! queue order, the intent and the held command id are one durable write: a
//! reorder, removal or requeue can never leave an intent bound to the wrong
//! row, and a Controller crash between two writes cannot split them. Only the
//! head row carries one; every queue write ends any other row's intent.
//!
//! The rules live in [`request`]; this file keeps the rows, the settings and
//! the order of their writes.
use super::*;
use crate::matrix_session_rules::request::{self, Receipts, Request};
use crate::matrix_session_rules::{Rules, queue, settled};
pub use request::{
    CLOCK_SKEW_MS as HELD_SEND_CLOCK_SKEW_MS, MAX_COMMAND_BYTES as MAX_HELD_COMMAND_BYTES,
    REPLAY_HORIZON_MS as HELD_SEND_REPLAY_HORIZON_MS, RETRY_FIELD as TARGET_RETRY_FIELD,
    TARGET_REASON as TARGET_WAIT_REASON, awaits_target as wait_awaits_target,
};

/// What a held Send now did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldOutcome {
    /// The row is first and held, waiting for its retry.
    Held,
    /// The row is gone (sent, removed, moved to drafts).
    Missing,
    /// The command was already recorded: still waiting, or already ended.
    Replayed { waiting: bool },
}

/// The session's explicit-send bookkeeping beside its rows' intents.
#[derive(Default)]
pub(in crate::core) struct ExplicitIntent {
    state: request::State,
    /// Held commands that ended, as persisted.
    receipts: Receipts,
    /// The prompts that the store could not record, by message ID. Only a person
    /// sends them. Written with the wait.
    for_person: Vec<String>,
    pub(in crate::core) returns: crate::core::dispatch_wait::Returns,
}

/// The persisted wait that `reason` blocks next, after `current`: it keeps
/// when the wait began and the execution-Machine retry right.
pub fn next_wait(current: Option<&serde_json::Value>, reason: &str) -> serde_json::Value {
    request::next_wait(current, reason, rule_now())
}

impl ExplicitIntent {
    /// A restored session's bookkeeping. Sets `migrated` when a row's intent
    /// was corrected, so the queue is written with it.
    pub(in crate::core) fn restored(
        hub: &Hub,
        session_id: &str,
        queue: &mut [QueuedMessage],
        migrated: &mut bool,
    ) -> Self {
        let now = rule_now();
        let stored = hub.setting(&held_sends_key(session_id));
        let mut receipts = Receipts::restored(stored.as_ref(), now);
        let mut rows: Vec<_> = queue
            .iter()
            .map(|row| request::Row {
                id: row.id.clone(),
                request: row.explicit.clone().map(|held| Request {
                    command: held.command,
                }),
            })
            .collect();
        let wait = hub.setting(&resource_wait_key(session_id));
        let (state, corrected) = request::restore(&mut receipts, wait.as_ref(), &mut rows, now);
        if corrected {
            for (row, restored) in queue.iter_mut().zip(rows) {
                row.explicit = restored.request.map(explicit_send);
            }
            *migrated = true;
        }
        let for_person = request::for_person(wait.as_ref()).map(str::to_owned);
        Self {
            state,
            receipts,
            for_person: for_person.collect(),
            returns: Default::default(),
        }
    }

    /// Decide `command` and carry out its effects on the receipts. Returns the
    /// request a returned row carries again.
    fn settle(&mut self, command: request::Command) -> Option<Request> {
        let now = rule_now();
        let decided = settled(request::Requests::decide(&self.state, command, now));
        self.state = decided.state;
        for effect in decided.effects {
            match effect {
                request::Effect::End { command } => self.receipts.end(command, now),
                request::Effect::Reopen { command } => self.receipts.reopen(&command),
            }
        }
        decided.events.into_iter().next().map(|event| match event {
            request::Event::Restored { request } => request,
        })
    }

    /// The session waits for its execution Machine. Kept with the queue so a
    /// drain checks it under the same lock that takes the head; written with
    /// the wait itself.
    pub(in crate::core) fn awaits_target(&self) -> bool {
        self.state.awaits_target
    }
}

/// `wait` with the prompts that only a person sends.
fn with_prompts(mut wait: serde_json::Value, for_person: &[String]) -> serde_json::Value {
    if let Some(fields) = wait.as_object_mut() {
        fields.remove(request::FOR_PERSON_FIELD);
        if !for_person.is_empty() {
            fields.insert(request::FOR_PERSON_FIELD.into(), for_person.into());
        }
    }
    wait
}

fn explicit_send(request: Request) -> ExplicitSend {
    ExplicitSend {
        command: request.command,
    }
}

fn head_facts(head: &QueuedMessage) -> request::Head<'_> {
    request::Head {
        cmid: head.cmid.as_deref(),
        requested: head.explicit.is_some(),
    }
}

fn resource_wait_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        settings_keys::SESSION_RESOURCE_WAIT_PREFIX
    )
}

fn held_sends_key(session_id: &str) -> String {
    format!("{}{session_id}", settings_keys::SESSION_HELD_SENDS_PREFIX)
}

/// One serialized section for every resource-wait write and every held-row
/// change that must agree with it: a wait read before another writer's change
/// is never written back over it, and installing a hold cannot interleave with
/// a completion clearing the wait.
pub(in crate::core) fn wait_serial() -> parking_lot::MutexGuard<'static, ()> {
    static SERIAL: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    SERIAL.lock()
}

impl Session {
    /// Whether the head row carries an explicit send intent.
    pub(in crate::core) fn explicit_head(&self) -> bool {
        self.queue
            .first()
            .is_some_and(|head| head.explicit.is_some())
    }

    /// Whether only a person sends this row: the store could not record it.
    pub(in crate::core) fn for_person(&self, row: &QueuedMessage) -> bool {
        let cmid = row.cmid.as_ref();
        cmid.is_some_and(|cmid| self.explicit.for_person.contains(cmid))
    }

    /// The held command the head carries.
    fn head_command(&self) -> Option<String> {
        self.queue.first()?.explicit.as_ref()?.command.clone()
    }

    /// Record the head's held command as ended while its row keeps the intent
    /// in memory: a previewed commit that displaces it is in flight.
    pub(in crate::core) fn settle_head_command(&mut self) {
        if let Some(command) = self.head_command() {
            self.explicit.receipts.end(command, rule_now());
        }
    }

    /// Undo [`Self::settle_head_command`]: the displacing commit failed.
    pub(in crate::core) fn unsettle_head_command(&mut self) {
        if let Some(command) = self.head_command() {
            self.explicit.receipts.reopen(&command);
        }
    }

    /// End the head row's explicit send intent. A client replaying its held
    /// command after a reconnect sends nothing.
    pub(in crate::core) fn end_explicit_intent(&mut self) {
        let ended = self
            .queue
            .first_mut()
            .and_then(|head| head.explicit.take()?.command);
        if let Some(command) = ended {
            self.explicit.receipts.end(command, rule_now());
        }
    }

    /// Only the head may carry an intent, and no draft: a reorder, removal,
    /// front insert or move to drafts that took a held row off the head ended
    /// its intent (another row's Send now superseded it). Run before every
    /// queue write, so the intent commits with the order that ended it.
    pub(in crate::core) fn normalize_explicit_intents(&mut self) {
        let displaced: Vec<_> = self
            .queue
            .iter_mut()
            .skip(1)
            .chain(&mut self.drafts)
            .filter_map(|row| row.explicit.take()?.command)
            .collect();
        let head = self.head_command();
        self.explicit
            .settle(request::Command::QueueChanged { displaced, head });
    }

    /// The head row leaves the queue as prompt `dispatch_cmid`. Its intent
    /// travels with the dispatch (whether it was explicit), and its held
    /// command (or the live Send now `live` that sends it) ends now: a replay
    /// while it is in flight sends nothing. A transient refusal gives the
    /// command back (see [`Hub::requeue_prompt`]).
    pub(in crate::core) fn take_dispatch_intent(
        &mut self,
        head: &mut QueuedMessage,
        dispatch_cmid: &str,
        live: Option<&str>,
    ) -> bool {
        let intent = head.explicit.take();
        let carried = intent.is_some();
        self.explicit.returns.leaves(dispatch_cmid);
        self.explicit
            .for_person
            .retain(|cmid| cmid != dispatch_cmid);
        self.explicit.settle(request::Command::Dispatched {
            cmid: dispatch_cmid.to_owned(),
            command: intent
                .and_then(|intent| intent.command)
                .or_else(|| live.map(str::to_owned)),
        });
        carried
    }

    /// A prompt that left as `cmid` is back at `index`. Only an explicit one
    /// returned to the head keeps its intent, with its held command. An
    /// ordinary return never touches a hold installed meanwhile.
    pub(in crate::core) fn restore_dispatch_intent(
        &mut self,
        index: usize,
        cmid: Option<&str>,
        explicit: bool,
    ) {
        let Some(row) = self.queue.get_mut(index) else {
            return;
        };
        let restored = self.explicit.settle(request::Command::Returned {
            cmid: cmid.map(str::to_owned),
            first: index == 0,
            requested: explicit,
            occupied: row.explicit.is_some(),
        });
        if let Some(request) = restored {
            row.explicit = Some(explicit_send(request));
        }
    }
}

/// Strip intents from every row but the head of a queue about to be written
/// directly (a previewed commit), so no displaced row is persisted with one.
/// The session's own queue settles their commands when it commits.
pub(in crate::core) fn strip_displaced_intents(queue: &mut [QueuedMessage]) {
    for row in queue.iter_mut().skip(1) {
        row.explicit = None;
    }
}

impl Hub {
    /// "Send now": move a queued prompt to the front, then dispatch it. This is
    /// an EXPLICIT user action, so it may revive an exited/crashed session
    /// (`allow_revive` = true) — unlike the auto-drain. If the agent is mid-turn it
    /// just becomes next in line.
    pub fn request_send_queued(
        &self,
        session_id: &str,
        id: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) {
        self.request_send_queued_as(session_id, id, caller, None);
    }

    /// End every displaced intent under the lock that changed the queue, and
    /// write the held commands it ended. Called by each queue mutation that
    /// can move the head and before every queue snapshot: the receipts enter
    /// the store FIFO ahead of the queue write that ended them, so a restore
    /// never finds an intent whose command already settled.
    pub(in crate::core) fn settle_explicit_locked(&self, session_id: &str, s: &mut Session) {
        s.normalize_explicit_intents();
        if !s.explicit.state.receipt_last {
            self.write_receipts_locked(session_id, s);
        }
    }

    /// Write the session's remembered held commands if they changed. A
    /// dispatch's receipts are written here, after its queue snapshot.
    pub(in crate::core) fn write_receipts_locked(&self, session_id: &str, s: &mut Session) {
        s.explicit.settle(request::Command::ReceiptsWritten);
        let Some(value) = s.explicit.receipts.take_unwritten() else {
            return;
        };
        let key = held_sends_key(session_id);
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::PutSetting {
                key: key.clone(),
                value: value.clone(),
            });
        }
        // Sessions before settings is the admitted lock order.
        self.with_settings_mut(|settings| settings.insert(key, value));
    }

    /// Whether `cmid` is a held Send now this Hub already recorded: `Some(true)`
    /// while its intent still waits, `Some(false)` once that intent ended. A
    /// client replays a command whose reply it lost; the replay must not take
    /// the live send path, which would dispatch the row past the wait (and an
    /// edit of it) or send a row the user has since reordered.
    pub fn held_send_replay(&self, session_id: &str, cmid: &str) -> Option<bool> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        if s.queue.first().is_some_and(|head| {
            head.explicit
                .as_ref()
                .is_some_and(|intent| intent.command.as_deref() == Some(cmid))
        }) {
            return Some(true);
        }
        (s.explicit.receipts.knows(cmid, rule_now())).then_some(false)
    }

    /// Whether the session may admit another Send now command: its receipt
    /// ledger has room.
    pub fn held_sends_admit(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get_mut(session_id)
            .is_none_or(|s| s.explicit.receipts.admit(rule_now()))
    }

    /// Whether an edit holds back what a retry of this wait would send: the
    /// head row for an explicit send, any queued row for an ordinary one.
    pub fn retry_held_for_editing(&self, session_id: &str, explicit: bool) -> bool {
        self.inner.sessions.lock().get(session_id).is_some_and(|s| {
            let Some(editing) = s.editing.as_deref() else {
                return false;
            };
            if explicit {
                s.queue.first().is_some_and(|head| head.id == editing)
            } else {
                !s.drafts.iter().any(|draft| draft.id == editing)
            }
        })
    }

    /// End the head row's explicit intent (a wait that ended, a workspace
    /// preparation that will drain it itself).
    pub fn end_explicit_intent(&self, session_id: &str) {
        let ended = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let held = s.explicit_head();
            s.end_explicit_intent();
            held
        };
        if ended {
            self.emit_pending(session_id);
        }
    }

    /// Move a queued prompt to the front under `caller`'s send intent without
    /// dispatching it, holding it there as an explicit send that waits for
    /// `reason` (see [`next_wait`]). The wait is written first, so an
    /// automatic drain that sees the held row already finds the session
    /// waiting (and the wait commits before the row in the store FIFO). A
    /// `command` this Hub already recorded is a replay, recognized in the same
    /// section that would install it, so a late duplicate never reopens a
    /// superseded hold. A row another terminal removed leaves the previous
    /// wait exactly as it was.
    pub fn hold_queued(
        &self,
        session_id: &str,
        id: &str,
        caller: &crate::prompt_origin::RequestCaller,
        command: Option<&str>,
        reason: &str,
    ) -> HoldOutcome {
        if self.refuses_actor(session_id, None) {
            return HoldOutcome::Missing;
        }
        if self.is_managed_child(session_id) || self.is_automation_run(session_id) {
            return HoldOutcome::Missing;
        }
        let _serial = wait_serial();
        if let Some(command) = command
            && let Some(waiting) = self.held_send_replay(session_id, command)
        {
            return HoldOutcome::Replayed { waiting };
        }
        if self.refuses_send_now(session_id, id, caller, command, false) {
            return HoldOutcome::Missing;
        }
        let key = resource_wait_key(session_id);
        let previous = self.setting(&key);
        let previous_reason = self
            .inner
            .sessions
            .lock()
            .get(session_id)
            .and_then(|s| s.meta.resource_wait.clone());
        self.set_resource_wait(session_id, Some(reason.to_owned()));
        self.edit_resource_wait_locked(session_id, |current| {
            Some(next_wait(current.as_ref(), reason))
        });
        let trigger = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let held = {
            let mut sessions = self.inner.sessions.lock();
            sessions.get_mut(session_id).is_some_and(|s| {
                if self.refuses_edit(s, queue::Edit::Hold, Some(id)) {
                    return false;
                }
                let Some(pos) = s.queue.iter().position(|m| m.id == id) else {
                    return false;
                };
                let mut row = s.queue.remove(pos);
                row.initiator = Some(trigger);
                if let Some(old) = row.explicit.take().and_then(|intent| intent.command) {
                    s.explicit.receipts.end(old, rule_now());
                }
                row.explicit = Some(ExplicitSend {
                    command: command.map(str::to_owned),
                });
                s.queue.insert(0, row);
                self.settle_explicit_locked(session_id, s);
                true
            })
        };
        if held {
            self.emit_pending(session_id);
            HoldOutcome::Held
        } else {
            self.set_resource_wait(session_id, previous_reason);
            self.edit_resource_wait_locked(session_id, |_| previous);
            HoldOutcome::Missing
        }
    }

    /// Only the original, undelivered queue head can retry after a crash or
    /// after a restart that cut the turn off.
    /// Resolve its current row id since requeueing assigns a new one.
    pub fn returned_dispatch_head(&self, id: &str) -> Option<String> {
        let wait = self.setting(&resource_wait_key(id))?;
        self.inspect_session(id, |session| {
            let head = session.queue.first()?;
            let status = rule_status(session.meta.status);
            let cut_off = self.cut_off_by_restart(session);
            request::returned_dispatch(Some(&wait), status, cut_off, head_facts(head))
                .then(|| head.id.clone())
        })?
    }

    /// Clear the session's resource wait, unless its head is a held explicit
    /// send (held meanwhile for another row): that keeps the wait it needs.
    /// Checked under the section that installs a hold. Whether it cleared.
    pub fn clear_resource_wait_unless_held(&self, session_id: &str) -> bool {
        self.clear_wait_unless(session_id, Session::explicit_head)
    }

    /// A dispatch reached its runtime: end its slot and the wait before it. A
    /// prompt that came back since then keeps its own wait.
    pub fn finish_sent_dispatch(&self, dispatch: std::sync::Arc<DispatchOwnership>) -> bool {
        let (session, epoch) = (dispatch.session.clone(), dispatch.epoch);
        drop(dispatch);
        self.clear_wait_unless(&session, |s| {
            s.explicit_head() || s.explicit.returns.since(epoch)
        })
    }

    fn clear_wait_unless(&self, session_id: &str, keeps: impl FnOnce(&Session) -> bool) -> bool {
        let _serial = wait_serial();
        if (self.inner.sessions.lock().get(session_id)).is_some_and(keeps) {
            return false;
        }
        self.set_resource_wait(session_id, None);
        self.edit_resource_wait_locked(session_id, |_| None);
        true
    }

    /// The store took no record of prompt `cmid`, which comes back to the queue now.
    /// Only a person sends it, and the session says so until it is gone. As every
    /// lasting refusal this ends an earlier retry, but a Send now that is held
    /// meanwhile for another row keeps the wait it needs.
    pub fn keep_for_person(&self, session_id: &str, cmid: &str) {
        let _serial = wait_serial();
        let held = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            if !s.explicit.for_person.iter().any(|kept| kept == cmid) {
                s.explicit.for_person.push(cmid.to_owned());
            }
            s.explicit_head()
        };
        if !held {
            self.set_resource_wait(session_id, Some(request::NOT_STORED.to_owned()));
        }
        self.edit_resource_wait_locked(session_id, |current| {
            let kept = current.filter(|_| held);
            Some(kept.unwrap_or_else(|| next_wait(None, request::NOT_STORED)))
        });
    }

    /// Whether the head is a prompt that only a person sends. `None`: no such
    /// prompt is queued.
    pub fn head_for_person(&self, session_id: &str) -> Option<bool> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let first = s.queue.iter().position(|row| s.for_person(row))?;
        Some(first == 0)
    }

    /// Retire an empty wait or a terminal session's abandoned wait. Recheck
    /// under the same wait writer lock as the dispatch that returned a row.
    pub fn clear_idle_resource_wait(&self, session_id: &str) -> bool {
        let _serial = wait_serial();
        let wait = self.setting(&resource_wait_key(session_id));
        let live = self.inner.sessions.lock().get(session_id).is_some_and(|s| {
            !request::retires(
                wait.as_ref(),
                rule_status(s.meta.status),
                s.in_flight,
                s.explicit.awaits_target(),
                s.queue.first().map(head_facts),
            ) && (s.in_flight
                || !request::is_not_stored(wait.as_ref())
                || s.queue.iter().any(|row| s.for_person(row)))
        });
        if live {
            return false;
        }
        self.set_resource_wait(session_id, None);
        self.edit_resource_wait_locked(session_id, |_| None);
        true
    }

    /// End the session's resource wait and the head's explicit intent with it.
    pub fn clear_resource_wait(&self, session_id: &str) {
        let _serial = wait_serial();
        self.set_resource_wait(session_id, None);
        self.end_explicit_intent(session_id);
        self.edit_resource_wait_locked(session_id, |_| None);
    }

    /// Replace the session's persisted resource wait with `edit(current)`
    /// (`None` ends it). Every writer goes through here, serialized: a reason
    /// read before another writer's change is never written back over it.
    pub fn edit_resource_wait(
        &self,
        session_id: &str,
        edit: impl FnOnce(Option<serde_json::Value>) -> Option<serde_json::Value>,
    ) {
        let _serial = wait_serial();
        self.edit_resource_wait_locked(session_id, edit);
    }

    pub(in crate::core) fn edit_resource_wait_locked(
        &self,
        session_id: &str,
        edit: impl FnOnce(Option<serde_json::Value>) -> Option<serde_json::Value>,
    ) {
        let key = resource_wait_key(session_id);
        let current = self.setting(&key);
        let mut edited = edit(current.clone()).map(request::without_legacy);
        let mut left = false;
        if let Some(s) = self.inner.sessions.lock().get_mut(session_id) {
            if edited.is_none() {
                // What another prompt waited for is over. These still wait.
                let queued = |cmid: &String| s.queue.iter().any(|m| m.cmid.as_ref() == Some(cmid));
                s.explicit.for_person.retain(queued);
                left = !s.explicit.for_person.is_empty();
                edited = left.then(|| next_wait(None, request::NOT_STORED));
            }
            edited = edited.map(|wait| with_prompts(wait, &s.explicit.for_person));
        }
        if left {
            self.set_resource_wait(session_id, Some(request::NOT_STORED.to_owned()));
        }
        let awaits_target = edited.as_ref().is_some_and(wait_awaits_target);
        if let Some(s) = self.inner.sessions.lock().get_mut(session_id) {
            s.explicit
                .settle(request::Command::WaitChanged { awaits_target });
        }
        match edited {
            Some(wait) if current.as_ref() != Some(&wait) => self.set_setting(key, wait),
            None if current.is_some() => self.set_setting(key, serde_json::Value::Null),
            _ => {}
        }
    }
}
