//! Only the two writer phases run on blocking workers. The Pack evaluates
//! between them without a Home lock, using the caller's original input.
use super::{
    ActorPackExecutor, ActorRuntimeHost, ActorSnapshot, Home, InFlight, Turn, envelope, now_ms,
};
use crate::actor_ledger::{Authority, Receipt, TransitionPriority};
use crate::home_admission::AdmissionOrigin;
use anyhow::Result;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use std::{
    ops::ControlFlow,
    sync::{Arc, atomic::Ordering},
};
use tokio::task::spawn_blocking;

// Own only the metadata required by the writer, not a second Pack input.
pub(super) struct TurnContext {
    pub(super) actor: String,
    pub(super) owner_scope: String,
    peer: Option<(String, u64)>,
    pub(super) home_epoch: i64,
    pub(super) op_id: String,
    pub(super) created_at_ms: i64,
    pub(super) priority: TransitionPriority,
}

impl From<&Turn<'_>> for TurnContext {
    fn from(turn: &Turn<'_>) -> Self {
        Self {
            actor: turn.actor.into(),
            owner_scope: turn.owner_scope.into(),
            peer: match turn.origin {
                AdmissionOrigin::LocalLoopback => None,
                AdmissionOrigin::RemotePeer {
                    peer_node_id,
                    presentation_generation,
                } => Some((peer_node_id.into(), presentation_generation)),
            },
            home_epoch: turn.home_epoch,
            op_id: turn.op_id.into(),
            created_at_ms: turn.created_at_ms,
            priority: turn.priority,
        }
    }
}

impl TurnContext {
    fn authorize(&self, home: &mut Home, now: i64) -> Result<Authority<'_>> {
        let origin = match &self.peer {
            None => AdmissionOrigin::LocalLoopback,
            Some((id, generation)) => AdmissionOrigin::RemotePeer {
                peer_node_id: id,
                presentation_generation: *generation,
            },
        };
        Ok(home.admission.authorize(&self.owner_scope, &origin, now)?)
    }

    fn prepare(
        &self,
        home: &mut Home,
        digest: [u8; 32],
    ) -> Result<ControlFlow<Receipt, ActorSnapshot>> {
        let auth = self.authorize(home, now_ms())?;
        anyhow::ensure!(!home.resources_fenced, "reopen Home after K3 failure");
        let snapshot = envelope::snapshot(&home.writer, self, auth)?;
        Ok(match envelope::replay(&home.writer, self, digest)? {
            Some(receipt) => ControlFlow::Break(receipt),
            None => ControlFlow::Continue(snapshot),
        })
    }
}

impl<B: PoolBackend, E: ActorPackExecutor> ActorRuntimeHost<B, E> {
    pub async fn turn(&self, turn: &Turn<'_>) -> Result<Receipt> {
        let digest = envelope::digest(turn)?;
        let context = Arc::new(TurnContext::from(turn));
        const MAX_HANDOFFS: usize = 3;
        let mut handoffs = 0;
        loop {
            let home = self.home.clone();
            let request = context.clone();
            let snapshot =
                match spawn_blocking(move || request.prepare(&mut home.lock(), digest)).await?? {
                    ControlFlow::Break(receipt) => return Ok(receipt),
                    ControlFlow::Continue(snapshot) => snapshot,
                };
            let lease = self.pool.acquire()?;
            self.turns.fetch_add(1, Ordering::SeqCst);
            let count = InFlight(self.turns.clone());
            let output = match self
                .executor
                .execute(lease.instance(), &snapshot, turn.op_id, &turn.input)
                .await
            {
                Ok(output) => output,
                Err(error) => {
                    // Only pure evaluation is repeatable. A rollback can reuse
                    // a digest and color, so compare exact launches.
                    let failed = lease.instance().launch_id;
                    drop(lease);
                    if handoffs == MAX_HANDOFFS
                        || !self
                            .pool
                            .acquire()
                            .is_ok_and(|active| active.instance().launch_id != failed)
                    {
                        return Err(error);
                    }
                    handoffs += 1;
                    continue;
                }
            };
            let home = self.home.clone();
            return spawn_blocking(move || {
                // Cancellation cannot retire the generation during a queued commit.
                let _flight = (lease, count);
                let mut home = home.lock();
                let admitted_now = now_ms();
                let auth = context.authorize(&mut home, admitted_now)?;
                // Another turn may have won while this Pack ran. Recheck before
                // validating its proposal against the now-current resource leases.
                if let Some(receipt) = envelope::replay(&home.writer, &context, digest)? {
                    envelope::snapshot(&home.writer, &context, auth)?;
                    return Ok(receipt);
                }
                envelope::commit(
                    &mut home,
                    auth,
                    &context,
                    snapshot,
                    output,
                    digest,
                    admitted_now,
                )
            })
            .await?;
        }
    }
}
