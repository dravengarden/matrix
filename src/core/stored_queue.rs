//! What the app may show of a session's queue and drafts.
//!
//! The Hub changes its rows first and then sends them to the Store. Until they
//! are there the app keeps seeing the rows that are stored: it gets no receipt
//! for a new message, an edit or a removal, and a new prompt does not go to the
//! dispatcher. The app shows such a message as "sending".
//!
//! Each save carries a ticket. The store writer says on it that the rows are
//! stored, or that they were refused and never will be. A ticket that is dropped
//! without a word means that nobody knows, and the same rows are saved again.
//! Only a refusal is a failure: the new messages leave the queue, before anyone
//! hears of it, and go back to the person as not sent.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;

use super::hub_managed_calls::{NoticeClaims, PendingSave};
use super::{
    CommandOutcome, DispatchReq, Hub, Outbound, QueuedMessage, Session, hub_actor_sessions,
    settings_keys,
};

/// First and longest delay before rows are saved again.
const SAVE_AGAIN: (Duration, Duration) = (Duration::from_millis(250), Duration::from_secs(15));
/// Message IDs of removed rows that one session remembers.
const REMOVED: usize = 64;

pub const NOT_STORED: &str =
    "This message could not be stored, so it was not sent. Your text is kept here.";

const EDIT_NOT_STORED: &str =
    "This edit could not be stored. The message is as it was before, and your edit is kept here.";
const AN_EDIT_NOT_STORED: &str =
    "An edit of a message could not be stored. The message is as it was before.";

#[derive(Debug)]
enum Outcome {
    Stored,
    Refused(String),
    Unknown,
}

type Told = (String, u64, Outcome);

/// Goes with one save to the store writer.
#[derive(Clone)]
pub struct SaveTicket(Arc<Ticket>);

struct Ticket {
    session_id: String,
    number: u64,
    /// Taken by the first word.
    tell: parking_lot::Mutex<Option<mpsc::UnboundedSender<Told>>>,
    /// An attempt ended without an answer, so it may have been stored.
    unclear: AtomicBool,
}

impl Ticket {
    fn tell(&self, outcome: Outcome) {
        if let Some(tell) = self.tell.lock().take() {
            // Without a listener the Controller is stopping.
            let _ = tell.send((self.session_id.clone(), self.number, outcome));
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.tell(Outcome::Unknown);
    }
}

impl SaveTicket {
    pub fn stored(&self) {
        self.0.tell(Outcome::Stored);
    }

    /// An attempt failed in a way that does not say whether it was stored.
    pub fn unclear(&self) {
        self.0.unclear.store(true, Ordering::Relaxed);
    }

    /// The rows are not in the Store and will not get there.
    pub fn refused(&self, reason: &str) {
        self.0.tell(if self.0.unclear.load(Ordering::Relaxed) {
            Outcome::Unknown
        } else {
            Outcome::Refused(reason.to_owned())
        });
    }
}

impl std::fmt::Debug for SaveTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SaveTicket({})", self.0.number)
    }
}

#[derive(Default, Clone)]
struct Rows {
    queue: Vec<QueuedMessage>,
    drafts: Vec<QueuedMessage>,
    /// The prompt that is leaving, of which the save has a copy.
    leaving: Option<String>,
}

impl Rows {
    fn of(s: &Session) -> Arc<Self> {
        Arc::new(Self {
            queue: s.queue.clone(),
            drafts: s.drafts.clone(),
            leaving: s
                .durable_handoff_head
                .as_ref()
                .and_then(|(_, row)| row.cmid.clone()),
        })
    }

    fn has(&self, cmid: &str) -> bool {
        let mut rows = self.queue.iter().chain(&self.drafts);
        rows.any(|row| row.cmid.as_deref() == Some(cmid))
    }

    fn row(&self, id: &str) -> Option<&QueuedMessage> {
        self.queue
            .iter()
            .chain(&self.drafts)
            .find(|row| row.id == id)
    }

