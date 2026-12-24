//! The way from the Store to the actors that keep calls, tasks, workflows and
//! notices once they are in the Home ledger. Until then nothing asks for it.
//!
//! Each request is a new operation. When an answer is lost, the caller asks again,
//! and the actor says what is stored now.
use std::sync::{Arc, Weak};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Serialize, de::DeserializeOwned};

use super::{
    call_actor::{self, CallActor, approvals::ApprovalActor},
    home_admission_http::HomeAdmissionHttpService,
    managed_calls::moved_session::Desk,
    notice_actor::{self, NoticeActor},
    task_actor::{self, TaskActor},
    workflow_actor::{self, WorkflowActor},
};
use crate::{
    actor_runtime::RustActor,
    managed_calls::lifecycle::Record as Call,
    store::{
        background_commands::BackgroundCommandRecord as Record,
        managed_calls::{
            CallCommands,
            approvals::steps::{Command as Approval, Reply as Asked},
            ledger as call_rows,
        },
        notices::{
            handoffs::Handoff,
            ledger::Open,
            moving::WorkCommands,
            start::{Followed, NoticeCommands, Page, Said, Verdict},
            watches,
        },
        tasks::{
            TaskCommands,
            steps::{Answer, Command as Browser, Step as TaskStep},
        },
        workflows::ledger::WorkflowCommands,
    },
};

mod new_work;

pub use new_work::Sessions;
pub(super) use new_work::{LEASE_MS, unavailable};

struct Actors(Weak<HomeAdmissionHttpService>);

/// Everything the Store has to say to them. `desk` is the way to the sessions.
pub fn commands(
    home: &Arc<HomeAdmissionHttpService>,
    desk: impl Desk + Send + Sync + 'static,
) -> WorkCommands {
    let actors = Arc::new(Actors(Arc::downgrade(home)));
    let new = new_work::Admissions {
        actors: actors.clone(),
        desk,
    };
    WorkCommands {
        new: Arc::new(new),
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
    fn advance<'a>(&'a self, from: &'a Call, steps: &'a [Call]) -> Said<'a, bool> {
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

    fn approvals<'a>(&'a self, parent: &'a str, command: Approval) -> Said<'a, Asked> {
        Box::pin(self.give::<ApprovalActor>(parent, command))
    }
}

impl TaskCommands for Actors {
    fn step<'a>(&'a self, command: &'a str, step: TaskStep) -> Said<'a, Option<(Record, bool)>> {
        Box::pin(async move {
            let step = task_actor::Command::Command(step.into());
            match self.give::<TaskActor>(command, step).await? {
                task_actor::Reply::Command(seen) => Ok(Some((seen.record, seen.changed))),
                task_actor::Reply::Unknown => Ok(None),
                other => bail!("the command answered {other:?}"),
            }
        })
    }

    fn browser<'a>(&'a self, browser: &'a str, command: Browser) -> Said<'a, Answer> {
        Box::pin(async move {
            let command = task_actor::Command::Browser(command);
            match self.give::<TaskActor>(browser, command).await? {
                task_actor::Reply::Browser(answer) => Ok(answer),
                other => bail!("the browser answered {other:?}"),
            }
        })
    }
}

impl WorkflowCommands for Actors {
    fn step<'a>(
        &'a self,
        workflow: &'a str,
        command: workflow_actor::Command,
    ) -> Said<'a, workflow_actor::Reply> {
        Box::pin(self.give::<WorkflowActor>(workflow, command))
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

    fn follow<'a>(&'a self, session: &'a str, page: Page) -> Said<'a, Followed> {
        let command = notice_actor::Command::from(page);
        Box::pin(async move { self.give::<NoticeActor>(session, command).await?.followed() })
    }

    fn watch<'a>(&'a self, session: &'a str, command: watches::Command) -> Said<'a, ()> {
        Box::pin(async move {
            let command = notice_actor::Command::Watch(command);
            let reply = self.give::<NoticeActor>(session, command).await?;
            ensure!(reply == notice_actor::Reply::Done, "not heard: {reply:?}");
            Ok(())
        })
    }

    fn handoff<'a>(&'a self, session: &'a str, handoff: Handoff) -> Said<'a, bool> {
        let command = notice_actor::Command::from(handoff);
        Box::pin(async move {
            match self.give::<NoticeActor>(session, command).await? {
                notice_actor::Reply::Done => Ok(true),
                notice_actor::Reply::Waiting => Ok(false),
                other => bail!("a handoff does not lead to {other:?}"),
            }
        })
    }
}

#[cfg(test)]
mod tests;
