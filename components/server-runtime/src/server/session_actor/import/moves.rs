//! The steps of a move. The commit in the ledger decides; before it the Hub
//! has the session, after it the actor.
use std::{sync::OnceLock, time::Duration};

use anyhow::{Context as _, Result, ensure};
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use serde_json::Value;

use super::{Import, Move, Refusal, Stays, back, build};
use crate::{
    actor_ledger::{Connection, LocalCas, PromptPayer, prompts_held},
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost},
    core::{Hub, Leaving, Returning, SessionMark, SessionMeta},
    model::settings_keys as keys,
    prompt_origin::PromptDispatchRecord,
    runtime_router::RuntimeRouter,
    runtime_wire::WorkerState,
    server::{
        delivery_trial::{Moving, NotInTrial, Trial},
        session_actor::{Command, PREFIX, State, give, load, queue::now_ms, shown},
    },
    session_import::{self, Back, Echo, StoredSession, back as stored_back},
    session_rows as rows,
    store::Store,
};

/// For everything that the Hub has sent to the Store.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Moves<'a, B, E> {
    pub host: &'a ActorRuntimeHost<B, E>,
    pub scope: &'a str,
    pub hub: &'a Hub,
    pub store: &'a Store,
    pub router: &'a RuntimeRouter,
}

/// A session that nobody but its move may touch.
pub struct Fenced {
    seen: Leaving,
    stored: StoredSession,
}

/// What the ledger has of a session.
pub(super) struct Held {
    pub generation: u64,
    pub texts: shown::Texts,
    pub records: stored_back::Records,
    pub echoes: Vec<Echo>,
}

fn held(db: &Connection, cas: &LocalCas, session: &str) -> Result<Option<Held>> {
    let Some(generation) = rows::generation(db, session)? else {
        return Ok(None);
    };
    Ok(Some(Held {
        generation,
        texts: shown::texts(db, cas, session)?,
        records: stored_back::records(db, session)?,
        echoes: session_import::echoes(db, session)?,
    }))
}

/// What the worker of the session has against its move.
#[must_use]
pub fn worker_refusals(hub: &Hub, router: &RuntimeRouter, meta: &SessionMeta) -> Vec<Refusal> {
    let runtime = router.runtime(&meta.machine_id);
    let worker = runtime
        .as_ref()
        .and_then(|runtime| runtime.worker_snapshot(&meta.id));
    let mut found = Vec::new();
    if (runtime.as_ref()).is_some_and(|runtime| runtime.has_command_for(&meta.id)) {
        found.push("command_on_its_way");
    }
    match worker {
        Some(worker) => {
            let over = matches!(worker.state, WorkerState::Exited | WorkerState::Crashed);
            if worker.crashed_drain_active
                || (!over && worker.state != WorkerState::Running)
                || (!over && worker.current_turn_id.is_some())
                || worker.pending_prompt_count > 0
            {
                found.push("worker_busy");
            }
            if hub.durable_output(&meta.id, &worker.worker_epoch) < worker.last_runtime_seq {
                found.push("worker_ahead_of_transcript");
            }
        }
        // Its Machine may still report one that runs.
        None if meta.status == crate::core::Status::Running
            || !router.connected(&meta.machine_id) =>
        {
            found.push("worker_unknown");
        }
        None => {}
    }
    found.into_iter().map(Refusal::Hub).collect()
}