    /// Whether a Controller that starts from these rows has the message.
    fn keep(&self, cmid: &str) -> bool {
        self.has(cmid) || self.leaving.as_deref() == Some(cmid)
    }
}

/// An edit that the person waits for.
struct Edit {
    row: String,
    text: String,
    content: Vec<serde_json::Value>,
    /// The ID of the edit itself, by which the client knows it.
    cmid: String,
    /// The number of a save with it that may or may not be in the Store.
    uncertain: Option<u64>,
    /// The Store does not take it, and the row is as before.
    refused: bool,
}

impl Edit {
    fn is_in(&self, rows: &Rows) -> bool {
        let row = rows.row(&self.row);
        row.is_some_and(|row| row.text == self.text && row.content == self.content)
    }
}

type Editing = (Option<String>, Option<String>);

#[derive(Default)]
struct Saves {
    /// The rows in the Store, as far as the writer has said.
    stored: Arc<Rows>,
    under_way: VecDeque<(u64, Arc<Rows>)>,
    last: u64,
    failures: u32,
    /// Receipts that wait for the rows.
    receipts: Vec<String>,
    /// Prompts that wait for the save with this number, or a later one.
    prompts: Vec<(u64, DispatchReq)>,
    editing: Editing,
    /// New messages of a save that may or may not be in the Store, with its
    /// number. A later save that is stored settles them.
    uncertain: HashMap<String, u64>,
    /// Messages that left the queue unsent, until that is certain.
    unsent: Vec<String>,
    edits: Vec<Edit>,
}

impl Saves {
    /// The refused edits that no save can bring back after a restart.
    fn certainly_refused_edits(&mut self) -> Vec<String> {
        let (stored, under_way) = (&self.stored, &self.under_way);
        let certain = self.edits.extract_if(.., |edit| {
            edit.refused
                && edit.uncertain.is_none()
                && !edit.is_in(stored)
                && !under_way.iter().any(|(_, rows)| edit.is_in(rows))
        });
        certain.map(|edit| edit.cmid).collect()
    }

    /// The unsent messages that no save can bring back after a restart.
    fn certainly_unsent(&mut self) -> Vec<String> {
        let (stored, under_way) = (&self.stored, &self.under_way);
        let uncertain = &self.uncertain;
        let certain = self.unsent.extract_if(.., |id| {
            !stored.keep(id)
                && !uncertain.contains_key(id)
                && !under_way.iter().any(|(_, rows)| rows.keep(id))
        });
        certain.collect()
    }
}

#[derive(Default)]
pub(super) struct StoredQueues {
    /// Set once somebody listens. Before that every row counts as stored.
    tell: Option<mpsc::UnboundedSender<Told>>,
    sessions: HashMap<String, Saves>,
}

/// Whether rows of `s` are not on record as stored.
fn is_unsaved(claims: &NoticeClaims, saves: &Saves, session_id: &str) -> bool {
    !saves.under_way.is_empty()
        || claims.refused_pending_saves.contains(session_id)
        || is_deferred(claims, session_id)
}

/// Whether a save waits behind a commit of the queue, and has no ticket yet.
fn is_deferred(claims: &NoticeClaims, session_id: &str) -> bool {
    let commit = claims.in_flight_pending_commits.get(session_id);
    commit.is_some_and(|deferred| deferred.dirty)
}

fn patch_value(rows: &Rows, s: &Session, unsaved: bool) -> serde_json::Value {
    let mut value = serde_json::json!({
        "queue": &rows.queue,
        "drafts": &rows.drafts,
        "editing": &s.editing,
        "editing_token": &s.editing_token,
    });
    if unsaved {
        // What has no receipt yet may still be stored, and then run.
        value["saving"] = true.into();
    }
    value
}

impl Hub {
    /// Let only stored rows out from now on. The returned task has to run as
    /// long as the store writer does.
    pub fn show_stored_rows_only(&self) -> impl Future<Output = ()> + Send + use<> {
        let (tell, mut told) = mpsc::unbounded_channel::<Told>();
        self.inner.stored_queues.lock().tell = Some(tell);
        self.take_rows_as_stored();
        let hub = Arc::downgrade(&self.inner);
        async move {
            while let Some((session_id, number, outcome)) = told.recv().await {
                let Some(inner) = hub.upgrade() else {
                    return;
                };
                Self { inner }.save_ended(&session_id, number, outcome);
            }
        }
    }

