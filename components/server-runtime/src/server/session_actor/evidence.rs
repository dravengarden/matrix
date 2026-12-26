//! After a start: what an earlier process left open with the actors of
//! sessions. Its reports may be lost, and the prompts it sent may have arrived
//! or not. Once the Machine has told what it knows, each actor hears what the
//! Hub sees of its worker, and a prompt that is still open is looked for in the
//! transcript: it arrived, or it becomes a draft that only a person can send.
//! Nothing is sent from here. An uncertain prompt of this process ends the same
//! way.
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use tokio::{
    sync::oneshot,
    time::{Instant, timeout},
};

use crate::{
    core::{ActorWay, HandoffOwner, Hub, SessionMeta, is_attempt_cmid},
    matrix_session_rules::{Status, session::Stage},
    remote_runtime::RemoteRuntime,
    runtime_router::RuntimeRouter,
    server::startup_tasks::{
        absent_workers::ABSENCE_LIMIT,
        lost_handoffs::{echoed, owner},
    },
    store::Store,
};

/// Between two looks while something is open.
const AGAIN: Duration = Duration::from_secs(5);
/// How long an unreadable transcript is left alone.
const UNREADABLE: Duration = Duration::from_secs(60);
/// For the ledger to store what was found. What it has not taken by then is
/// looked for again.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Evidence {
    /// Sessions whose actor knows what the Hub sees of its worker.
    compared: HashSet<String>,
    /// The message IDs of drafts that the transcript did not have, by session.
    absent: HashMap<String, HashSet<String>>,
    unreadable: HashMap<String, Instant>,
    missing: Missing,
}

type Seen = (u64, Option<u64>);

/// Since when the connected Machine has had no worker for a prompt, by session.
#[derive(Default)]
struct Missing {
    /// A worker can come back later than its Machine.
    limit: Duration,
    /// With the number of the prompt and the revision of the session's status.
    since: HashMap<String, (Seen, Instant)>,
}

impl Missing {
    /// Whether it has been missing for long enough at `now`. Any other look at the
    /// session has to [`Self::end`] it.
    fn long(&mut self, session: &str, seen: Seen, now: Instant) -> bool {
        let since = self.since.entry(session.to_owned());
        let since = since.or_insert((seen, now));
        if since.0 != seen {
            *since = (seen, now);
        }
        now.duration_since(since.1) >= self.limit
    }

    fn end(&mut self, session: &str) {
        self.since.remove(session);
    }
}

/// What to look at.
pub struct Sources<'a> {
    pub hub: &'a Hub,
    pub store: Option<&'a Store>,
    pub router: &'a RuntimeRouter,
}

async fn stored(heard: oneshot::Receiver<()>) -> bool {
    matches!(timeout(PATIENCE, heard).await, Ok(Ok(())))
}

impl Evidence {
    /// A worker that its Machine does not have counts as gone after `limit`. Without
    /// one it does at once.
    #[must_use]
    pub fn after(limit: Duration) -> Self {
        let mut evidence = Self::default();
        evidence.missing.limit = limit;
        evidence
    }

    /// Settle what can be decided. True when everything is. `settled`: what the
    /// Machine reports now is all it has.
    pub async fn settle(&mut self, from: &Sources<'_>, settled: impl Fn(&str) -> bool) -> bool {
        let sessions = from.hub.actor_sessions();
        self.compared.retain(|id| sessions.contains(id));
        self.unreadable.retain(|id, _| sessions.contains(id));
        self.absent.retain(|id, _| sessions.contains(id));
        self.missing.since.retain(|id, _| sessions.contains(id));
        let mut done = true;
        for id in sessions {
            let Some(info) = from.hub.session_info(&id) else {
                continue;
            };
            done &= self.settle_one(from, &info.meta, &settled).await;
        }
        done
    }

    /// Until the Controller stops. An uncertain prompt can come at any time.
    pub async fn run(
        mut self,
        from: Sources<'_>,
        settled: impl Fn(&str) -> bool,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) {
        self.missing.limit = ABSENCE_LIMIT;
        while tokio::time::timeout(AGAIN, shutdown.wait_for(|stop| *stop))
            .await
            .is_err()
        {
            self.settle(&from, &settled).await;
        }
    }

    async fn settle_one(
        &mut self,
        from: &Sources<'_>,
        session: &SessionMeta,
        settled: &impl Fn(&str) -> bool,
    ) -> bool {
        let (hub, id) = (from.hub, session.id.as_str());
        if !settled(&session.machine_id)
            || hub.session_runtime_reconciliation_pending(id)
            || hub.misses_output(id)
        {
            self.missing.end(id);
            return false;
        }
        let Some(view) = hub.actor_view(id) else {
            return false;
        };
        self.withdraw_shown(from, id, &view.sought).await;
        let compared = self.compared.contains(id);
        let open = view.way.filter(|way| match way.stage {
            // The lane still decides about it.
            Stage::Leaving => false,
            // Its turn is over, and no agent has shown it.
            Stage::Delivered if !view.taken => true,
            Stage::Delivered => {
                Self::left(from, session, settled, way).unwrap_or(!compared && !hub.holds_slot(id))
            }
            Stage::Unconfirmed => true,
        });
        let mut done = true;
        if open.is_none() {
            self.missing.end(id);
        }
        if let Some(way) = open {
            // An end that was heard needs no proof that the worker is gone. When the Hub
            // gives a turn up, it has heard nothing.
            let ended = way.stage == Stage::Delivered
                && !view.taken
                && view.status != Some(Status::Interrupted);
            done = self.look_for(from, session, settled, &way, ended).await;
            if !done && view.taken && way.stage == Stage::Delivered {
                return false;
            }
        }
        if !compared {
            if !hub.compare_actor(id) {
                return false;
            }
            self.compared.insert(id.to_owned());
        }
        done & self.settle_records(from, session, settled).await
    }

