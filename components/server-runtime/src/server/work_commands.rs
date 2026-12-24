//! The way from the Store to the actors that keep calls, tasks, workflows and
//! notices once they are in the Home ledger. Until then nothing asks for it.
//!
//! Each request is a new operation. When an answer is lost, the caller asks again,
//! and the actor says what is stored now.
use std::sync::{Arc, Weak};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Serialize, de::DeserializeOwned};

use super::{
    call_actor::{self, CallActor},
    home_admission_http::HomeAdmissionHttpService,
    notice_actor::{self, NoticeActor},
    task_actor::{self, TaskActor},
    workflow_actor::{self, Step, WorkflowActor},
};
use crate::{
    actor_runtime::RustActor,
    managed_calls::lifecycle::Record,
    store::{
        managed_calls::{CallCommands, ledger as call_rows},
        notices::{
            ledger::Open,
            moving::WorkCommands,
            start::{NoticeCommands, Said, Verdict},
        },
        tasks::TaskCommands,
        workflows::ledger::WorkflowCommands,
    },
};

struct Actors(Weak<HomeAdmissionHttpService>);

/// Everything the Store has to say to them.
pub fn commands(home: &Arc<HomeAdmissionHttpService>) -> WorkCommands {
    let actors = Arc::new(Actors(Arc::downgrade(home)));
    WorkCommands {
        calls: actors.clone(),
        tasks: actors.clone(),
        workflows: actors.clone(),
        notices: actors,
    }
}

impl Actors {
    async fn give<A: RustActor>(&self, id: &str, command: impl Serialize + Send) -> Result<A::Reply>
    where
        A::Reply: DeserializeOwned,
    {
        let command = serde_json::to_value(command)?;
        let home = self.0.upgrade().context("the Home is closed")?;
        let actor = format!("{}{id}", A::PREFIX);
        let operation = format!("work/{}", uuid::Uuid::new_v4());
        let turn = home.command(A::COMPONENT, &actor, &operation, command);
        let reply = turn.await?.reply.context("the actor did not answer")?;
        Ok(serde_json::from_value(reply)?)
    }

    async fn call(&self, id: &str, command: call_actor::Command) -> Result<call_actor::Reply> {
        self.give::<CallActor>(id, command).await
    }
}

/// Whether the call is there and said yes.
fn known(reply: &call_actor::Reply) -> bool {
    matches!(reply, call_actor::Reply::Call { .. })
}

impl CallCommands for Actors {
    fn advance<'a>(&'a self, from: &'a Record, steps: &'a [Record]) -> Said<'a, bool> {
        Box::pin(async move {
            let command = call_actor::Command::Advance {
                revision: from.revision,
                digest: call_rows::digest(from)?,
                steps: steps.to_vec(),
            };
            match self.call(&from.call_id, command).await? {
                call_actor::Reply::Call { .. } => Ok(true),
                call_actor::Reply::Stale | call_actor::Reply::Unknown => Ok(false),
                other => bail!("a call does not advance to {other:?}"),
            }
        })
    }

    fn reserve<'a>(&'a self, call: &'a str, identity: &'a str) -> Said<'a, String> {
        Box::pin(async move {
            let identity = identity.to_owned();
            let command = call_actor::Command::Reserve { identity };
            match self.call(call, command).await? {
                call_actor::Reply::Source { call } => Ok(call),
                other => bail!("no source of a review: {other:?}"),
            }
        })
    }

    fn dismiss<'a>(&'a self, call: &'a str, dismissed: bool) -> Said<'a, bool> {
        Box::pin(async move {
            let command = call_actor::Command::Dismiss { dismissed };
            Ok(known(&self.call(call, command).await?))
        })
    }

    fn read<'a>(&'a self, call: &'a str) -> Said<'a, ()> {
        Box::pin(async move {
            let reply = self.call(call, call_actor::Command::Read).await?;
            ensure!(known(&reply), "the result was not read: {reply:?}");
            Ok(())
        })
    }

    fn cleared<'a>(&'a self, call: &'a str, before_ms: i64, generation: u64) -> Said<'a, ()> {
        Box::pin(async move {
            let command = call_actor::Command::Cleared {
                before_ms,
                clear_generation: generation,
            };
            // It may have been forgotten since.
            self.call(call, command).await.map(drop)
        })
    }
}

impl TaskCommands for Actors {
    fn stop<'a>(&'a self, command: &'a str) -> Said<'a, ()> {
        Box::pin(async move {
            let stop = task_actor::Command::Command(task_actor::commands::Command::Stop);
            self.give::<TaskActor>(command, stop).await.map(drop)
        })
    }
}

impl WorkflowCommands for Actors {
    fn cleared<'a>(&'a self, workflow: &'a str, at_ms: i64) -> Said<'a, ()> {
        Box::pin(async move {
            let step = Step::Cleared;
            let command = workflow_actor::Command { at_ms, step };
            self.give::<WorkflowActor>(workflow, command)
                .await
                .map(drop)
        })
    }
}

impl NoticeCommands for Actors {
    fn decide<'a>(&'a self, open: &'a Open, verdict: Verdict) -> Said<'a, bool> {
        Box::pin(async move {
            let command = notice_actor::Command::Decide {
                notice: open.entry.id.clone(),
                seen: open.entry.notice.clone(),
                verdict,
            };
            match self.give::<NoticeActor>(&open.session, command).await? {
                notice_actor::Reply::Done => Ok(true),
                notice_actor::Reply::Stale => Ok(false),
                other => bail!("nothing is decided by {other:?}"),
            }
        })
    }

    fn clear<'a>(&'a self, session: &'a str, generation: u64) -> Said<'a, ()> {
        Box::pin(async move {
            let command = notice_actor::Command::Clear {
                clear_generation: generation,
            };
            let reply = self.give::<NoticeActor>(session, command).await?;
            ensure!(reply == notice_actor::Reply::Done, "not cleared: {reply:?}");
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
