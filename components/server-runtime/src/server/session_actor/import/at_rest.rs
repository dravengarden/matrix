//! Whether an actor has nothing left of a deleted session that must still happen. The
//! purge asks before it locks the main Store. Its commit refuses if the actor has had a
//! turn since, so what is true here is still true there. In doubt the session stays.
use anyhow::{Context as _, Result};

use super::{Refusal, Stays, back, moves::Moves};
use crate::{
    actor_runtime::ActorPackExecutor,
    core::Hub,
    matrix_session_rules::Status,
    runtime_router::RuntimeRouter,
    runtime_wire::WorkerState,
    server::session_actor::{PREFIX, State, load},
};
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;

/// What the row of the session in the main Store says.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub deleted: bool,
    pub trashed_at_ms: Option<i64>,
}

/// What the state has against the purge. Its queue, drafts and timers may go: that is
/// what a deletion means.
pub(super) fn refusals(state: &State, row: Row) -> Vec<Refusal> {
    let trash = &state.trash;
    let since = trash.trashed.as_ref().map(|trashed| trashed.at_ms);
    // An actor that knows of another time in the Trash, or of none, may have been used
    // since the deletion that the row means.
    let same = since.is_some() && since == row.trashed_at_ms && !trash.moving && !state.restored;
    let checks = [
        (!row.deleted, "not_deleted"),
        (!same, "trash"),
        // Nobody knows whether the agent has it. A person decides, not the time.
        (state.sent.is_some(), "prompt_in_flight"),
        // The end of its worker is not reported.
        (state.status == Status::Running, "worker_unknown"),
    ];
    let open = checks.into_iter().filter(|(is, _)| *is);
    let mut found = back::refusals(state);
    found.extend(open.map(|(_, name)| Refusal::Hub(name)));
    found
}

/// What there is outside the actor: a Hub that still shows the session, or a worker.
fn outside(hub: &Hub, router: &RuntimeRouter, session: &str, machine: &str) -> Vec<Refusal> {
    let runtime = router.runtime(machine);
    let runtime = runtime.as_ref();
    let worker = runtime.and_then(|runtime| runtime.worker_snapshot(session));
    let runs =
        worker.is_some_and(|it| !matches!(it.state, WorkerState::Exited | WorkerState::Crashed));
    let checks = [
        (hub.session_info(session).is_some(), "in_the_hub"),
        (runs, "worker_busy"),
        (
            runtime.is_some_and(|runtime| runtime.has_command_for(session)),
            "command_on_its_way",
        ),
        (!router.connected(machine), "worker_unknown"),
    ];
    let open = checks.into_iter().filter(|(is, _)| *is);
    open.map(|(_, name)| Refusal::Hub(name)).collect()
}

impl<B: PoolBackend, E: ActorPackExecutor> Moves<'_, B, E> {
    /// The revision of the actor of a deleted session that is at rest.
    ///
    /// # Errors
    /// [`Stays`], or when something cannot be read.
    pub async fn at_rest(&self, session: &str) -> Result<i64> {
        let (revision, state) = self.seen(session)?;
        let stored = self.stored(session).await?;
        let column = |name: &str| stored.columns.get(name).context("a column is missing");
        let row = Row {
            deleted: column("deleted_at_ms")?.is_i64(),
            trashed_at_ms: column("trashed_at_ms")?.as_i64(),
        };
        let machine = column("machine_id")?.as_str().context("no Machine")?;
        let outside = outside(self.hub, self.router, session, machine);
        Stays::check(refusals(&state, row).into_iter().chain(outside))?;
        let owner = column("owner_user_id")?.as_str();
        self.nothing_replaces(session, owner, state.delivery_hold.as_deref())
            .await?;
        Stays::check(self.waits_in_the_store(session).await?)?;
        Ok(revision)
    }

    /// Both from one read.
    fn seen(&self, session: &str) -> Result<(i64, State)> {
        let actor = format!("{PREFIX}{session}");
        let (revision, bytes): (i64, Vec<u8>) = self.host.ledger().read(|db| {
            let query = "SELECT revision, state FROM actors WHERE actor=?1 AND owner_scope=?2";
            let mut query = db.prepare(query)?;
            let mut rows = query.query([actor.as_str(), self.scope])?;
            let row = rows.next()?.context("no actor has this session")?;
            Ok((row.get(0)?, row.get(1)?))
        })?;
        let mut stored: serde_json::Value = serde_json::from_slice(&bytes)?;
        let state = stored.get_mut("state").map(serde_json::Value::take);
        Ok((revision, load(state)?))
    }
}
