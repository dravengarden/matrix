//! Sends the prompts of session actors (Stage 7, slice 2). The lane claims the
//! effect in the ledger and then calls this handler. From there a prompt takes
//! the dispatcher's own way, `dispatch_one`: the same gates in the same order,
//! and the same pace of its account. Only its end differs: what the Hub would
//! put back into its queue is "not applied" here, and what it would park as a
//! draft is unknown.
use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail, ensure};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, sleep_until, timeout_at},
};

use super::{PREFIX, Text, inbox};
use crate::{
    actor_ledger::{EffectOutcome, Ledger, LocalCas},
    actor_runtime::{
        ACCOUNT_REFUSED, EffectHandler, EffectReply, EffectRequest, Line, PASSES, UNSTARTED,
    },
    core::{ATTEMPT_TAKEN, ActorPrompt, ActorPromptEnd, ActorPromptWait, Of, attempt_cmid},
    matrix_session_rules::{
        session::{Item, Origin},
        work::NoticeState,
    },
    prompt_origin::{DeliveryOrigin, PromptDispatchRecord, compute_dispatch_origin},
    server::{AppState, background_jobs, provider_accounts},
    session_rows as rows,
    superagent::DispatchContext,
};

/// Shorter than the scheduler's own limit, after which a prompt that never left
/// would count as uncertain.
const PATIENCE: Duration = Duration::from_secs(240);

pub(crate) const KIND: &str = "session.prompt";
/// In the result of a prompt that was not sent.
pub(crate) const DROPPED: &str = "dropped";
/// Beside [`DROPPED`]: its message ID was retired, so its text may be nowhere else.
pub(crate) const RETIRED: &str = "retired";
/// Beside [`DROPPED`]: the agent showed an earlier attempt before this one was written.
pub(crate) const SHOWN: &str = "shown";
/// In the result as well; absent means yes, if the reason passes.
pub(crate) const KEEPS_REQUEST: &str = "keeps_request";
/// In the result of a prompt that was sent: the first row of the transcript that
/// can belong to it.
pub(crate) const FROM_SEQ: &str = "from_seq";

/// The payload of the effect [`KIND`].
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Prompt {
    pub kind: String,
    pub session: String,
    pub generation: u64,
    pub epoch: u64,
    pub item: String,
    pub cmid: Option<String>,
    /// A person asked for this send.
    pub requested: bool,
    pub origin: Option<Origin>,
    pub by: Origin,
    /// For a prompt of the superagent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervision: Option<DispatchContext>,
}

pub struct Prompts {
    state: Arc<AppState>,
    ledger: Ledger,
    cas: LocalCas,
    patience: Duration,
}

pub(super) fn origin(from: Origin) -> DeliveryOrigin {
    match from {
        Origin::Owner => DeliveryOrigin::Owner,
        Origin::Automation => DeliveryOrigin::Automation,
        Origin::Peer { from_session } => DeliveryOrigin::Peer { from_session },
        Origin::Controller { source } => DeliveryOrigin::controller(source),
    }
}

/// The origin under which `Hub::begin_actor_prompt` sends the item.
pub(super) fn left_as(item: &Item) -> DeliveryOrigin {
    let (author, trigger) = (item.origin.clone(), item.by.clone());
    compute_dispatch_origin(author.map(origin).as_ref(), trigger.map(origin).as_ref())
}

fn not_applied(result: Value) -> EffectReply {
    EffectReply {
        outcome: EffectOutcome::NotApplied,
        actual_minor: 0,
        result,
    }
}

fn refused(reason: &str) -> EffectReply {
    not_applied(json!({"reason": reason}))
}

/// The Hub's own gate is closed, so the prompt was not even offered.
fn not_offered(reason: &str) -> EffectReply {
    not_applied(json!({"reason": reason, PASSES: true}))
}

impl Prompts {
    #[must_use]
    pub const fn new(state: Arc<AppState>, ledger: Ledger, cas: LocalCas) -> Self {
        Self {
            state,
            ledger,
            cas,
            patience: PATIENCE,
        }
    }