impl<B: PoolBackend, E: ActorPackExecutor> Moves<'_, B, E> {
    fn worker(&self, session: &str) -> Vec<Refusal> {
        match self.hub.session_info(session) {
            Some(info) => worker_refusals(self.hub, self.router, &info.meta),
            None => vec![Refusal::NoSession],
        }
    }

    pub(super) async fn flushed(&self, session: &str) -> Result<()> {
        if !self.hub.has_store_writer() {
            return Ok(());
        }
        let stored = (self.hub.store_barrier_for(&[session])).context("the Store takes nothing")?;
        let stored = tokio::time::timeout(PATIENCE, stored).await??;
        ensure!(
            stored.map_err(anyhow::Error::msg)?,
            "nobody knows what is stored"
        );
        Ok(())
    }

    async fn stored(&self, session: &str) -> Result<StoredSession> {
        let stored = self.store.stored_session(session).await?;
        Ok(stored.ok_or_else(|| Stays(vec![Refusal::NoSession]))?)
    }

    /// A message that ended a turn holds the queue until it has left. The hold
    /// moves only if nobody works on that message any more, such as after an
    /// answer that never came.
    async fn nothing_replaces(&self, session: &str, held: Option<&str>) -> Result<()> {
        let Some(operation) = held else {
            return Ok(());
        };
        let info = self.hub.session_info(session);
        let owner = info.and_then(|info| info.meta.owner_user_id);
        let owner = owner.as_deref().unwrap_or("system");
        let receipt = (self.store)
            .agent_operation_receipt(owner, session, &format!("send:{operation}"))
            .await?;
        let over = match receipt {
            // Its receipt was written before the hold, and is too old.
            None => true,
            Some(None) => false,
            // Its release follows at once.
            Some(Some(receipt)) => receipt["status"] != "submitted",
        };
        Stays::check((!over).then_some(Refusal::DeliveryHold))?;
        Ok(())
    }

    /// Hold the session, and read both sides of it.
    ///
    /// # Errors
    /// The session is free again, and still the Hub's.
    pub async fn fence(&self, session: &str) -> Result<Fenced> {
        Stays::check(self.worker(session))?;
        self.flushed(session).await?;
        let seen = self.hub.fence_for_actor(session);
        let seen = seen.ok_or_else(|| Stays(vec![Refusal::NoSession]))?;
        // It is not held in this case.
        Stays::check(seen.reasons.iter().map(|name| Refusal::Hub(name)))?;
        let read = async {
            self.flushed(session).await?;
            let stored = self.stored(session).await?;
            let hold = stored.settings.get(keys::SESSION_DELIVERY_HOLD_PREFIX);
            self.nothing_replaces(session, hold.and_then(Value::as_str))
                .await?;
            anyhow::Ok(stored)
        };
        match read.await {
            Ok(stored) => Ok(Fenced { seen, stored }),
            Err(error) => {
                self.hub.lift_actor_fence(session);
                Err(error)
            }
        }
    }

    /// Whether the session may move, and what its actor would get.
    ///
    /// # Errors
    /// [`Stays`], or when something cannot be read.
    pub async fn plan(&self, session: &str, fenced: &Fenced, generation: u64) -> Result<Import> {
        let (ledger, id) = (self.host.ledger().clone(), session.to_owned());
        let echoes = ledger.read(move |db| session_import::echoes(db, &id))?;
        let sides = build::Sides {
            stored: &fenced.stored,
            hub: &fenced.seen,
            echoes: &echoes,
            managed: self.hub.is_managed_child(session),
            automated: self.hub.is_automation_run(session),
        };
        build::import(&sides, generation, now_ms())
    }

    /// The commit that decides. Everything is looked at once more before it.
    ///
    /// # Errors
    /// [`Stays`], or the ledger did not take it. Only the ledger knows then who
    /// has the session, see [`Self::settle`].
    pub async fn commit(&self, session: &str, fenced: &Fenced, generation: u64) -> Result<()> {
        self.commit_for(session, fenced, generation, None).await
    }

    /// The same, and `trial` has to agree as well.
    pub(super) async fn commit_for(
        &self,
        session: &str,
        fenced: &Fenced,
        generation: u64,
        trial: Option<&Moving<'_>>,
    ) -> Result<()> {
        let import = self.plan(session, fenced, generation).await?;
        if let Some(trial) = trial {
            if trial.wants_quiet() {
                Stays::check(busy(&import.state))?;
            }
            // With what the session has now, and not with what was planned.
            let now = self.stored(session).await?;
            let fits = trial.fits(self.hub, self.store, &now).await;
            fits.map_err(outside)?;
        }
        let step = Command::Move(Box::new(Move::Actor(Box::new(import))));
        let stored = self.stored(session).await?;
        let same = unmarked(stored) == unmarked(fenced.stored.clone())
            && (self.hub.fenced_leaving(session)).is_some_and(|seen| seen.is_same(&fenced.seen));
        Stays::check((!same).then_some(Refusal::Hub("changed")))?;
        Stays::check(self.worker(session))?;
        let op = format!("move/{generation}");
        give(self.host, self.scope, session, (&op, now_ms()), &step).await?;
        Ok(())
    }

    /// After [`Self::commit`], whatever it said: the ledger tells who has the
    /// session. If it cannot, the session stays closed until the next start.
    ///
    /// # Errors
    /// When the ledger cannot be read.
    pub fn settle(&self, session: &str) -> Result<bool> {
        let moved = (self.host.ledger())
            .read(|db| rows::generation(db, session))?
            .is_some();
        if !moved {
            self.hub.lift_actor_fence(session);
        }
        Ok(moved)
    }

    /// # Errors
    /// [`Stays`] and most others leave the session with the Hub.
    pub async fn to_actor(&self, session: &str) -> Result<()> {
        self.goes(session, None).await
    }

    /// The next session of the delivery trial, by its name. This is the only way to an
    /// actor that the running Controller has.
    ///
    /// # Errors
    /// As [`Self::to_actor`]. [`Stays`] also when the trial does not want it.
    pub async fn to_actor_in_trial(&self, session: &str, trial: &Trial) -> Result<()> {
        let moving = trial.begin(session).map_err(|not| outside(not.into()))?;
        let stored = self.stored(session).await?;
        let fits = moving.fits(self.hub, self.store, &stored).await;
        fits.map_err(outside)?;
        let went = self.goes(session, Some(&moving)).await;
        let ledger = self.host.ledger();
        // The ledger decides, whatever the move said.
        if ledger.read(|db| rows::generation(db, session))?.is_some() {
            moving.done();
        }
        went
    }

    async fn goes(&self, session: &str, trial: Option<&Moving<'_>>) -> Result<()> {
        let fenced = self.fence(session).await?;
        self.hub.mark_session(session, SessionMark::Moving);
        let commit = |generation| self.commit_for(session, &fenced, generation, trial);
        let ledger = self.host.ledger();
        let done = self.store.move_session(ledger, session, commit).await;
        let moved = self.settle(session)?;
        match (&done, moved) {
            (Ok(()), _) => self.hub.mark_session(session, SessionMark::Moved),
            // The mark in the main Store may still say that it moves, so the
            // actor has to wait.
            (Err(_), true) => {}
            (Err(_), false) => self.hub.unmark_session(session),
        }
        done
    }

    fn state(&self, session: &str) -> Result<State> {
        load(
            self.host
                .actor_state(&format!("{PREFIX}{session}"), self.scope)?,
        )
    }

    /// The Hub would send a notice that has no end yet, also one that the session
    /// has sent or taken back. It would also start a call that a person approves. A
    /// watch that the session has may have no lease.
    async fn waits_in_the_store(&self, session: &str) -> Result<Option<Refusal>> {
        let waiting = self.store.waiting_notices(session).await?;
        if self.store.waits_in_a_watch(session).await? {
            return Ok(Some(Refusal::Hub("watch")));
        }
        if !waiting.is_empty() {
            return Ok(Some(Refusal::Hub("notice")));
        }
        let asked = self.store.has_open_approval(session).await?;
        Ok(asked.then_some(Refusal::Hub("pending_approval")))
    }

    /// Write what the actor has into the main Store. The actor still decides.
    ///
    /// # Errors
    /// [`Stays`], or when something cannot be read or written.
    pub async fn export(&self, session: &str) -> Result<(State, Back)> {
        let state = self.state(session)?;
        Stays::check(back::refusals(&state))?;
        let account = self.hub.session_account(session);
        let payer = PromptPayer::new(format!("{PREFIX}{session}"), account);
        let waits = self.host.ledger().read(|db| prompts_held(db, &payer))?;
        Stays::check(back::holds_prompts(waits))?;
        let trash = self.hub.trash_facts(session);
        self.nothing_replaces(session, state.delivery_hold.as_deref())
            .await?;
        Stays::check(self.hub.holds_slot(session).then_some(Refusal::Hub("turn")))?;
        self.flushed(session).await?;
        Stays::check(self.waits_in_the_store(session).await?)?;
        let cas = self.host.cas().clone();
        let held = self.host.ledger().read(|db| held(db, &cas, session))?;
        let held = held.context("no actor has this session")?;
        let stored = self.stored(session).await?;
        let sides = back::Sides {
            generation: held.generation,
            state: &state,
            trash: trash.context("the Hub does not know this session")?,
            texts: &held.texts,
            records: &held.records,
            stored: &stored,
            echoes: &held.echoes,
        };
        let back = back::export(&sides, now_ms())?;
        self.store.give_back_session(session, &back).await?;
        Ok((state, back))
    }

    /// The commit that decides. It refuses if the actor did anything since the
    /// export.
    ///
    /// # Errors
    /// When it does, or when the ledger did not take it.
    pub async fn hand_over(&self, session: &str, state: &State) -> Result<()> {
        // No new one is recorded any more, but one may have come during the export.
        Stays::check(self.waits_in_the_store(session).await?)?;
        let version = uuid::Uuid::new_v4().simple();
        let state = Box::new(state.clone());
        let step = Command::Move(Box::new(Move::Hub { state }));
        let op = format!("return/{version}");
        give(self.host, self.scope, session, (&op, now_ms()), &step).await?;
        Ok(())
    }

    /// Give the Hub what the main Store has now.
    pub fn show_returned(&self, session: &str, generation: u64, state: &State, back: Back) {
        let record = |dispatch: session_import::Dispatch| PromptDispatchRecord {
            session_id: session.to_owned(),
            cmid: dispatch.cmid,
            origin: dispatch.origin,
            trigger: dispatch.sender,
            dispatched_at_ms: dispatch.at_ms,
            undelivered_retired: dispatch.retired,
            dispatch_seq: dispatch.seq,
        };
        let parked = back::parked((session, generation), state, &back.drafts);
        let returning = Returning {
            editing: back::editing(state, &back.drafts),
            editing_epoch: state.editing_epoch,
            wakeup: back.wakeup,
            unattended: state.unattended,
            queue: back.queue,
            drafts: back.drafts,
            title: back.title,
            config_preferences: back.config_preferences,
            paused: state.is_paused(),
            stop: state.stop,
            settings: back.settings.into_iter().collect(),
            dispatches: back.dispatches.into_iter().map(record).collect(),
            parked,
            settled: back.settled,
        };
        self.hub.returned_from_actor(session, returning);
    }

    /// The way back of a session of the delivery trial, also when the trial is closed or
    /// has ended. Only an empty one goes.
    ///
    /// # Errors
    /// As [`Self::to_hub`]. [`Stays`] also while anything waits in it.
    pub async fn to_hub_in_trial(&self, session: &str, trial: &Trial) -> Result<()> {
        let empty = trial.wants_empty();
        if empty {
            Stays::check(back::waiting(&self.state(session)?))?;
        }
        // Whatever comes in after this look changes the state, and the commit sees that.
        self.returns(session, empty).await?;
        trial.is_back(session);
        Ok(())
    }

    /// # Errors
    /// The actor still has the session, or nobody may act for it before the next
    /// start.
    pub async fn to_hub(&self, session: &str) -> Result<()> {
        self.returns(session, false).await
    }

    async fn returns(&self, session: &str, empty: bool) -> Result<()> {
        let exported = OnceLock::new();
        let export = async {
            let written = self.export(session).await?;
            if empty {
                Stays::check(back::waiting(&written.0))?;
            }
            ensure!(exported.set(written).is_ok(), "the export ran twice");
            Ok(())
        };
        let commit = async {
            let (state, _) = exported.get().context("nothing was exported")?;
            self.hand_over(session, state).await
        };
        let ledger = self.host.ledger();
        let generation = ledger.read(|db| rows::generation(db, session))?;
        let done = (self.store.return_session(ledger, session, export, commit)).await;
        if done.is_err() && ledger.read(|db| rows::generation(db, session))?.is_none() {
            // The main Store still has the mark, so the Hub cannot write either.
            self.hub.mark_session(session, SessionMark::Moving);
        }
        done?;
        let (state, back) = exported.into_inner().context("nothing was exported")?;
        let generation = generation.context("no actor has this session")?;
        self.show_returned(session, generation, &state, back);
        self.hub.unmark_session(session);
        Ok(())
    }
}

/// Why the trial does not want it, as a reason of the session.
fn outside(error: anyhow::Error) -> anyhow::Error {
    match error.downcast::<NotInTrial>() {
        Ok(NotInTrial(reason)) => Stays(vec![Refusal::Hub(reason)]).into(),
        Err(error) => error,
    }
}

/// What a session of the trial must not bring along.
fn busy(state: &State) -> Vec<Refusal> {
    let checks = [
        (state.paused || state.pause_reason.is_some(), "paused"),
        (state.interrupted.is_some(), "interrupted"),
        (state.stop.failed || state.stop_asked, "stopped"),
        (state.restart.is_some(), "automatic_restart"),
        (state.identity.managed, "managed"),
        (state.identity.automated, "automation_run"),
    ];
    let busy = checks.into_iter().filter(|(is, _)| *is);
    let busy = busy.map(|(_, name)| Refusal::Hub(name));
    busy.chain(back::waiting(state)).collect()
}

/// The mark is written between the two looks.
fn unmarked(mut stored: StoredSession) -> StoredSession {
    stored.settings.remove(session_import::MARK);
    stored
}
