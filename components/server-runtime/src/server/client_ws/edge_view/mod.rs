//! Unwired client reader. One view belongs to one authorized subscription.
//! Subscribe before reading. Wakeups may be repeated, lost to lag or merged:
//! each read captures current state and only publishes complete batches.
#![allow(dead_code)] // Dark until the migration selects this reader.

use std::collections::VecDeque;
use std::sync::Arc;

use anyhow::{Result, ensure};
use tokio::sync::{broadcast, watch};

use super::{Message, send_json};
use crate::{
    actor_ledger::Ledger,
    core::{FanoutFrame, Hub, Outbound},
    product_auth::ProductPrincipal,
};

pub(in crate::server) mod global;
mod projection;
use projection::Snapshot;
#[cfg(test)]
pub(in crate::server) mod tests;

/// The receipt versions committed data. The other fields distinguish
/// concurrent Hub-only changes and positions from a lost in-memory view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server) struct Position {
    pub ledger: u64,
    hub: u64,
    token: uuid::Uuid,
}

pub(in crate::server) struct Batch {
    through: Position,
    messages: VecDeque<Arc<Outbound>>,
}

impl Batch {
    /// Return a resumable position only after sending the complete batch.
    /// Keep the unsent suffix on error. Resume that batch only for the
    /// same authorized subscription. After memory loss bootstrap anew.
    pub async fn send<S>(&mut self, sink: &mut S) -> Result<Position>
    where
        S: futures::SinkExt<Message> + Unpin,
    {
        while let Some(message) = self.messages.front() {
            send_json(sink, message.as_ref())
                .await
                .map_err(|()| anyhow::anyhow!("client disconnected"))?;
            self.messages.pop_front();
        }
        Ok(self.through)
    }
}

const RETAIN: usize = 32;

pub(in crate::server) struct View {
    ledger: Ledger,
    hub: Hub,
    scope: String,
    principal: ProductPrincipal,
    open: Option<String>,
    deltas: bool,
    commits: watch::Receiver<()>,
    events: broadcast::Receiver<Arc<FanoutFrame>>,
    pending: Vec<String>,
    lagged: bool,
    global_retry: Option<std::time::Duration>,
    current: Option<(Position, Snapshot)>,
    history: VecDeque<(Position, Vec<Arc<Outbound>>)>,
}

impl View {
    pub fn new(
        ledger: Ledger,
        hub: Hub,
        scope: String,
        principal: ProductPrincipal,
        open: Option<String>,
        deltas: bool,
    ) -> Self {
        Self {
            commits: ledger.committed(),
            events: hub.subscribe(),
            ledger,
            hub,
            scope,
            principal,
            open,
            deltas,
            pending: Vec::new(),
            lagged: false,
            global_retry: None,
            current: None,
            history: VecDeque::new(),
        }
    }

    // A queue patch can be the only remaining evidence of a confirmation.
    // A watch wakeup can win the select, so read also drains buffered frames.
    fn observe(&mut self, frame: &FanoutFrame) -> bool {
        if self
            .current
            .as_ref()
            .is_some_and(|(_, s)| s.global.is_some())
            && global::wake(frame.outbound())
        {
            return true;
        }
        if let Outbound::SyncPatch {
            state, confirmed, ..
        } = frame.outbound()
        {
            if self
                .open
                .as_deref()
                .is_some_and(|id| state.strip_prefix("queue:") == Some(id))
            {
                for id in confirmed {
                    if !self.pending.contains(id) {
                        self.pending.push(id.clone());
                    }
                }
                return true;
            }
            return state == "title" || state == "order";
        }
        frame.sessions_seq().is_some()
    }

    fn reset(&mut self) {
        self.pending.clear();
        self.events = self.events.resubscribe();
        self.lagged = true;
    }

    pub async fn changed(&mut self) -> Result<()> {
        match self.global_retry {
            None => self.wait_for_change().await,
            Some(delay) if delay.is_zero() => Ok(()),
            Some(delay) => tokio::time::timeout(delay, self.wait_for_change())
                .await
                .unwrap_or(Ok(())),
        }
    }

