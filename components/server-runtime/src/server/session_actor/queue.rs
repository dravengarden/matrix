//! What maintenance hears about the queues of session actors, and how it lets
//! them go on. The actor's own rules say what may leave; the handler asks the
//! gates again before anything does.
use std::sync::Arc;

use anyhow::Result;
use futures::future::BoxFuture;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;

use super::{Command, PREFIX, load};
use crate::{
    actor_ledger::TransitionPriority,
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost, Turn},
    home_admission::AdmissionOrigin,
    matrix_session_rules::{
        Now, Rules as _,
        queue::Drain,
        session::{Command as Rule, Context, Effect, Facts, Input, Session, State},
    },
    server::session_maintenance::actor_queues::{ActorDrain, ActorHead, ActorQueues, Heads},
    session_rows as rows,
};

pub struct Queues<B, E> {
    host: Arc<ActorRuntimeHost<B, E>>,
    scope: String,
}

fn rule(by: Drain, row: &str) -> Rule {
    Rule::Drain {
        by,
        row: Some(row.to_owned()),
        // As maintenance does it in the Hub.
        revive: by != Drain::Automatic,
    }
}

/// Maintenance asks the Controller itself about the conversation.
const FACTS: Facts = Facts {
    open: true,
    unread: false,
    context: Context::Open,
    known: Vec::new(),
};

fn leaves(state: &State, by: Drain, row: &str) -> bool {
    let input = Input {
        facts: FACTS,
        command: rule(by, row),
    };
    let decided = Session::decide(state, input, Now::from_unix_ms(now_ms()));
    let send = |effect: &Effect| matches!(effect, Effect::Send { .. });
    decided.is_ok_and(|out| out.effects.iter().any(send))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn head(state: &State) -> Option<ActorHead> {
    let first = state.queue.first()?;
    let requested = first.request.is_some();
    let after = if requested {
        Drain::RepeatedRequest
    } else {
        Drain::Retry
    };
    Some(ActorHead {
        row: first.id.clone(),
        cmid: first.cmid.clone(),
        requested,
        came_back: state.returned_head().is_some_and(|back| back.passes),
        refused: state.returned_head().is_some_and(|back| !back.passes),
        after_wait: leaves(state, after, &first.id),
        by_itself: leaves(state, Drain::Automatic, &first.id),
        awaits_target: state.requests.awaits_target,
        reason: state.returned_head().and_then(|back| back.reason.clone()),
        cut_off: state.cut_off(),
        stop_asked: state.stop_asked,
    })
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Queues<B, E> {
    #[must_use]
    pub const fn new(host: Arc<ActorRuntimeHost<B, E>>, scope: String) -> Self {
        Self { host, scope }
    }

    fn read(host: &ActorRuntimeHost<B, E>, scope: &str) -> Result<Heads> {
        let owned = host.ledger().read(rows::owned)?;
        let mut heads = Heads::with_capacity(owned.len());
        for (session, has_items) in owned {
            // Maintenance asks every two seconds, and most sessions are empty.
            if !has_items {
                heads.insert(session, None);
                continue;
            }
            let state = host.actor_state(&format!("{PREFIX}{session}"), scope)?;
            // One session that cannot be read must not stop the others.
            let first = match load(state) {
                Ok(state) => head(&state),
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
        Box::pin(
            async move { tokio::task::spawn_blocking(move || Self::read(&host, &scope)).await? },
        )
    }

    fn go_on(&self, drain: ActorDrain) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            let ActorDrain { session, row, by } = drain;
            let actor = format!("{PREFIX}{session}");
            let at = now_ms();
            // A second one for the same row finds it gone, or decides anew.
            let op = format!("session/{session}/drain/{row}/{at}");
            let command = Command::Decide {
                rule: rule(by, &row),
                open: FACTS.open,
                unread: FACTS.unread,
                context: FACTS.context,
                text: None,
                request: None,
                again: false,
            };
            let turn = Turn {
                actor: &actor,
                component: Some("session"),
                delivery: None,
                owner_scope: &self.scope,
                origin: AdmissionOrigin::LocalLoopback,
                home_epoch: self.host.ledger().epoch(),
                op_id: &op,
                created_at_ms: at,
                priority: TransitionPriority::Background,
                input: serde_json::to_value(command)?,
            };
            self.host.turn_reply(&turn, None).await?;
            Ok(())
        })
    }
}