    #[cfg(test)]
    pub(in crate::server) const fn with_patience(mut self, patience: Duration) -> Self {
        self.patience = patience;
        self
    }

    /// The text of the prompt. None when the actor no longer takes it for one that
    /// leaves: then nobody knows whether it did. A notice also needs its row, which
    /// takes the place of the Hub's claim: only an actor of this Home has told it, and
    /// nobody took it back meanwhile.
    async fn text(&self, prompt: &Prompt) -> Result<Option<Text>> {
        let (ledger, cas) = (self.ledger.clone(), self.cas.clone());
        let (session, item) = (prompt.session.clone(), prompt.item.clone());
        let (generation, epoch) = (prompt.generation, prompt.epoch);
        let notice = prompt.cmid.clone();
        let notice = notice.filter(|cmid| crate::agent_model::is_reserved_call_notice_cmid(cmid));
        let json = tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                ensure!(
                    rows::generation(db, &session)? == Some(generation),
                    "the session has moved"
                );
                let key = rows::PromptKey {
                    session: &session,
                    generation,
                    epoch,
                };
                // Before anything that says that it certainly did not leave.
                if !rows::leaves(db, key)? {
                    return Ok(None);
                }
                if let Some(notice) = notice {
                    let row = inbox::notice(db, &session, &notice)?;
                    let row = row.context("nobody has told this notice")?;
                    ensure!(
                        row.state == NoticeState::Sending && !row.untold,
                        "the notice was taken back"
                    );
                }
                let text = rows::item(db, &cas, &session, &item)?;
                text.context("the prompt has no text").map(Some)
            })
        })
        .await??;
        Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
    }

    /// Whether the actor heard that the agent has the prompt although this attempt was
    /// never written. Then the agent showed an earlier one, and this one must not leave.
    async fn shown_before(&self, prompt: &Prompt) -> Result<bool> {
        let attempt = attempt_cmid(&prompt.session, prompt.generation, prompt.epoch);
        let (ledger, session) = (self.ledger.clone(), prompt.session.clone());
        let (generation, epoch) = (prompt.generation, prompt.epoch);
        let arrived = tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                let key = rows::PromptKey {
                    session: &session,
                    generation,
                    epoch,
                };
                rows::arrived(db, key)
            })
        });
        Ok(arrived.await?? && !self.attempted(prompt, &attempt).await?)
    }

    /// What the dispatcher noted before it sent under this message ID, the latest
    /// time first in the Hub and then in the Store, which outlives the process.
    async fn noted(&self, session: &str, id: &str) -> Result<Vec<PromptDispatchRecord>> {
        let hub = self.state.hub.prompt_dispatch_record(session, id);
        let stored = match &self.state.store {
            Some(store) => store.prompt_dispatch(session, id).await?,
            None => None,
        };
        Ok(hub.into_iter().chain(stored).collect())
    }

    /// Whether this prompt may have left already. The lane offers it once, and this
    /// does not rely on that. Three records say so: the attempt has its own message ID,
    /// another attempt of the actor under the same ID did not come back, or the
    /// dispatcher noted a send of the same author since the actor decided this one. A
    /// new attempt after one that came back is decided later than that one was noted.
    async fn attempted(&self, prompt: &Prompt, attempt: &str) -> Result<bool> {
        let session = prompt.session.as_str();
        if !self.noted(session, attempt).await?.is_empty() {
            return Ok(true);
        }
        let Some(cmid) = prompt.cmid.as_deref() else {
            return Ok(false);
        };
        let (ledger, id) = (self.ledger.clone(), prompt.session.clone());
        let (generation, epoch) = (prompt.generation, prompt.epoch);
        let decided = tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                let key = rows::PromptKey {
                    session: &id,
                    generation,
                    epoch,
                };
                rows::decided(db, key)
            })
        });
        let Some(decided) = decided.await?? else {
            return Ok(false);
        };
        let (author, by) = (prompt.origin.clone().map(origin), origin(prompt.by.clone()));
        let author = compute_dispatch_origin(author.as_ref(), Some(&by));
        let since = |noted: &PromptDispatchRecord| {
            noted.origin == author && noted.dispatched_at_ms >= decided.at_ms
        };
        Ok(decided.used || self.noted(session, cmid).await?.iter().any(since))
    }

    /// Whether the account itself refuses, and not only the turn of a session.
    fn account_refuses(&self, session: &str) -> bool {
        let info = self.state.hub.session_info(session);
        info.is_some_and(|info| {
            provider_accounts::controls::parked_reason(&self.state.accounts, &info.meta).is_some()
        })
    }

    /// Take back a prompt that waits in the Machine's connection. True when no
    /// byte of it was written and none will be.
    fn withdraw(&self, session: &str, command: &str) -> bool {
        let info = self.state.hub.session_info(session);
        let machine = info.map(|info| info.meta.machine_id);
        let runtime = machine.and_then(|machine| self.state.runtime_router.runtime(&machine));
        runtime.is_some_and(|runtime| runtime.withdraw_unsent_prompt(session, command))
    }

    fn reply(&self, (session, from_seq): (&str, u64), end: ActorPromptEnd) -> Result<EffectReply> {
        match end {
            // It may be on its way since then.
            ActorPromptEnd::Returned { reason, .. } if reason.contains(ATTEMPT_TAKEN) => {
                bail!(reason)
            }
            ActorPromptEnd::Delivered => Ok(EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: json!({FROM_SEQ: from_seq}),
            }),
            ActorPromptEnd::Returned {
                reason,
                keeps_request,
                passes,
            } => Ok(not_applied(json!({
                "reason": reason,
                KEEPS_REQUEST: keeps_request,
                PASSES: passes,
                ACCOUNT_REFUSED: self.account_refuses(session),
            }))),
            ActorPromptEnd::Dropped => Ok(not_applied(json!({DROPPED: true}))),
            ActorPromptEnd::Retired => Ok(not_applied(json!({DROPPED: true, RETIRED: true}))),
            ActorPromptEnd::Shown => Ok(not_applied(json!({DROPPED: true, SHOWN: true}))),
            ActorPromptEnd::Unconfirmed { reason } => bail!(reason),
        }
    }

    /// Wait for the end of a prompt that the Machine's connection has.
    async fn carried(
        &self,
        prompt: (&str, u64),
        command: &str,
        wait: &mut ActorPromptWait,
        until: Instant,
    ) -> Result<EffectReply> {
        let mut shutdown = self.state.shutdown.clone();
        let (session, mut stopping) = (prompt.0, false);
        loop {
            let late = tokio::select! {
                biased;
                end = &mut wait.end => return self.reply(prompt, end?),
                _ = shutdown.wait_for(|stop| *stop), if !stopping => false,
                () = sleep_until(until) => true,
            };
            // It waited for its account, its worker or the Machine.
            if self.withdraw(session, command) {
                let end = ActorPromptEnd::Returned {
                    reason: "the prompt could not leave in time".to_owned(),
                    keeps_request: true,
                    passes: true,
                };
                // The Hub forgets it as well, with the echo it would expect.
                (self.state.hub).end_actor_prompt(session, Of::Command(command), end.clone());
                return self.reply(prompt, end);
            }
            ensure!(!late, "the Machine did not answer");
            stopping = true;
        }
    }

    /// Send the prompt. If it did not leave, also say whether it was refused before it
    /// got to the dispatcher. From there on a Machine may have been asked for a worker,
    /// and a start that fails every time must not be free.
    async fn send(
        &self,
        request: EffectRequest,
        place: Option<OwnedSemaphorePermit>,
    ) -> Result<EffectReply> {
        let mut asked = false;
        let mut reply = self.try_send(request, place, &mut asked).await?;
        if reply.outcome == EffectOutcome::NotApplied {
            reply.result[UNSTARTED] = json!(!asked);
        }
        Ok(reply)
    }

    async fn try_send(
        &self,
        request: EffectRequest,
        place: Option<OwnedSemaphorePermit>,
        asked: &mut bool,
    ) -> Result<EffectReply> {
        let until = Instant::now() + self.patience;
        let prompt: Prompt = serde_json::from_value(request.payload)?;
        let session = prompt.session.clone();
        if request.actor.strip_prefix(PREFIX) != Some(session.as_str()) {
            return Ok(refused("the prompt belongs to another session"));
        }
        let supervised = |cmid: &str| cmid.starts_with(crate::superagent::PROMPT_PREFIX);
        if prompt.supervision.is_none() && prompt.cmid.as_deref().is_some_and(supervised) {
            return Ok(refused("only the superagent sends its prompts"));
        }
        // Its actor may not even have paused, so this may be an old prompt.
        if let Some(reason) = self.state.hub.left_out_reason(&session) {
            bail!("the session is unavailable: {reason}");
        }
        let text = match self.text(&prompt).await {
            Ok(None) if timeout_at(until, self.shown_before(&prompt)).await?? => {
                return Ok(not_applied(json!({DROPPED: true, SHOWN: true})));
            }
            Ok(None) => bail!("the actor does not know whether this prompt left before"),
            text => text,
        };
        let attempt = attempt_cmid(&session, prompt.generation, prompt.epoch);
        match timeout_at(until, self.attempted(&prompt, &attempt)).await {
            Ok(Ok(false)) => {}
            Ok(Ok(true)) => bail!(ATTEMPT_TAKEN),
            Ok(Err(_)) | Err(_) => return Ok(not_offered("earlier attempts cannot be read")),
        }
        // Only now: it may be the reason that an earlier attempt left.
        let text = match text {
            Ok(text) => text.context("the prompt has no text")?,
            Err(error) => return Ok(refused(&error.to_string())),
        };
        let begun = self.state.hub.begin_actor_prompt(
            &session,
            ActorPrompt {
                text: text.text,
                content: text.content,
                cmid: prompt.cmid,
                attempt,
                epoch: prompt.epoch,
                supervision: prompt.supervision,
                requested: prompt.requested,
                origin: prompt.origin.map(origin),
                trigger: origin(prompt.by),
            },
        );
        let (request, mut wait) = match begun {
            Ok(begun) => begun,
            Err(ATTEMPT_TAKEN) => bail!(ATTEMPT_TAKEN),
            Err(reason) => return Ok(not_offered(reason)),
        };
        // The session takes no other prompt now, and the turn before it is over.
        let from_seq = self.state.hub.last_event_seq(&session);
        let prompt = (session.as_str(), from_seq.map_or(0, |last| last + 1));
        *asked = true;
        let admitted = background_jobs::dispatch_one(Arc::clone(&self.state), request);
        let admitted = timeout_at(until, admitted).await;
        // As in the dispatcher, what waits in the connection has no place.
        drop(place);
        if let Ok(end) = wait.end.try_recv() {
            return self.reply(prompt, end);
        }
        match wait.command() {
            Some(command) => self.carried(prompt, &command, &mut wait, until).await,
            // The dispatcher says how every prompt ended that it let go of.
            None if admitted.is_ok() => bail!("the dispatcher lost the prompt"),
            None => {
                let end = ActorPromptEnd::Returned {
                    reason: "the checks before the prompt took too long".to_owned(),
                    keeps_request: true,
                    passes: true,
                };
                (self.state.hub).end_actor_prompt(&session, Of::Uncarried, end.clone());
                self.reply(prompt, end)
            }
        }
    }
}

impl EffectHandler for Prompts {
    fn session_places(&self) -> Option<Arc<Semaphore>> {
        Some(self.state.hub.dispatch_places())
    }

    fn line(&self, request: &EffectRequest) -> Option<Line> {
        let session = request.actor.strip_prefix(PREFIX)?;
        let meta = self.state.hub.session_info(session)?.meta;
        Some(Line {
            provider: meta.provider,
            account: meta.provider_account_id.as_str().to_owned(),
        })
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(self.send(request, None))
    }

    fn dispatch_from(
        &self,
        request: EffectRequest,
        place: OwnedSemaphorePermit,
    ) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(self.send(request, Some(place)))
    }
}