    /// Whether its worker or the Machine's connection may still show a prompt.
    fn waits(from: &Sources<'_>, session: &SessionMeta, settled: &impl Fn(&str) -> bool) -> bool {
        let runtime = from.router.runtime(&session.machine_id);
        from.hub.holds_slot(&session.id)
            || from.hub.misses_output(&session.id)
            || runtime.is_some_and(|runtime| runtime.has_pending_prompt(&session.id))
            || owner(from.router, settled, session).may_have_any()
    }

    /// Whether the Machine has no worker for the session, as opposed to one without a
    /// turn. None: nobody can tell, because the Machine is away or about to start one.
    fn misses(
        from: &Sources<'_>,
        session: &SessionMeta,
        settled: &impl Fn(&str) -> bool,
    ) -> Option<bool> {
        match owner(from.router, settled, session) {
            HandoffOwner::Unknown => None,
            HandoffOwner::Reported(_) => Some(false),
            // One of this process has no Machine that could tell.
            HandoffOwner::Gone if session.machine_id == "local" => Some(false),
            HandoffOwner::Gone => {
                // One that is away for however long proves nothing.
                let runtime = from.router.runtime(&session.machine_id);
                let absent = |runtime: &RemoteRuntime| {
                    runtime.connected() && runtime.worker_absent(&session.id)
                };
                runtime
                    .is_some_and(|runtime| absent(&runtime))
                    .then_some(true)
            }
        }
    }

    /// Whether the worker that had this very prompt is gone, with nothing more to
    /// come from it. None: no worker of this process is known to have left it. The
    /// turn of the prompt can still seem to run then. It can come back with the prompt.
    fn left(
        from: &Sources<'_>,
        session: &SessionMeta,
        settled: &impl Fn(&str) -> bool,
        way: &ActorWay,
    ) -> Option<bool> {
        let lost = from.hub.lost_actor_handoffs(&session.id);
        let lost = (lost.iter()).find(|lost| lost.is_left() && lost.is_attempt(&way.sought))?;
        let owner = owner(from.router, settled, session);
        Some(!owner.may_have_any() && !from.hub.lost_handoff_waits(lost, &owner))
    }

    /// The message IDs under which an echo would be that of this prompt. Its own
    /// can belong to another one, which the transcript shows as well.
    async fn its_ids(
        from: &Sources<'_>,
        session: &str,
        way: &ActorWay,
    ) -> anyhow::Result<Vec<String>> {
        if let Some(cmid) = from.hub.left_exactly_as(session, way) {
            return Ok(vec![cmid]);
        }
        let mut ids = Vec::new();
        for cmid in &way.sought {
            let known = from.hub.prompt_dispatch_record(session, cmid);
            let sent = match (known, from.store) {
                (None, Some(store)) => store.prompt_dispatch(session, cmid).await?,
                (known, _) => known,
            };
            // The ID is noted before the prompt leaves under it.
            if is_attempt_cmid(cmid) || sent.is_some_and(|sent| sent.origin == way.origin) {
                ids.push(cmid.clone());
            }
        }
        Ok(ids)
    }