    /// The rows that were just read from the Store.
    pub(super) fn take_rows_as_stored(&self) {
        let sessions = self.inner.sessions.lock();
        let mut queues = self.inner.stored_queues.lock();
        for (id, s) in sessions.iter() {
            queues.sessions.entry(id.clone()).or_default().stored = Rows::of(s);
        }
    }

    /// The sync states of a session die with it. Their dedupe sets must not keep
    /// growing for ids no client can replay any more.
    pub(super) fn forget_sync_states(&self, session_id: &str) {
        let mut sync = self.inner.sync.lock();
        sync.remove(&format!("queue:{session_id}"));
        sync.remove(&format!("mobile-review:{session_id}"));
        drop(sync);
        self.forget_stored_rows(session_id);
    }

    pub(super) fn forget_stored_rows(&self, session_id: &str) {
        let forgotten = self.inner.stored_queues.lock().sessions.remove(session_id);
        // Its prompts take the session lock when they are dropped.
        drop(forgotten);
    }

    /// For the save of the rows that `s` has now.
    pub(super) fn save_ticket(&self, session_id: &str, s: &Session) -> Option<SaveTicket> {
        let mut queues = self.inner.stored_queues.lock();
        let tell = queues.tell.clone()?;
        let saves = queues.sessions.entry(session_id.to_owned()).or_default();
        saves.last += 1;
        let rows = Rows::of(s);
        // The person sent it again before anyone said that it was unsent.
        saves.unsent.retain(|id| !rows.keep(id));
        saves.under_way.push_back((saves.last, rows));
        Some(SaveTicket(Arc::new(Ticket {
            session_id: session_id.to_owned(),
            number: saves.last,
            tell: parking_lot::Mutex::new(Some(tell)),
            unclear: AtomicBool::new(false),
        })))
    }

    /// Give `req` back if it can go to the dispatcher now. A prompt whose own
    /// row is not stored waits for that.
    pub(super) fn wait_until_stored(&self, req: DispatchReq) -> Option<DispatchReq> {
        let sessions = self.inner.sessions.lock();
        let claims = self.inner.notice_claims.lock();
        let mut queues = self.inner.stored_queues.lock();
        let copied = sessions.get(&req.session_id).is_some_and(|s| {
            let copy = s.durable_handoff_head.as_ref();
            copy.is_some_and(|(epoch, _)| *epoch == req.ownership.epoch())
        });
        if !copied || queues.tell.is_none() {
            return Some(req);
        }
        let Some(saves) = queues.sessions.get_mut(&req.session_id) else {
            return Some(req);
        };
        let known = req.cmid.as_deref().is_some_and(|id| saves.stored.keep(id));
        if known || !is_unsaved(&claims, saves, &req.session_id) {
            return Some(req);
        }
        let next = is_deferred(&claims, &req.session_id) || saves.under_way.is_empty();
        saves.prompts.push((saves.last + u64::from(next), req));
        None
    }

    fn save_ended(&self, session_id: &str, number: u64, outcome: Outcome) {
        match outcome {
            Outcome::Stored => {
                {
                    let mut queues = self.inner.stored_queues.lock();
                    let Some(saves) = queues.sessions.get_mut(session_id) else {
                        return;
                    };
                    // Every save has all rows, so an older one does not matter.
                    while let Some((_, rows)) =
                        saves.under_way.pop_front_if(|(one, _)| *one <= number)
                    {
                        saves.stored = rows;
                    }
                    saves.failures = 0;
                    saves.uncertain.retain(|_, save| *save > number);
                    for edit in &mut saves.edits {
                        edit.uncertain = edit.uncertain.filter(|save| *save > number);
                    }
                    let (stored, last) = (&saves.stored, saves.under_way.is_empty());
                    saves
                        .edits
                        .retain(|edit| edit.refused || !(last || edit.is_in(stored)));
                }
                self.tell_unsent(session_id);
                self.publish_stored_rows(session_id, &[], true);
                self.release_stored_prompts(session_id, number);
            }
            Outcome::Refused(reason) => {
                tracing::error!(
                    session = session_id,
                    reason,
                    "the Store refused queued rows"
                );
                self.take_back_unstored(session_id, number);
                self.save_again(session_id, number);
                self.tell_unsent(session_id);
            }
            Outcome::Unknown => {
                self.note_uncertain(session_id, number);
                self.save_again(session_id, number);
            }
        }
    }

