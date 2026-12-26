//! The rows of a session whose queue belongs to an actor (Stage 7 of
//! `chg-n24pzc-hub-sunset`): what clients and the Agent API see of it, and the
//! refusal of everything in the Hub that would change rows of its own instead.
use super::*;
use crate::matrix_session_rules::session;

/// Shown to a person who asks for something the actor does not offer.
pub const ACTOR_REFUSAL: &str = "Another part of Matrix keeps the messages of this session, and it does not offer this yet. Nothing was changed.";

/// The ID that clients know a draft by which may have been sent before.
const RECOVERY: &str = "recovery-";

/// One prompt or draft. `row` has the text once somebody gave it.
#[derive(Debug, Clone)]
pub struct ActorRow {
    pub item: String,
    pub row: QueuedMessage,
    pub text: bool,
    /// Something else decides about it now: a steer or a move.
    pub in_use: bool,
    /// It left, and nobody knows yet whether the agent has it.
    pub in_doubt: bool,
}

/// What the actor committed, with the texts as far as they came along.
#[derive(Debug, Clone, Default)]
pub struct ActorRows {
    pub queue: Vec<ActorRow>,
    pub drafts: Vec<ActorRow>,
    /// The prompt on its way. No client sees it, but it may come back.
    pub sent: Option<ActorRow>,
    /// Drafts that another session is asked to take, and the wakeup of the
    /// agent. No client sees them either, and they may come to the lists.
    pub offered: Vec<ActorRow>,
    pub editing: Option<String>,
    pub editing_token: Option<String>,
}

impl ActorRow {
    /// A row without its text. `recovery` is a draft that Matrix made of a
    /// prompt that may have been sent.
    #[must_use]
    pub fn new(mut row: QueuedMessage, recovery: bool) -> Self {
        let item = row.id.clone();
        if recovery {
            row.id = format!("{RECOVERY}{item}");
        }
        let (text, in_use, in_doubt) = (false, false, false);
        Self {
            item,
            row,
            text,
            in_use,
            in_doubt,
        }
    }

    pub fn give(&mut self, text: String, content: Vec<serde_json::Value>) {
        (self.row.text, self.row.content, self.text) = (text, content, true);
    }
}

impl ActorRows {
    fn all(&self) -> impl Iterator<Item = &ActorRow> {
        let shown = self.queue.iter().chain(&self.drafts);
        shown.chain(&self.sent).chain(&self.offered)
    }

    pub fn all_mut(&mut self) -> impl Iterator<Item = &mut ActorRow> {
        (self.queue.iter_mut())
            .chain(&mut self.drafts)
            .chain(&mut self.sent)
            .chain(&mut self.offered)
    }

    /// A committed queue, using the same row shape as the Hub. Missing
    /// text must never look like an empty message or a cleared queue.
    #[must_use]
    pub fn client_snapshot(&self, id: &str, version: u64) -> Option<Outbound> {
        let ShownRows { value, confirmed } = self.shown()?;
        Some(Outbound::SyncPatch {
            state: format!("queue:{id}"),
            version,
            value,
            confirmed,
            resync: true,
        })
    }

    fn shown(&self) -> Option<ShownRows> {
        self.complete().then(|| {
            ShownRows::of(
                &shown(&self.queue),
                &shown(&self.drafts),
                self.editor(),
                &self.editing_token,
            )
        })
    }

    fn complete(&self) -> bool {
        self.queue.iter().chain(&self.drafts).all(|row| row.text)
    }

    /// Everything a client sees except the texts.
    fn shape(&self) -> serde_json::Value {
        let bare = |rows: &[ActorRow]| -> Vec<_> {
            let bare = |row: &ActorRow| QueuedMessage {
                id: row.row.id.clone(),
                text: String::new(),
                content: Vec::new(),
                cmid: row.row.cmid.clone(),
                schedule: row.row.schedule.clone(),
                origin: row.row.origin.clone(),
                initiator: row.row.initiator.clone(),
                explicit: row.row.explicit.clone(),
            };
            rows.iter().map(bare).collect()
        };
        serde_json::json!([
            bare(&self.queue),
            bare(&self.drafts),
            self.editing,
            self.editing_token,
            self.complete(),
        ])
    }

    /// The editor names the row by the ID that clients know.
    fn editor(&self) -> Option<&str> {
        let open = self.editing.as_deref()?;
        let row = self.all().find(|row| row.item == open);
        Some(row.map_or(open, |row| &row.row.id))
    }
}

/// The rows of one session as clients get them.
pub(in crate::core) struct ShownRows {
    pub value: serde_json::Value,
    pub confirmed: Vec<String>,
}

