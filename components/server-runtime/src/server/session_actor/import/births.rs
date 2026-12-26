//! A new session goes to its actor without ever being one of the Hub's. This is the
//! part after its registration: the transcript, the commit that decides, and the
//! mark. [`crate::store::session_marks::births`] has the plan and its order.
use anyhow::{Context as _, Result, ensure};
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use serde_json::Value;
use tokio::task::spawn_blocking;

use super::{Import, Move, build, moves::Moves};
use crate::{
    actor_runtime::ActorPackExecutor,
    core::Leaving,
    model::{QueuedMessage, settings_keys as keys},
    server::session_actor::{Command, give, queue::now_ms},
    session_import::{self, Refusal, StoredSession},
    store::session_marks::births::Plan,
    transcript::{
        import::{Gate, Handover, finish},
        sqlite::TranscriptTables,
    },
};

/// What the main Store would have if the session were the Hub's, so that a new
/// session and one that moves get their state in the same way.
fn as_stored(mut stored: StoredSession, plan: &Plan) -> Result<StoredSession> {
    let rows = |rows: &[&QueuedMessage]| anyhow::Ok(Value::String(serde_json::to_string(rows)?));
    let queue: Vec<_> = plan.prompt.iter().collect();
    let drafts: Vec<_> = plan.drafts.iter().collect();
    let columns = [
        ("queue", rows(&queue)?),
        ("drafts", rows(&drafts)?),
        ("title", Value::String(plan.title.clone())),
        (
            "config_preferences",
            Value::String(plan.preferences.to_string()),
        ),
    ];
    for (name, value) in columns {
        stored.columns.insert(name.to_owned(), value);
    }
    stored.settings.insert(
        keys::SESSION_QUEUE_PAUSED_PREFIX.to_owned(),
        Value::Bool(plan.paused),
    );
    // An open fork or context is no reason to stay: the Hub keeps both, and lets no
    // prompt of the actor leave before they are ready.
    for prefix in [
        session_import::MARK,
        keys::SESSION_FORK_PREFIX,
        keys::SESSION_CONTEXT_PREFIX,
    ] {
        stored.settings.remove(prefix);
    }
    // The copy of a session is not finished before the copy is there.
    stored.open.retain(|open| *open != Refusal::Duplicate);
    Ok(stored)
}

impl<B: PoolBackend, E: ActorPackExecutor> Moves<'_, B, E> {
    /// Make the actor of a registered session. A repetition goes on where the last
    /// one ended.
    ///
    /// # Errors
    /// The actor may have the session. The plan stays until the main Store knows it.
    pub async fn give_birth(&self, session: &str, plan: &Plan, transcripts: &Gate) -> Result<()> {
        let ledger = self.host.ledger();
        // This also checks a replay that only repairs the mark. In that case
        // the actor already owns generation one and the closure never runs.
        let facts = self.store.birth_facts(ledger, session, plan).await?;
        let commit = async |generation| {
            // A start may have written rows of its own.
            self.flushed(session).await?;
            // Perhaps no transcript has moved here before.
            transcripts.check()?;
            let tables = ledger.clone();
            spawn_blocking(move || tables.install_core::<TranscriptTables>()).await??;
            // The store queue has to know who keeps its rows from now on.
            let aside = self.hub.set_output_aside(session);
            let mut aside = aside.context("there is no store queue")?;
            let stored = aside.stored().await;
            stored.context("its first rows are not stored")?;
            // It never had a worker, so there is nothing to hand over.
            let handover = Handover::default();
            let kept = finish(transcripts, self.store, ledger, session, handover, now_ms());
            if let Err(error) = kept.await {
                // Nothing comes from it until the repetition has asked again.
                aside.back();
                return Err(error);
            }
            aside.to_ledger([]);
            let import = self.born(session, plan, generation, facts).await?;
            let step = Command::Move(Box::new(Move::Actor(Box::new(import))));
            let op = format!("move/{generation}");
            give(self.host, self.scope, session, (&op, now_ms()), &step).await?;
            anyhow::Ok(())
        };
        self.store.give_birth(ledger, session, commit).await
    }

    async fn born(
        &self,
        session: &str,
        plan: &Plan,
        generation: u64,
        facts: Option<(Value, String)>,
    ) -> Result<Import> {
        let stored = self.store.stored_session(session).await?;
        let mut stored = as_stored(stored.context("the session is not registered")?, plan)?;
        let status = self
            .hub
            .session_info(session)
            .context("the Hub does not know it")?;
        let keyed_system = facts.is_some() && status.meta.system;
        let (managed, birth) = match facts {
            Some((facts, digest)) => {
                let managed = crate::server::session_births::kind::check(
                    self.store,
                    &mut stored,
                    &status.meta,
                    facts,
                )
                .await
                .context(super::Stays(vec![Refusal::Hub("birth_registration")]))?;
                (managed, Some(digest))
            }
            None => (self.hub.is_managed_child(session), None),
        };
        let hub = Leaving::of_a_birth(
            plan.prompt.iter().cloned().collect(),
            plan.drafts.clone(),
            (plan.title.clone(), plan.preferences.clone()),
            plan.paused,
            status.meta.status,
        );
        ensure!(
            stored.dispatches.is_empty(),
            "the new session has sent a prompt"
        );
        let sides = build::Sides {
            stored: &stored,
            hub: &hub,
            echoes: &[],
            managed,
            automated: self.hub.is_automation_run(session),
        };
        let mut import = build::import_birth(&sides, generation, now_ms(), keyed_system)?;
        import.birth = birth;
        Ok(import)
    }
}