    async fn wait_for_change(&mut self) -> Result<()> {
        while !self.lagged && self.pending.is_empty() {
            tokio::select! {
                result = self.commits.changed() => return Ok(result?),
                event = self.events.recv() => match event {
                    Ok(frame) => if self.observe(&frame) { break; },
                    Err(broadcast::error::RecvError::Lagged(_)) => self.reset(),
                    Err(error) => return Err(error.into()),
                }
            }
        }
        Ok(())
    }

    // Global inputs can predate these buffered publications, including on
    // the first read when there is no installed projection yet.
    fn drain(&mut self) -> bool {
        let mut raced = false;
        // Bound work to what was waiting when this read began.
        for _ in 0..self.events.len() {
            match self.events.try_recv() {
                Ok(frame) => {
                    raced |= frame.sessions_seq().is_some() || global::wake(frame.outbound());
                    self.observe(&frame);
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => {
                    self.reset();
                    return true;
                }
                Err(_) => break,
            }
        }
        raced
    }

    /// A failed read or projection leaves the prior position untouched.
    /// Re-authentication, a different open session or another Home needs
    /// a new view. Never reuse a retained suffix under another principal.
    pub async fn read(
        &mut self,
        principal: &ProductPrincipal,
        after: Option<Position>,
    ) -> Result<Batch> {
        ensure!(principal == &self.principal, "client identity changed");
        self.drain();
        let next = self.capture().await?;
        self.publish(next, after)
    }

    async fn capture(&self) -> Result<Snapshot> {
        let (ledger, hub) = (self.ledger.clone(), self.hub.clone());
        let (scope, person, open) = (
            self.scope.clone(),
            self.principal.clone(),
            self.open.clone(),
        );
        tokio::task::spawn_blocking(move || {
            Snapshot::read(&ledger, &hub, &scope, &person, open.as_deref())
        })
        .await?
    }

    fn publish(&mut self, next: Snapshot, after: Option<Position>) -> Result<Batch> {
        let carry = self
            .current
            .as_ref()
            .is_some_and(|(_, old)| next.same_queue(old, self.open.as_deref()));
        self.install(next, carry)?;
        let (through, snapshot) = self.current.as_ref().expect("installed snapshot");
        let messages = if after == Some(*through) {
            VecDeque::new()
        } else if let Some(index) = self.history.iter().position(|(p, _)| Some(*p) == after) {
            self.history
                .iter()
                .skip(index)
                .flat_map(|(_, messages)| messages.iter().cloned())
                .collect()
        } else {
            let receipts = if carry { self.pending.as_slice() } else { &[] };
            snapshot
                .bootstrap(receipts)
                .into_iter()
                .map(Arc::new)
                .collect()
        };
        self.pending.clear();
        self.lagged = false;
        Ok(Batch {
            through: *through,
            messages,
        })
    }

    fn install(&mut self, next: Snapshot, carry: bool) -> Result<()> {
        if let Some((position, old)) = &self.current {
            ensure!(
                next.receipt >= position.ledger && next.watermark >= position.hub,
                "read position regressed"
            );
            let receipts = if carry { self.pending.as_slice() } else { &[] };
            let mut messages = if self.lagged {
                next.bootstrap(receipts)
            } else {
                next.changes(old, self.deltas, receipts)?
            };
            let advanced = match (&next.global, &old.global) {
                (Some(new), Some(prior)) => {
                    let changes = new.changes(prior)?;
                    if !self.lagged {
                        messages.extend(changes);
                    }
                    new.advanced(prior)
                }
                (None, None) => false,
                _ => anyhow::bail!("subscription changed"),
            };
            let compatible = next.compatible(old);
            if compatible && !advanced && messages.is_empty() && next.receipt == position.ledger {
                return Ok(());
            }
            if !compatible || self.lagged {
                self.history.clear();
            }
            if self.history.len() == RETAIN {
                self.history.pop_front();
            }
            if compatible || next.global.is_none() {
                self.history
                    .push_back((*position, messages.into_iter().map(Arc::new).collect()));
            }
        }
        let position = Position {
            ledger: next.receipt,
            hub: next.watermark,
            token: uuid::Uuid::new_v4(),
        };
        self.current = Some((position, next));
        Ok(())
    }
}
