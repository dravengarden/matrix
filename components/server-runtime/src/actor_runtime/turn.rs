//! A turn holds its actor's lane from the read to the commit. The Pack
//! evaluates in between, using the caller's original input.
use super::{
    ActorPackExecutor, ActorRuntimeHost, ActorSnapshot, CoreRows, CrashPoint, InFlight, Turn,
    TurnAdmission, admission::RevokedDevices, envelope, now_ms,
};
use crate::actor_ledger::{Authority, Ledger, Receipt, TransitionPriority, component_of};
use crate::home_admission::AdmissionOrigin;
use anyhow::Result;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use parking_lot::Mutex;
use std::{
    ops::ControlFlow,
    sync::{Arc, atomic::Ordering},
};
use tokio::task::spawn_blocking;

/// The authenticated origin of a request: this host, or a peer device.
#[derive(Clone)]
pub(super) struct Peer(Option<(String, u64)>);

impl Peer {
    pub(super) fn of(origin: &AdmissionOrigin<'_>) -> Self {
        Self(match *origin {
            AdmissionOrigin::LocalLoopback => None,
            AdmissionOrigin::RemotePeer {
                peer_node_id,
                presentation_generation,
            } => Some((peer_node_id.into(), presentation_generation)),
        })
    }

    /// What the ledger checks again at the commit.
    pub(super) fn authority<'a>(&'a self, owner_scope: &'a str) -> Result<Authority<'a>> {
        let (device, generation) = match &self.0 {
            None => ("matrix.local-loopback", 1),
            Some((id, generation)) => (id.as_str(), i64::try_from(*generation)?),
        };
        Ok(Authority {
            owner_scope,
            device,
            generation,
        })
    }

    fn origin(&self) -> AdmissionOrigin<'_> {
        match &self.0 {
            None => AdmissionOrigin::LocalLoopback,
            Some((id, generation)) => AdmissionOrigin::RemotePeer {
                peer_node_id: id,
                presentation_generation: *generation,
            },
        }
    }
}

// Own only the metadata required by the writer, not a second Pack input.
pub(super) struct TurnContext {
    pub(super) actor: String,
    pub(super) owner_scope: String,
    pub(super) peer: Peer,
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
            peer: Peer::of(&turn.origin),
            home_epoch: turn.home_epoch,
            op_id: turn.op_id.into(),
            created_at_ms: turn.created_at_ms,
            priority: turn.priority,
            component: component.into(),
            first,
            delivery: turn.delivery,
        }
    }
}

/// What both ends of a turn need, for use on a blocking worker.
#[derive(Clone)]
struct Gate {
    ledger: Ledger,
    admission: Arc<Mutex<TurnAdmission>>,
    revoked: RevokedDevices,
}

impl Gate {
    fn authorize<'a>(&self, turn: &'a TurnContext, now: i64) -> Result<Authority<'a>> {
        let mut admission = self.admission.lock();
        Ok(admission.authorize(&turn.owner_scope, &turn.peer.origin(), now)?)
    }

    fn prepare(
        &self,
        turn: &TurnContext,
        digest: [u8; 32],
    ) -> Result<ControlFlow<Receipt, ActorSnapshot>> {
        let auth = self.authorize(turn, now_ms())?;
        self.revoked.check(auth)?;
        let snapshot = envelope::snapshot(&self.ledger, turn, auth)?;
        let recorded = self.ledger.read(|db| component_of(db, &turn.actor))?;
        anyhow::ensure!(
            recorded.map_or(turn.first || snapshot.version == 0, |c| c == turn.component),
            "component mismatch"
        );
        Ok(match envelope::replay(&self.ledger, turn, digest)? {
            Some(receipt) => ControlFlow::Break(receipt),
            None => ControlFlow::Continue(snapshot),
        })
    }
}

impl<B: PoolBackend, E: ActorPackExecutor> ActorRuntimeHost<B, E> {
    pub async fn turn(&self, turn: &Turn<'_>) -> Result<Receipt> {
        self.turn_with(turn, None).await
    }

    /// Run a turn, and write `rows` in the same commit.
    pub async fn turn_with(&self, turn: &Turn<'_>, rows: Option<CoreRows>) -> Result<Receipt> {
        let digest = envelope::digest(turn)?;
        let slot = self.slot(turn.component)?;
        let pool = &slot.pool;
        let first = std::ptr::eq(slot, self.first());
        let context = Arc::new(TurnContext::new(turn, &slot.component, first));
        let lane = self.lanes.enter(turn.actor, turn.priority).await;
        let gate = Gate {
            ledger: self.ledger.clone(),
            admission: self.admission.clone(),
            revoked: self.revoked.clone(),
        };
        const MAX_HANDOFFS: usize = 3;
        let mut handoffs = 0;
        loop {
            let (reader, request) = (gate.clone(), context.clone());
            let read = move || reader.prepare(&request, digest);
            let snapshot = match spawn_blocking(read).await?? {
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
            let input = turn.input.clone();
            return spawn_blocking(move || {
                // Cancellation can neither retire the generation nor let the
                // actor's next turn start during a queued commit.
                let _held = (lease, count, lane);
                let admitted_now = now_ms();
                gate.authorize(&context, admitted_now)?;
                let proposal = envelope::Admitted::new(
                    gate.ledger.cas(),
                    context,
                    snapshot,
                    &input,
                    output,
                    digest,
                    admitted_now,
                )?;
                CrashPoint::BeforeCommit.hit();
                let receipt = proposal.commit(&gate.ledger, gate.revoked, rows)?;
                CrashPoint::AfterCommit.hit();
                Ok(receipt)
            })
            .await?;
        }
    }
}