impl Hub {
    /// Whether the queue of this session is an actor's, and the Hub has none.
    pub(in crate::core) fn actor_has_rows(&self, session_id: &str) -> bool {
        #[cfg(test)]
        if self.inner.actor_sessions.lock().beside {
            return false;
        }
        self.is_actor_session(session_id)
    }

    /// The same, and the queue of the Hub is empty as it should be. A row that was left
    /// there would never leave.
    pub(in crate::core) fn actor_has_all_rows(&self, session_id: &str) -> bool {
        let left = |s: &Session| !s.queue.is_empty();
        self.actor_has_rows(session_id) && self.inspect_session(session_id, left) != Some(true)
    }

    /// For a comparison: the Hub keeps its own queue beside that of the actor,
    /// and still reports what its worker does.
    #[cfg(test)]
    pub(in crate::core) fn keep_rows_beside_actor(&self) {
        self.inner.actor_sessions.lock().beside = true;
    }

    /// The item that is open in an editor and its token, if an actor has the
    /// queue of this session.
    pub(in crate::core) fn actor_editor(
        &self,
        session_id: &str,
    ) -> Option<(Option<String>, Option<String>)> {
        if !self.actor_has_rows(session_id) {
            return None;
        }
        let actors = self.inner.actor_sessions.lock();
        let open = actors.rows.get(session_id).map(|rows| {
            let id = rows.editor().map(str::to_owned);
            (id, rows.editing_token.clone())
        });
        Some(open.unwrap_or_default())
    }

    /// Whether an actor has the queue of this session. If so, nobody may change
    /// or read the Hub's own rows of it: they are empty, and a prompt in them
    /// would be sent past the actor. The client that named its command `cmid`
    /// hears why nothing happened.
    pub(in crate::core) fn refuses_actor(&self, session_id: &str, cmid: Option<&str>) -> bool {
        if !self.actor_has_rows(session_id) {
            return false;
        }
        tracing::warn!(
            session = session_id,
            "refused a change of the Hub's queue: its actor has the messages"
        );
        if let Some(cmid) = cmid.filter(|cmid| !cmid.is_empty()) {
            self.command_result(session_id, cmid, CommandOutcome::Rejected, ACTOR_REFUSAL);
        }
        true
    }

    /// What a commit of the actor means outside its own state. The actor lifted
    /// its hold itself, so it hears nothing back.
    pub fn hear_actor(&self, session_id: &str, events: &[session::Event]) {
        for event in events {
            match event {
                session::Event::OwnerTurn => {
                    self.lift_hold(session_id);
                    if let Some(tx) = self.inner.scheduler_tx.lock().as_ref() {
                        let session_id = session_id.to_owned();
                        let _ =
                            tx.try_send(crate::scheduler::ScheduleCmd::HumanTurn { session_id });
                    }
                }
                session::Event::AutomaticPromptsWait => self.tell_automatic_hold(session_id, true),
                session::Event::TimersMissed => self.tell_kept(session_id, true, false),
                session::Event::WakeupRetired => self.tell_wakeup_retired(session_id),
                session::Event::AutomaticKept => self.tell_kept(session_id, false, true),
                session::Event::Cancelled { cmid } => self.report_cancelled(session_id, cmid),
                session::Event::CancelUncertain { cmid } => {
                    self.report_uncertain_cancel(session_id, cmid);
                }
                // The actor of the notices hears of them by message, and the
                // rest only the caller wants to know.
                session::Event::NoticeSettled { .. }
                | session::Event::NoticeAnswered { .. }
                | session::Event::NoticeChanged { .. }
                | session::Event::Lease { .. }
                | session::Event::Duplicate { .. }
                | session::Event::CancelNoted { .. }
                | session::Event::Parked { .. }
                | session::Event::TransferAnswered { .. }
                | session::Event::Editing { .. } => {}
            }
        }
    }

    /// The actor's rows after a commit. A text that did not change comes from
    /// the copy of before.
    pub fn show_actor_rows(&self, session_id: &str, mut rows: ActorRows) {
        let changed = {
            let known = &mut self.inner.actor_sessions.lock().rows;
            let before = known.remove(session_id).unwrap_or_default();
            let (shape, given) = (before.shape(), rows.queue.iter().chain(&rows.drafts));
            let given = given.clone().any(|row| row.text);
            let mut texts: HashMap<_, _> = (before.queue.into_iter())
                .chain(before.drafts)
                .chain(before.sent)
                .chain(before.offered)
                .filter(|row| row.text)
                .map(|row| (row.item, (row.row.text, row.row.content)))
                .collect();
            for row in rows.all_mut().filter(|row| !row.text) {
                if let Some((text, content)) = texts.remove(&row.item) {
                    row.give(text, content);
                }
            }
            let changed = given || shape != rows.shape();
            known.insert(session_id.to_owned(), rows);
            changed
        };
        if changed {
            self.publish_pending_snapshot(session_id, &[]);
        }
    }

