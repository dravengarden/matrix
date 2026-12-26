//! What maintenance hears about the queues of session actors, and how it lets
//! them go on. The actor's own rules say what may leave; the handler asks the
//! gates again before anything does.
use std::sync::Arc;

use anyhow::Result;
use futures::future::BoxFuture;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;

use super::{Command, PREFIX, Reply, give, load_known};
use crate::{
    actor_ledger::{PromptPayer, prompt_holds, prompts_held},
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost},
    core::Hub,
    matrix_session_rules::{
        Now, Rules as _,
        queue::Drain,
        session::{Command as Rule, Context, Effect, Facts, Input, Kind, Session, State},
    },
    server::session_maintenance::actor_queues::{ActorDrain, ActorHead, ActorQueues, Heads},
    session_rows as rows,
};

pub struct Queues<B, E> {
    host: Arc<ActorRuntimeHost<B, E>>,
    scope: String,
    hub: Hub,
}

fn rule(by: Drain, row: &str, revive: bool) -> Rule {
    Rule::Drain {
        by,
        row: Some(row.to_owned()),
        revive,
    }
}

fn leaves(
    state: &State,
    (context, prompts_held): (&Context, bool),
    by: Drain,
    revive: bool,
    row: &str,
) -> bool {
    let input = Input {
        facts: Facts {
            // Maintenance itself asks for the way, and for the history.
            open: true,
            unread: false,
            context: context.clone(),
            known: Vec::new(),
            prompts_held,
        },
        command: rule(by, row, revive),
    };
    let decided = Session::decide(state, input, Now::from_unix_ms(now_ms()));
    let send = |effect: &Effect| matches!(effect, Effect::Send { .. });
    decided.is_ok_and(|out| out.effects.iter().any(send))
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A number for these holds that stays exact in the browser. At most two hold a session.
fn held_mark(holds: impl Iterator<Item = i64>) -> Option<i64> {
    holds.fold(None, |mark, id| {
        Some(mark.unwrap_or(0) % 1_000_000_000 * 1_000_003 + id)
    })
}

fn head(state: &State, facts: (&Context, bool)) -> Option<ActorHead> {
    // As it leaves, which is not always the order that the owner sees.
    let view = state.leaving(facts.1);
    let first = view.queue.first()?;
    let requested = first.request.is_some();
    let after = if requested {
        Drain::RepeatedRequest
    } else {
        Drain::Retry
    };
    let refused = view.returned_head().is_some_and(|back| !back.passes);
    let sent = state.sent.iter().map(|sent| &sent.item);
    let notices = (state.queue.iter().chain(sent)).filter(|item| item.kind == Kind::Notice);
    let leaves = |by, revive| leaves(state, facts, by, revive, &first.id);
    Some(ActorHead {
        row: first.id.clone(),
        cmid: first.cmid.clone(),
        notices: notices.map(|item| item.id.clone()).collect(),
        requested,
        came_back: view.returned_head().is_some_and(|back| back.passes),
        refused,
        slow: false,
        by_wake: refused && leaves(Drain::SlowRetry, true),
        // As maintenance does it in the Hub.
        after_wait: leaves(after, true),
        by_itself: leaves(Drain::Automatic, false),
        awaits_target: state.requests.awaits_target,
        reason: view.returned_head().and_then(|back| back.reason.clone()),
        cut_off: state.cut_off(),
        stop_asked: state.stop_asked,
        failed_again: view.holds_unasked_head(),
        prompts_held_mark: None,
    })
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Queues<B, E> {
    #[must_use]
    pub const fn new(host: Arc<ActorRuntimeHost<B, E>>, scope: String, hub: Hub) -> Self {
        Self { host, scope, hub }
    }

    fn read(host: &ActorRuntimeHost<B, E>, scope: &str, hub: &Hub) -> Result<Heads> {
        let owned = host.ledger().read(rows::owned)?;
        let mut heads = Heads::with_capacity(owned.len());
        for (session, has_items) in owned {
            // Maintenance asks every two seconds, and most sessions are empty.
            if !has_items {
                heads.insert(session, None);
                continue;
            }
            // Nothing leaves there, and a restore brings it back here.
            if hub.session_is_trashed(&session) {
                heads.insert(session, None);
                continue;
            }
            let actor = format!("{PREFIX}{session}");
            let state = host.actor_state(&actor, scope)?;
            // One session that cannot be read must not stop the others.
            let first = match load_known(Some(hub), &session, state) {
                Ok(state) => {
                    let payer = PromptPayer::new(actor, hub.session_account(&session));
                    let held = host.ledger().read(|db| prompts_held(db, &payer))?;
                    let holds = |db: &_| prompt_holds(db, &payer);
                    let holds = held.then(|| host.ledger().read(holds)).transpose()?;
                    let mark = held_mark(holds.iter().flatten().map(|hold| hold.id));
                    let head = head(&state, (&hub.actor_facts(&session).context, held));
                    head.map(|head| ActorHead {
                        prompts_held_mark: mark,
                        ..head
                    })
                }
                Err(error) => {
                    tracing::error!(session, %error, "a session actor cannot be read");
                    None
                }
            };
            heads.insert(session, first);
        }
        Ok(heads)
    }
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> ActorQueues for Queues<B, E> {
    fn heads(&self) -> BoxFuture<'_, Result<Heads>> {
        let (host, scope) = (Arc::clone(&self.host), self.scope.clone());
        let hub = self.hub.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || Self::read(&host, &scope, &hub)).await?
        })
    }

    fn go_on(&self, drain: ActorDrain) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            let ActorDrain {
                session,
                row,
                by,
                revive,
            } = drain;
            let at = now_ms();
            // A second one for the same row finds it gone, or decides anew.
            let op = format!("drain/{row}/{at}");
            let command = Command::Decide {
                rule: rule(by, &row, revive),
                open: true,
                unread: false,
                context: self.hub.actor_facts(&session).context,
                text: None,
                request: None,
                again: false,
            };
            let reply = give(&self.host, &self.scope, &session, (&op, at), &command).await?;
            Ok(matches!(reply, Some(Reply::Done { sent: Some(_), .. })))
        })
    }
}