    fn note_uncertain(&self, session_id: &str, number: u64) {
        let mut queues = self.inner.stored_queues.lock();
        let Some(saves) = queues.sessions.get_mut(session_id) else {
            return;
        };
        let Some((_, rows)) = saves.under_way.iter().find(|(one, _)| *one == number) else {
            return;
        };
        let cmids = Self::cmids_of(&rows.queue, &rows.drafts);
        let new = cmids.into_iter().chain(rows.leaving.clone());
        let new = new.filter(|id| !saves.stored.keep(id));
        for edit in saves.edits.iter_mut().filter(|edit| edit.is_in(rows)) {
            edit.uncertain = Some(number);
        }
        saves.uncertain.extend(new.map(|id| (id, number)));
    }

    fn tell_unsent(&self, session_id: &str) {
        let (unsent, edits) = {
            let mut queues = self.inner.stored_queues.lock();
            let Some(saves) = queues.sessions.get_mut(session_id) else {
                return;
            };
            (saves.certainly_unsent(), saves.certainly_refused_edits())
        };
        for cmid in unsent {
            self.command_result(session_id, &cmid, CommandOutcome::Rejected, NOT_STORED);
        }
        for cmid in edits {
            self.command_result(session_id, &cmid, CommandOutcome::Rejected, EDIT_NOT_STORED);
        }
    }

    /// The person edits a row, and `cmid` is the ID of the edit: if the Store
    /// refuses it, the client is told under that ID. Call it before the edit.
    pub fn expect_edit(
        &self,
        session_id: &str,
        row: &str,
        text: &str,
        content: &[serde_json::Value],
        cmid: Option<&str>,
    ) {
        let mut queues = self.inner.stored_queues.lock();
        let Some(cmid) = cmid.filter(|_| queues.tell.is_some()) else {
            return;
        };
        let saves = queues.sessions.entry(session_id.to_owned()).or_default();
        saves.edits.retain(|edit| edit.cmid != cmid);
        saves.edits.push(Edit {
            row: row.to_owned(),
            text: text.to_owned(),
            content: content.to_vec(),
            cmid: cmid.to_owned(),
            uncertain: None,
            refused: false,
        });
    }

    /// Give the rows of `s` whose edit was refused the text that is stored.
    /// Returns whether there were any, and whether one of them has no client
    /// that waits for it.
    fn undo_refused_edits(s: &mut Session, saves: &mut Saves, refused: &Rows) -> (bool, bool) {
        let (mut undone, mut unknown) = (false, false);
        for row in s.queue.iter_mut().chain(&mut s.drafts) {
            let same =
                |a: &QueuedMessage, b: &QueuedMessage| a.text == b.text && a.content == b.content;
            let (Some(stored), Some(edited)) = (saves.stored.row(&row.id), refused.row(&row.id))
            else {
                continue;
            };
            // A later edit is in a later save, which has its own answer.
            if same(stored, edited) || !same(row, edited) {
                continue;
            }
            let mut waiting = saves.edits.iter_mut().filter(|edit| edit.is_in(refused));
            let waiting = waiting.find(|edit| edit.row == row.id);
            unknown |= waiting.is_none();
            if let Some(edit) = waiting {
                edit.refused = true;
            }
            *row = stored.clone();
            undone = true;
        }
        (undone, unknown)
    }