    /// The rows as they were read, unless the actor has shown newer ones.
    pub fn show_read_actor_rows(&self, session_id: &str, rows: ActorRows) {
        {
            let known = &mut self.inner.actor_sessions.lock().rows;
            if known.contains_key(session_id) {
                return;
            }
            known.insert(session_id.to_owned(), rows);
        }
        self.publish_pending_snapshot(session_id, &[]);
    }

    /// Whether the rows of the session can be shown. Nobody may show an empty
    /// queue instead of one that could not be read.
    #[must_use]
    pub fn has_actor_rows(&self, session_id: &str) -> bool {
        let actors = self.inner.actor_sessions.lock();
        actors.rows.get(session_id).is_some_and(ActorRows::complete)
    }

    /// The Hub's own queue and drafts, also in the session of an actor.
    #[cfg(test)]
    pub(crate) fn own_rows(&self, session_id: &str) -> (Vec<QueuedMessage>, Vec<QueuedMessage>) {
        let sessions = self.inner.sessions.lock();
        self.stored_queue_and_drafts(session_id, &sessions[session_id])
    }

    /// Queue and drafts of an actor's session, with their texts.
    pub(in crate::core) fn actor_rows(
        &self,
        session_id: &str,
    ) -> Option<(Vec<QueuedMessage>, Vec<QueuedMessage>)> {
        let actors = self.inner.actor_sessions.lock();
        let rows = actors.rows.get(session_id).filter(|rows| rows.complete())?;
        let copy = |rows: &[ActorRow]| rows.iter().map(|row| row.row.clone()).collect();
        Some((copy(&rows.queue), copy(&rows.drafts)))
    }

    /// The prompt that left and of which nobody knows yet whether the agent has it, to
    /// be read only. None without its text: nobody may show an empty one.
    #[must_use]
    pub fn prompt_in_doubt(&self, session_id: &str) -> Option<QueuedMessage> {
        let actors = self.inner.actor_sessions.lock();
        let sent = actors.rows.get(session_id)?.sent.as_ref();
        let sent = sent.filter(|sent| sent.in_doubt && sent.text)?;
        Some(sent.row.clone())
    }

    /// The drafts of an actor's session that a fork may copy.
    pub(in crate::core) fn actor_drafts_for_fork(
        &self,
        session_id: &str,
    ) -> Option<Vec<QueuedMessage>> {
        let actors = self.inner.actor_sessions.lock();
        let rows = actors.rows.get(session_id).filter(|rows| rows.complete())?;
        let free = rows.drafts.iter().filter(|draft| !draft.in_use);
        Some(free.map(|draft| draft.row.clone()).collect())
    }

