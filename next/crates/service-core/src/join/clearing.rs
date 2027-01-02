//! A person clears the conversation: the next worker starts a new one. A
//! Codex worker cannot forget by itself, so the idle worker ends first, the
//! way automatic hibernation does. Nothing reaches it from the clear on.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) const WAIT: &str =
    "not accepted: the conversation is being cleared, send this again in a moment";

/// Cleared, and the worker with the old conversation has no successor yet.
const OPEN: &str = "SELECT c.session FROM service_cleared c JOIN service_runs r USING(session,epoch) WHERE c.done=0";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_cleared(session TEXT PRIMARY KEY,epoch INTEGER NOT NULL,position INTEGER NOT NULL,done INTEGER NOT NULL) STRICT;",
    )?;
    Ok(())
}

/// The old worker still runs and must get nothing more.
pub(super) fn waits(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(tx.query_row(
        &format!("SELECT EXISTS({OPEN} AND r.exited=0 AND session=?)"),
        [session],
        |r| r.get(0),
    )?)
}

/// What the worker reported before this position is about the old conversation.
pub(super) fn position(tx: &Transaction<'_>, session: &str) -> Result<u64> {
    Ok(tx
        .query_row(
            "SELECT position FROM service_cleared WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// The worker is gone. Its successor gets no conversation to continue.
pub(super) fn forget(tx: &Transaction<'_>, session: &str) -> Result<()> {
    let open: bool = tx.query_row(
        &format!("SELECT EXISTS({OPEN} AND r.exited=1 AND session=?)"),
        [session],
        |r| r.get(0),
    )?;
    if !open {
        return Ok(());
    }
    if let Some(mut view) = machine::view(tx, session)? {
        ensure!(
            view.exited,
            "not accepted: the last worker has no clear end yet, resume the session first"
        );
        view.forget();
        tx.execute(
            "UPDATE link_views SET body=? WHERE session=?",
            (serde_json::to_vec(&view)?, session),
        )?;
    }
    tx.execute(
        "UPDATE service_cleared SET done=1 WHERE session=?",
        [session],
    )?;
    Ok(())
}

impl Joined {
    fn can_clear(&self, reg: &Registration) -> bool {
        self.offers.clear
            && self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Codex)
            && self.host_idle(reg)
    }

    pub(super) fn describe_clear(&self, row: &mut Summary, reg: &Registration) {
        row.clear = self.can_clear(reg).then_some(true);
    }

    /// Workers which only have to end.
    pub(super) fn clearing_workers(&self) -> Result<Vec<String>> {
        let named = |tx: &Transaction<'_>, exited: u64| -> Result<Vec<String>> {
            let mut q = tx.prepare(&format!(
                "{OPEN} AND r.exited=? AND (r.exited=1 OR NOT EXISTS(
 SELECT 1 FROM service_ends e WHERE e.session=r.session AND e.epoch=r.epoch))"
            ))?;
            Ok(q.query_map([exited], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        };
        for session in self.db.read_with(|tx| named(tx, 1))? {
            let done = self.db.write_with(|tx| forget(tx, &session));
            self.apart(&session, "clear", done);
        }
        self.db.read_with(|tx| named(tx, 0))
    }

    pub(super) fn clear_conversation(
        &self,
        caller: &Principal,
        q: &ClearConversation,
        order: Option<&control::Order>,
    ) -> Result<Response> {
        let s = &q.session;
        self.check_person(caller, s)?;
        self.still_open(s, &q.operation)?;
        ensure!(
            self.can_clear(&self.registration(s)?),
            "not accepted: clearing the conversation is not available"
        );
        let prior = self.db.read(&key(s), None)?.context("unknown session")?;
        let state: Value = serde_json::from_str(&prior.proposal.state)?;
        let by = order.map(control::Order::by);
        let by = by.as_ref().unwrap_or(caller);
        self.store_once(by, ("clear_conversation", &q.operation, s), q, |tx| {
            let epoch: Option<u64> = tx
                .query_row(
                    "SELECT epoch FROM service_runs r WHERE session=?1
 AND (SELECT max(revision) FROM log WHERE actor=?2)=?3
 AND NOT EXISTS(SELECT 1 FROM service_idle_queue q WHERE q.session=r.session)",
                    (s, key(s), prior.expected_rev + 1),
                    |r| r.get(0),
                )
                .optional()?;
            let epoch = epoch.context(BUSY)?;
            ensure!(
                matches!(state["cursor"]["phase"].as_str(), Some("ready" | "cold")),
                "not accepted: a turn is running or starting, wait or stop it first"
            );
            self.check_rest(tx, s, &state["cursor"])?;
            ensure!(!waits(tx, s)?, WAIT);
            let now = (self.now)();
            let stream = format!("cleared:{}", q.operation);
            let marker = json!({"type":"runtime","frame":{"type":"worker_event","session_id":s,
                "worker_epoch":stream,"runtime_seq":1,"event":{"event":"update",
                "update":{"sessionUpdate":"context_cleared","at":now}}}});
            let log = transcript::Stream::new(s, &stream)?;
            log.receive(tx, marker.to_string())?;
            let event = log.next(tx)?.context("missing marker")?;
            reads::advance(tx, s, &stream, &event, now)?;
            tx.execute(
                "INSERT OR REPLACE INTO service_cleared
 SELECT ?1,?2,max(position),0 FROM service_frames WHERE session=?1",
                (s, epoch),
            )?;
            if let Some(view) = machine::view(tx, s)? {
                self.note_cleared(tx, s, &view)?;
            }
            forget(tx, s)?;
            control::Order::also(order, tx, self, s)
        })
    }
}