    fn release_stored_prompts(&self, session_id: &str, number: u64) {
        let ready: Vec<_> = {
            let mut queues = self.inner.stored_queues.lock();
            let Some(saves) = queues.sessions.get_mut(session_id) else {
                return;
            };
            let ready = saves.prompts.extract_if(.., |(one, _)| *one <= number);
            ready.map(|(_, req)| req).collect()
        };
        for req in ready {
            self.send_dispatch(req);
        }
    }

    /// The rows have to be saved again, unless a later save has them.
    fn save_again(&self, session_id: &str, number: u64) {
        let delay = {
            let mut queues = self.inner.stored_queues.lock();
            let Some(saves) = queues.sessions.get_mut(session_id) else {
                return;
            };
            if saves.last > number {
                saves.under_way.retain(|(one, _)| *one != number);
                return;
            }
            let (first, longest) = SAVE_AGAIN;
            let delay = first.saturating_mul(1 << saves.failures.min(16));
            saves.failures = saves.failures.saturating_add(1);
            delay.min(longest)
        };
        let (hub, id) = (Arc::downgrade(&self.inner), session_id.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            if let Some(inner) = hub.upgrade() {
                Self { inner }.repeat_save(&id, number);
            }
        });
    }

    fn repeat_save(&self, session_id: &str, number: u64) {
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(session_id) else {
            return;
        };
        let last = {
            let queues = self.inner.stored_queues.lock();
            queues.sessions.get(session_id).map(|saves| saves.last)
        };
        // Otherwise it was saved again meanwhile.
        if last == Some(number) {
            self.save_pending_locked(session_id, s, PendingSave::default());
            let mut queues = self.inner.stored_queues.lock();
            if let Some(saves) = queues.sessions.get_mut(session_id)
                && saves.last > number
            {
                saves.under_way.retain(|(one, _)| *one != number);
            }
        }
    }

    /// The Store will not take the rows of this save. Its new messages may not
    /// leave later, so they go before the person hears that they were not sent.
    /// An edited row stays, as it is stored.
    fn take_back_unstored(&self, session_id: &str, number: u64) {
        let mut unsent = Vec::new();
        let (taken, kept, unknown_edit): (Vec<_>, Vec<_>, bool) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let mut queues = self.inner.stored_queues.lock();
            let Some(saves) = queues.sessions.get_mut(session_id) else {
                return;
            };
            let refused = saves.under_way.iter().find(|(one, _)| *one == number);
            let Some((_, refused)) = refused.cloned() else {
                return;
            };
            let (undone, unknown_edit) = Self::undo_refused_edits(s, saves, &refused);
            let stored = saves.stored.clone();
            let is_new = |cmid: &str| Self::is_authored_cmid(cmid) && !stored.keep(cmid);
            let prompts = saves.prompts.extract_if(.., |(one, _)| *one <= number);
            let prompts: Vec<_> = prompts.map(|(_, req)| req).collect();
            drop(queues);
            let (taken, kept): (Vec<DispatchReq>, _) = prompts
                .into_iter()
                .partition(|req: &DispatchReq| req.cmid.as_deref().is_some_and(is_new));
            for req in &taken {
                let epoch = Some(req.ownership.epoch());
                Self::clear_durable_handoff_head_if_matching(s, epoch);
                Self::release_matching_in_flight_guard(s, req.cmid.as_deref(), epoch);
                unsent.extend(req.cmid.clone());
            }
            let mut keep = |row: &QueuedMessage| {
                let new = row.cmid.as_ref();
                let new = new.filter(|id| refused.has(id) && is_new(id));
                unsent.extend(new.cloned());
                new.is_none()
            };
            s.queue.retain(&mut keep);
            s.drafts.retain(&mut keep);
            if undone || !unsent.is_empty() {
                let mut queues = self.inner.stored_queues.lock();
                if let Some(saves) = queues.sessions.get_mut(session_id) {
                    saves.unsent.append(&mut unsent);
                }
                drop(queues);
                self.save_pending_locked(session_id, s, PendingSave::default());
            }
            (taken, kept, unknown_edit)
        };
        // They take the session lock when they are dropped.
        drop(taken);
        for req in kept {
            self.return_to_queue(req);
        }
        if unknown_edit {
            self.broadcast_error(Some(session_id.to_owned()), AN_EDIT_NOT_STORED.to_owned());
        }
    }

    /// Tell the clients what is stored of the queue. `receipts` name messages
    /// that are settled in this session. One whose row is not stored yet gets
    /// its receipt with the row.
    pub(in crate::core) fn publish_pending_snapshot(&self, session_id: &str, receipts: &[String]) {
        self.publish_stored_rows(session_id, receipts, false);
    }

    fn publish_stored_rows(&self, session_id: &str, receipts: &[String], news: bool) {
        if self.actor_has_rows(session_id) {
            self.publish_actor_rows(session_id, receipts);
            return;
        }
        let state = format!("queue:{session_id}");
        let mut freed = Vec::new();
        let (version, value, confirmed) = {
            let mut reg = self.inner.sync.lock();
            let sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get(session_id) else {
                return;
            };
            if self.actor_has_rows(session_id) {
                return;
            }
            let claims = self.inner.notice_claims.lock();
            let mut queues = self.inner.stored_queues.lock();
            let listening = queues.tell.is_some();
            let saves = queues.sessions.entry(session_id.to_owned()).or_default();
            let unsaved = listening && is_unsaved(&claims, saves, session_id);
            if !unsaved {
                // A commit of its own may have changed them, without a ticket.
                saves.stored = Rows::of(s);
                freed.extend(saves.prompts.drain(..).map(|(_, req)| req));
            }
            saves.receipts.extend_from_slice(receipts);
            let waits = |cmid: &String| {
                let mut rows = s.queue.iter().chain(&s.drafts);
                unsaved
                    && !saves.stored.has(cmid)
                    && rows.any(|row| row.cmid.as_ref() == Some(cmid))
            };
            let ready: Vec<_> = saves.receipts.extract_if(.., |id| !waits(id)).collect();
            let editing = (s.editing.clone(), s.editing_token.clone());
            if unsaved && !news && ready.is_empty() && editing == saves.editing {
                // They come when they are stored.
                return;
            }
            saves.editing = editing;
            let rows = &saves.stored;
            let mut confirmed = Self::cmids_of(&rows.queue, &rows.drafts);
            for cmid in ready {
                if !confirmed.contains(&cmid) {
                    confirmed.push(cmid);
                }
            }
            let entry = reg.entry(state.clone()).or_default();
            entry.version += 1;
            (entry.version, patch_value(rows, s, unsaved), confirmed)
        };
        Self::log_queue_change(&state, version, &confirmed);
        self.fanout(Outbound::SyncPatch {
            state,
            version,
            value,
            confirmed,
            resync: false,
        });
        for req in freed {
            self.send_dispatch(req);
        }
    }

    /// The stored rows of `s`, and whether it has others that are not.
    fn stored_rows(&self, session_id: &str, s: &Session) -> (Arc<Rows>, bool) {
        let claims = self.inner.notice_claims.lock();
        let queues = self.inner.stored_queues.lock();
        let saves = queues.sessions.get(session_id);
        match saves.filter(|saves| is_unsaved(&claims, saves, session_id)) {
            Some(saves) if queues.tell.is_some() => (saves.stored.clone(), true),
            _ => (Rows::of(s), false),
        }
    }

    /// Whether the Store may not have the rows as they are here.
    pub(super) fn has_unsaved_rows(&self, session_id: &str) -> bool {
        let claims = self.inner.notice_claims.lock();
        let queues = self.inner.stored_queues.lock();
        let saves = queues.sessions.get(session_id);
        is_deferred(&claims, session_id)
            || claims.refused_pending_saves.contains(session_id)
            || saves.is_some_and(|saves| is_unsaved(&claims, saves, session_id))
    }

    // A later edit can already be waiting on the pair. Publish the drafts
    // that actually committed until that edit has its own receipt.
    pub(super) fn record_moved_drafts(&self, pair: [(&str, Vec<QueuedMessage>); 2]) {
        let mut queues = self.inner.stored_queues.lock();
        for (sid, drafts) in pair {
            let saves = queues.sessions.entry(sid.to_owned()).or_default();
            Arc::make_mut(&mut saves.stored).drafts = drafts;
        }
    }

    pub(super) fn stored_queue_and_drafts(
        &self,
        session_id: &str,
        s: &Session,
    ) -> (Vec<QueuedMessage>, Vec<QueuedMessage>) {
        let (rows, _) = self.stored_rows(session_id, s);
        (rows.queue.clone(), rows.drafts.clone())
    }

    /// A resync `SyncPatch` for one session's queue+drafts state — `resync: true`
    /// so a (re)connecting client adopts it as ground truth. Confirmed = the cmids
    /// present in the value, so any optimistic add that landed while the client was
    /// away is dropped from its pending. `None` for an unknown session, and for one
    /// whose actor's rows are not known: an empty value would remove them from the client.
    #[must_use]
    pub fn queue_resync(&self, session_id: &str) -> Option<Outbound> {
        self.queue_resync_for(session_id, |_| true)
    }

    /// Check the captured row against the owner under the same lock as the queue.
    pub fn queue_resync_for(
        &self,
        session_id: &str,
        visible: impl FnOnce(&super::SessionMeta) -> bool,
    ) -> Option<Outbound> {
        let state = format!("queue:{session_id}");
        let reg = self.inner.sync.lock();
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        if !visible(&s.meta) {
            return None;
        }
        let version = reg.get(&state).map_or(0, |e| e.version);
        if self.actor_has_rows(session_id) {
            let hub_actor_sessions::ShownRows { value, confirmed } = self.shown_rows(session_id)?;
            return Some(Outbound::SyncPatch {
                state,
                version,
                value,
                confirmed,
                resync: true,
            });
        }
        let (rows, unsaved) = self.stored_rows(session_id, s);
        Some(Outbound::SyncPatch {
            state,
            version,
            value: patch_value(&rows, s, unsaved),
            confirmed: Self::cmids_of(&rows.queue, &rows.drafts),
            resync: true,
        })
    }

    /// Note the rows of `before` that `s` has no more.
    pub(super) fn note_gone(&self, session_id: &str, s: &Session, before: &[QueuedMessage]) {
        let rows = || s.queue.iter().chain(&s.drafts);
        let gone = before
            .iter()
            .filter(|old| old.cmid.is_some() && !rows().any(|row| row.cmid == old.cmid));
        let gone: Vec<_> = gone.cloned().collect();
        self.note_removed(session_id, &gone);
    }

    /// The person removed these rows from the queue. A client that did not hear
    /// that they had arrived may send them once more, also after a restart.
    pub(super) fn note_removed(&self, session_id: &str, rows: &[QueuedMessage]) {
        let removed = rows.iter().filter_map(|row| row.cmid.clone());
        let removed: Vec<_> = removed.filter(|id| Self::is_authored_cmid(id)).collect();
        if removed.is_empty() {
            return;
        }
        let mut known = self.removed_prompts(session_id);
        known.retain(|id| !removed.contains(id));
        known.extend(removed);
        let surplus = known.len().saturating_sub(REMOVED);
        known.drain(..surplus);
        self.set_setting(removed_key(session_id), serde_json::json!(known));
    }

    fn removed_prompts(&self, session_id: &str) -> Vec<String> {
        let known = self.setting(&removed_key(session_id));
        known
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    /// Whether the message arrived before and the person removed it.
    pub(super) fn was_removed(&self, session_id: &str, cmid: &str) -> bool {
        Self::is_authored_cmid(cmid) && self.removed_prompts(session_id).iter().any(|id| id == cmid)
    }
}

fn removed_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        settings_keys::SESSION_REMOVED_PROMPTS_PREFIX
    )
}

#[cfg(test)]
#[path = "stored_queue_tests.rs"]
mod tests;