    /// A draft of an actor's session, and whether a steer or a move has it.
    ///
    /// # Errors
    /// When the rows of the session are not known now.
    pub fn actor_draft(
        &self,
        session_id: &str,
        identity: &str,
    ) -> Result<Option<(QueuedMessage, bool)>, &'static str> {
        let actors = self.inner.actor_sessions.lock();
        let rows = actors.rows.get(session_id).filter(|rows| rows.complete());
        let rows = rows.ok_or("The messages of this session cannot be read now; try again")?;
        let is =
            |row: &&ActorRow| row.row.id == identity || row.row.cmid.as_deref() == Some(identity);
        let draft = rows.drafts.iter().find(is);
        Ok(draft.map(|draft| (draft.row.clone(), draft.in_use)))
    }

    /// A queued message of an actor's session that a client may use up.
    pub(in crate::core) fn actor_queued(
        &self,
        session_id: &str,
        id: &str,
    ) -> Option<QueuedMessage> {
        let actors = self.inner.actor_sessions.lock();
        let rows = actors.rows.get(session_id)?;
        let row = rows.queue.iter().find(|row| row.row.id == id)?;
        let notice = (row.row.cmid.as_deref())
            .is_some_and(crate::agent_model::is_runtime_ledger_notice_cmid);
        (row.text && !row.in_use && !notice).then(|| row.row.clone())
    }

    /// Whether the message `cmid` still waits, nothing is on its way, and nothing
    /// else waits than the rows `carried` over with it.
    pub(in crate::core) fn actor_waits_only_with(
        &self,
        session_id: &str,
        cmid: &str,
        carried: &[String],
    ) -> bool {
        let actors = self.inner.actor_sessions.lock();
        let rows = actors.rows.get(session_id).filter(|rows| rows.complete());
        let Some(rows) = rows.filter(|rows| rows.sent.is_none()) else {
            return false;
        };
        let is = |row: &ActorRow| row.row.cmid.as_deref() == Some(cmid);
        let known = |row: &ActorRow| is(row) || carried.contains(&row.item);
        rows.queue.iter().any(is) && rows.queue.iter().all(|row| known(row) && !row.in_use)
    }

    /// The item that a client means by this ID.
    #[must_use]
    pub fn actor_item(&self, session_id: &str, id: &str) -> String {
        let actors = self.inner.actor_sessions.lock();
        let rows = actors.rows.get(session_id);
        let known = rows.and_then(|rows| {
            let mut rows = rows.queue.iter().chain(&rows.drafts);
            rows.find(|row| row.row.id == id)
        });
        known.map_or_else(|| id.to_owned(), |row| row.item.clone())
    }

    /// Whether this message of the owner is the next one that an actor's session
    /// sends. The rows are those of its last commit, so an edit that is being
    /// stored just now is not seen.
    #[must_use]
    pub fn actor_offers_next(&self, session_id: &str, message: super::WrapUpFollowUp<'_>) -> bool {
        let actors = self.inner.actor_sessions.lock();
        let rows = actors.rows.get(session_id);
        let Some(head) = rows.and_then(|rows| rows.queue.first()) else {
            return false;
        };
        let origin = head.row.origin.as_ref();
        let same = match message {
            super::WrapUpFollowUp::RowId(id) => head.item == id,
            super::WrapUpFollowUp::Cmid(cmid) => head.row.cmid.as_deref() == Some(cmid),
        };
        same && !head.in_use && origin.is_some_and(crate::prompt_origin::DeliveryOrigin::is_owner)
    }

    /// The first prompt that waits in an actor's session, as clients know it.
    #[must_use]
    pub fn first_queued(&self, session_id: &str) -> Option<String> {
        let actors = self.inner.actor_sessions.lock();
        Some(actors.rows.get(session_id)?.queue.first()?.row.id.clone())
    }

    /// Whoever held this item of an actor for editing is gone. The report is
    /// repeated until the actor has it.
    pub fn release_actor_edit(&self, session_id: &str, id: String, epoch: u64) {
        // The Hub may have given it out before the session went to its actor.
        let id = id.strip_prefix(RECOVERY).map_or(id.clone(), str::to_owned);
        self.tell_actor(session_id, session::Command::AbandonEdit { id, epoch });
    }

    /// How a steer of an actor's row ended. Also repeated until the actor has it.
    pub fn settle_actor_steer(&self, session_id: &str, operation: String, delivered: bool) {
        let ended = session::Command::Steered {
            operation,
            delivered,
        };
        self.tell_actor(session_id, ended);
    }

    /// The same, whoever has the queue.
    pub fn release_edit(&self, session_id: &str, id: String, epoch: u64) {
        if self.is_actor_session(session_id) {
            self.release_actor_edit(session_id, id, epoch);
        } else {
            self.release_queue_editing_if_epoch(session_id, &id, epoch);
        }
    }

    /// What clients get of an actor's queue. None if its rows are not known: an
    /// empty value would remove them from the client.
    pub(in crate::core) fn shown_rows(&self, session_id: &str) -> Option<ShownRows> {
        let actors = self.inner.actor_sessions.lock();
        actors.rows.get(session_id)?.shown()
    }

    /// Tell the clients what the actor has. All of it is stored.
    pub(in crate::core) fn publish_actor_rows(&self, session_id: &str, receipts: &[String]) {
        let state = format!("queue:{session_id}");
        let (version, value, confirmed) = {
            let mut reg = self.inner.sync.lock();
            let sessions = self.inner.sessions.lock();
            if !sessions.contains_key(session_id) {
                return;
            }
            let Some(ShownRows {
                value,
                mut confirmed,
            }) = self.shown_rows(session_id)
            else {
                return;
            };
            for cmid in receipts {
                if !confirmed.contains(cmid) {
                    confirmed.push(cmid.clone());
                }
            }
            let entry = reg.entry(state.clone()).or_default();
            entry.version += 1;
            (entry.version, value, confirmed)
        };
        Self::log_queue_change(&state, version, &confirmed);
        self.fanout(Outbound::SyncPatch {
            state,
            version,
            value,
            confirmed,
            resync: false,
        });
    }
}

fn shown(rows: &[ActorRow]) -> Vec<&QueuedMessage> {
    rows.iter().map(|row| &row.row).collect()
}

impl ShownRows {
    fn of(
        queue: &[&QueuedMessage],
        drafts: &[&QueuedMessage],
        editing: Option<&str>,
        editing_token: &Option<String>,
    ) -> Self {
        let rows = queue.iter().chain(drafts);
        let confirmed = rows.filter_map(|row| row.cmid.clone()).collect();
        let value = serde_json::json!({
            "queue": queue,
            "drafts": drafts,
            "editing": editing,
            "editing_token": editing_token,
        });
        Self { value, confirmed }
    }
}

#[cfg(test)]
#[path = "hub_actor_rows_tests.rs"]
mod tests;
