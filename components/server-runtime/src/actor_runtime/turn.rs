//! Only the two writer phases run on blocking workers. The Pack evaluates
//! between them without a Home lock, using the caller's original input.
use super::{
    ActorPackExecutor, ActorRuntimeHost, ActorSnapshot, Home, InFlight, Turn, envelope, now_ms,
};
use crate::actor_ledger::{Authority, Receipt, TransitionPriority, component_of};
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
    pub(super) component: String,
    /// An actor without a recorded component belongs to the first one.
    first: bool,
    pub(super) delivery: Option<i64>,
}

impl TurnContext {
    pub(super) fn new(turn: &Turn<'_>, component: &str, first: bool) -> Self {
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
            component: component.into(),
            first,
            delivery: turn.delivery,
        }
    }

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
        let recorded = home
            .writer
            .checkpoints()
            .with_reader(|db| component_of(db, &self.actor))?;
        anyhow::ensure!(
            recorded.map_or(self.first || snapshot.version == 0, |c| c == self.component),
            "component mismatch"
        );
        Ok(match envelope::replay(&home.writer, self, digest)? {
            Some(receipt) => ControlFlow::Break(receipt),
            None => ControlFlow::Continue(snapshot),
        })
    }
}

impl<B: PoolBackend, E: ActorPackExecutor> ActorRuntimeHost<B, E> {
    pub async fn turn(&self, turn: &Turn<'_>) -> Result<Receipt> {
        let digest = envelope::digest(turn)?;
        let slot = self.slot(turn.component)?;
        let pool = &slot.pool;
        let first = std::ptr::eq(slot, self.first());
        let context = Arc::new(TurnContext::new(turn, &slot.component, first));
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
            let lease = pool.acquire()?;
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
                        || !pool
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
            let committed = self.committed.clone();
            let input = turn.input.clone();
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
                let receipt = envelope::commit(
                    &mut home,
                    auth,
                    &context,
                    snapshot,
                    (&input, output),
                    digest,
                    admitted_now,
                )?;
                committed.send_replace(());
                Ok(receipt)
            })
            .await?;
        }
    }
}