    /// None while the transcript cannot be read.
    async fn found(
        &mut self,
        from: &Sources<'_>,
        session: &str,
        sought: &[String],
    ) -> Option<bool> {
        let now = Instant::now();
        if self.unreadable.get(session).is_some_and(|at| *at > now) {
            return None;
        }
        for cmid in sought {
            if from.hub.is_cmid_already_echoed(session, cmid) {
                return Some(true);
            }
            match echoed(from.store, session, cmid).await {
                Ok(true) => return Some(true),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(session, %error, "an open prompt waits for its transcript");
                    self.unreadable.insert(session.to_owned(), now + UNREADABLE);
                    return None;
                }
            }
        }
        Some(false)
    }

    /// The agent can show a prompt before its draft is stored, or right before the
    /// Controller stops. Its draft goes then, unless somebody changed it.
    async fn withdraw_shown(&mut self, from: &Sources<'_>, session: &str, sought: &[String]) {
        let known = self.absent.remove(session).unwrap_or_default();
        let (mut absent, mut echoed) = (Vec::new(), Vec::new());
        for cmid in sought {
            // Of an echo that comes later the Hub knows.
            let shown = if known.contains(cmid) {
                Some(from.hub.is_cmid_already_echoed(session, cmid))
            } else {
                (self.found(from, session, std::slice::from_ref(cmid))).await
            };
            if let Some(shown) = shown {
                let ids = if shown { &mut echoed } else { &mut absent };
                ids.push(cmid.clone());
            }
        }
        from.hub.withdraw_echoed_drafts(session, &echoed);
        if !absent.is_empty() {
            (self.absent).insert(session.to_owned(), absent.into_iter().collect());
        }
    }

    async fn look_for(
        &mut self,
        from: &Sources<'_>,
        session: &SessionMeta,
        settled: &impl Fn(&str) -> bool,
        way: &ActorWay,
        ended: bool,
    ) -> bool {
        let left = || Self::left(from, session, settled, way);
        let waits = || left().map_or_else(|| Self::waits(from, session, settled), |left| !left);
        let missing = || ended || Self::misses(from, session, settled) == Some(false);
        let seen = || {
            let status = from.hub.status_revision(&session.id);
            (way.epoch, status.map(|(_, revision)| revision))
        };
        if waits() {
            self.missing.end(&session.id);
            return false;
        }
        if missing() {
            self.missing.end(&session.id);
        } else if Self::misses(from, session, settled).is_none() {
            self.missing.end(&session.id);
            return false;
        } else if !(self.missing).long(&session.id, seen(), Instant::now()) {
            return false;
        }
        let Ok(ids) = Self::its_ids(from, &session.id, way).await else {
            return false;
        };
        let Some(found) = self.found(from, &session.id, &ids).await else {
            return false;
        };
        // The worker may have spoken while the transcript was read, or another process of
        // the actor decided.
        let still = || {
            let now = from.hub.actor_view(&session.id).and_then(|view| view.way);
            now.as_ref() == Some(way)
        };
        let misses = missing() || Self::misses(from, session, settled) == Some(true);
        if waits() || !still() || !misses {
            return false;
        }
        let heard = from.hub.settle_actor_prompt(&session.id, way, &ids, found);
        if !stored(heard).await {
            return false;
        }
        // The actor may have refused it. Only what it has stored counts.
        let after = from.hub.actor_view(&session.id);
        let gone = |now: Option<ActorWay>| now.is_none_or(|now| now.epoch != way.epoch);
        if !after.is_some_and(|view| gone(view.way)) {
            return false;
        }
        // An echo that came meanwhile did not find the draft.
        self.withdraw_shown(from, &session.id, &ids).await;
        for lost in from.hub.lost_actor_handoffs(&session.id) {
            if lost.is_attempt(&way.sought) {
                from.hub.retire_lost_handoff(&lost);
            }
        }
        true
    }

    /// Prompts whose turn seemed over to the actor, although no agent has shown
    /// them.
    async fn settle_records(
        &mut self,
        from: &Sources<'_>,
        session: &SessionMeta,
        settled: &impl Fn(&str) -> bool,
    ) -> bool {
        let mut done = true;
        for lost in from.hub.lost_actor_handoffs(&session.id) {
            let way = from.hub.actor_view(&session.id).and_then(|view| view.way);
            // It is looked for by itself.
            if way.is_some_and(|way| lost.is_attempt(&way.sought)) {
                done = false;
                continue;
            }
            let sought = [lost.cmid().to_owned()];
            let waits =
                || (from.hub).lost_handoff_waits(&lost, &owner(from.router, settled, session));
            if waits() {
                done = false;
                continue;
            }
            let found = self.found(from, &session.id, &sought).await;
            // The worker may have spoken while the transcript was read.
            if found == Some(false) && waits() {
                done = false;
                continue;
            }
            let over = match found {
                None => false,
                Some(true) => true,
                Some(false) => stored(from.hub.park_actor_handoff(&lost)).await,
            };
            if over && found == Some(false) {
                // An echo that came meanwhile did not find the draft.
                self.withdraw_shown(from, &session.id, &lost.left_as())
                    .await;
            }
            if over {
                from.hub.retire_lost_handoff(&lost);
            }
            done &= over;
        }
        done
    }
}

#[cfg(test)]
mod delivery_a3_missing {
    use super::*;

    #[test]
    fn a_worker_is_missing_only_after_the_whole_time_for_the_same_prompt() {
        let mut missing = Evidence::after(ABSENCE_LIMIT).missing;
        let start = Instant::now();
        let seen = |epoch| (epoch, Some(1));
        let at = |seconds| start + Duration::from_secs(seconds);
        assert!(!missing.long("s", seen(1), at(0)));
        assert!(!missing.long("s", seen(1), at(59)));
        assert!(missing.long("s", seen(1), at(60)));
        assert!(!missing.long("s", seen(2), at(61)), "another prompt");
        assert!(!missing.long("other", seen(2), at(61)), "another session");
        missing.end("s");
        assert!(
            !missing.long("s", seen(2), at(200)),
            "it was there in between"
        );
        assert!(missing.long("s", seen(2), at(260)));
        assert!(
            !missing.long("s", (2, Some(2)), at(261)),
            "its status changed"
        );
    }
}
