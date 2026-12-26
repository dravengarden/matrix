//! Public ledger boundary for the trusted host. Only a scoped Transaction
//! crosses into a row writer. The host supplies authenticated identities,
//! canonical request digests, recovery evidence and the contract checker.
use crate::actor_ledger::{self as inner, LedgerReads as _};
use anyhow::Result;
use std::{cell::OnceCell, marker::PhantomData, path::Path};

#[cfg(test)]
mod client;

#[non_exhaustive]
pub struct Authority<'a>(inner::Authority<'a>);

impl<'a> Authority<'a> {
    pub fn new(scope: &'a str, device: &'a str, generation: i64) -> Self {
        Self(inner::Authority {
            owner_scope: scope,
            device,
            generation,
        })
    }
}

/// A pinned object. Passing a digest alone does not keep the bytes alive.
#[non_exhaustive]
pub struct Object(inner::ObjectRef);

impl Object {
    pub fn digest(&self) -> &str {
        self.0.digest()
    }
}

/// Read a known object without taking the writer lease.
pub fn read_object(home: &Path, digest: &str) -> Result<Vec<u8>> {
    inner::LocalCas::reader(home).read(digest)
}

#[non_exhaustive]
pub enum Class {
    Idempotent,
    Authoritative,
    Unverifiable,
}

#[non_exhaustive]
pub struct Turn<'a> {
    authority: inner::Authority<'a>,
    actor: &'a str,
    epoch: i64,
    revision: i64,
    operation: &'a str,
    digest: [u8; 32],
    at_ms: i64,
    messages: Vec<inner::Message<'a>>,
    wakes: Vec<inner::Wake<'a>>,
    objects: Vec<inner::ObjectRef>,
    effects: Vec<inner::EffectIntent<'a>>,
    meta: inner::TurnMeta<'a>,
    priority: inner::TransitionPriority,
}

impl<'a> Turn<'a> {
    pub fn new(
        authority: &Authority<'a>,
        actor: &'a str,
        epoch: i64,
        revision: i64,
        operation: &'a str,
        digest: [u8; 32],
        at_ms: i64,
    ) -> Self {
        Self {
            authority: authority.0,
            actor,
            epoch,
            revision,
            operation,
            digest,
            at_ms,
            messages: vec![],
            wakes: vec![],
            objects: vec![],
            effects: vec![],
            meta: inner::TurnMeta::default(),
            priority: inner::TransitionPriority::Foreground,
        }
    }

    pub fn background(&mut self) {
        self.priority = inner::TransitionPriority::Background;
    }
    pub fn component(&mut self, name: &'a str) {
        self.meta.component = Some(name);
    }
    pub fn take(&mut self, delivery: i64) {
        self.meta.delivery = Some(delivery);
    }
    pub fn record(&mut self, bytes: &'a [u8]) {
        self.meta.record = Some(bytes);
    }
    pub fn send(&mut self, recipient: &'a str, payload: &'a [u8]) {
        self.messages.push(inner::Message { recipient, payload });
    }
    pub fn wake(&mut self, at_ms: i64, payload: &'a [u8]) {
        self.wakes.push(inner::Wake { at_ms, payload });
    }
    pub fn keep(&mut self, object: Object) {
        self.objects.push(object.0);
    }
    pub fn intent(
        &mut self,
        effect_id: &'a str,
        class: Class,
        payload: &'a [u8],
        reservation: i64,
    ) {
        let class = match class {
            Class::Idempotent => inner::EffectClass::Idempotent,
            Class::Authoritative => inner::EffectClass::Authoritative,
            Class::Unverifiable => inner::EffectClass::Unverifiable,
        };
        self.effects.push(inner::EffectIntent {
            effect_id,
            class,
            payload,
            reservation,
        });
    }
}

#[non_exhaustive]
pub struct Receipt {
    pub id: i64,
    pub revision: i64,
    pub replay: bool,
}

/// Host registration. Only the host selects D. Row code receives no
/// connection, table selector, schema interpreter or transaction cast.
pub trait Tables: 'static {
    const NAME: &'static str;
}

struct Domain<D>(PhantomData<D>);
impl<D: Tables> inner::CoreTables for Domain<D> {
    const NAME: &'static str = D::NAME;
    const STEPS: &'static [&'static str] = &[];
}

#[non_exhaustive]
#[must_use]
pub enum Sent {
    Queued,
    Held,
    Deleted,
}

/// Scope, sender (None for host rows), recipient and payload. A rejection
/// aborts the enclosing commit. A wake targets the actor itself.
pub type Check = fn(&str, Option<&str>, &str, &[u8]) -> Result<()>;

#[non_exhaustive]
pub struct Transaction<'a, D: Tables> {
    rows: &'a inner::CoreTx<'a, Domain<D>>,
    scope: &'a str,
    check: Check,
    failure: &'a OnceCell<String>,
}

impl<D: Tables> Transaction<'_, D> {
    // Even a caller that discards the Result cannot commit earlier statements
    // from a failed operation. Preserve the original error for callers using ?.
    fn track<T>(&self, result: Result<T>) -> Result<T> {
        result.inspect_err(|error| {
            self.failure.get_or_init(|| format!("{error:#}"));
        })
    }

    pub fn hold(&self, holder: &str, object: Object) -> Result<()> {
        self.track(self.rows.hold(holder, object.0))
    }
    pub fn hold_staged(&self, holder: &str, digest: &str) -> Result<()> {
        self.track(self.rows.hold_staged(holder, digest))
    }
    pub fn release(&self, holder: &str) -> Result<()> {
        self.track(self.rows.release(holder))
    }
    pub fn send(&self, component: &str, recipient: &str, payload: &[u8]) -> Result<Sent> {
        self.track((self.check)(self.scope, None, recipient, payload))?;
        Ok(
            match self.track(self.rows.send(&inner::CoreMessage {
                owner_scope: self.scope,
                component,
                recipient,
                payload,
            }))? {
                inner::CoreSent::Queued => Sent::Queued,
                inner::CoreSent::Held => Sent::Held,
                inner::CoreSent::Deleted => Sent::Deleted,
            },
        )
    }
}

#[non_exhaustive]
pub struct Writer {
    writer: inner::HomeWriter,
    check: Check,
}

impl Writer {
    /// Pass the highest issued epoch for a restore, None for a live open.
    pub fn open(
        home: &Path,
        daily_limit: i64,
        wal_frames: u64,
        restore_floor: Option<i64>,
        deleted: &[&str],
        revoked: &[(&str, i64)],
        check: Check,
    ) -> Result<Self> {
        let startup = match restore_floor {
            Some(epoch_floor) => inner::Startup::Restore { epoch_floor },
            None => inner::Startup::Live,
        };
        let writer = inner::HomeWriter::open(
            home,
            daily_limit,
            wal_frames,
            startup,
            inner::RecoveryEvidence { deleted, revoked },
        )?;
        Ok(Self { writer, check })
    }

    pub fn epoch(&self) -> Result<i64> {
        self.writer.epoch()
    }

    pub fn stage(&self, bytes: &[u8]) -> Result<Object> {
        self.writer.cas().stage(bytes).map(Object)
    }

    /// The receipt, queued work and scoped rows are all committed together.
    /// A replay never re-evaluates a contract or repeats the row callback.
    pub fn commit<D: Tables>(
        &mut self,
        turn: Turn<'_>,
        state: &[u8],
        write: impl FnOnce(Transaction<'_, D>) -> Result<()>,
    ) -> Result<Receipt> {
        inner::HomeWriter::validate_core_domain::<Domain<D>>()?;
        let check = self.check;
        let scope = turn.authority.owner_scope;
        self.writer.atomically(|writer| {
            let receipt = writer.commit_turn(
                &inner::Transition {
                    priority: turn.priority,
                    authority: turn.authority,
                    actor: turn.actor,
                    home_epoch: turn.epoch,
                    expected_revision: turn.revision,
                    op_id: turn.operation,
                    request_digest: turn.digest,
                    created_at_ms: turn.at_ms,
                    state,
                    messages: &turn.messages,
                    wakes: &turn.wakes,
                    effects: &turn.effects,
                    objects: &turn.objects,
                },
                turn.meta,
            )?;
            if !receipt.replay {
                for message in turn.messages {
                    check(scope, Some(turn.actor), message.recipient, message.payload)?;
                }
                for wake in turn.wakes {
                    check(scope, Some(turn.actor), turn.actor, wake.payload)?;
                }
                writer.core::<Domain<D>, _>(|rows| {
                    let failure = OnceCell::new();
                    write(Transaction {
                        rows,
                        scope,
                        check,
                        failure: &failure,
                    })?;
                    if let Some(reason) = failure.into_inner() {
                        anyhow::bail!("ledger row operation failed: {reason}");
                    }
                    Ok(())
                })?;
            }
            Ok(Receipt {
                id: receipt.id,
                revision: receipt.revision,
                replay: receipt.replay,
            })
        })
    }

    pub fn due(&self, now_ms: i64, limit: usize) -> Result<Vec<Delivery>> {
        Ok(self
            .writer
            .due_deliveries(now_ms, limit)?
            .into_iter()
            .map(|d| Delivery {
                id: d.id,
                operation: d.op_id,
                kind: d.kind.as_str(),
                actor: d.actor,
                sender: d.sender,
                scope: d.owner_scope,
                component: d.component,
                payload: d.payload,
                at_ms: d.at_ms,
                attempts: d.attempts,
                undelivered: d.undelivered,
            })
            .collect())
    }

    pub fn holds(&self) -> Result<Vec<Hold>> {
        Ok(inner::holds(self.writer.db())?
            .into_iter()
            .map(|h| Hold {
                id: h.id,
                actor: h.actor,
                reason: h.reason.as_str(),
                source: h.source,
                points: h.points,
                held_at_ms: h.held_at_ms,
                until_ms: h.until_ms,
                enforced: h.enforced,
            })
            .collect())
    }

    pub fn release_hold(&mut self, id: i64) -> Result<bool> {
        Ok(self.writer.release_hold(id)?.is_some())
    }

    pub fn attempt(&self, authority: &Authority<'_>, id: &str) -> Result<Attempt> {
        Ok(Attempt(self.writer.effect(authority.0, id)?.attempt))
    }

    pub fn start(&mut self, previous: &Attempt) -> Result<Attempt> {
        self.writer.start_attempt(&previous.0).map(Attempt)
    }

    pub fn mark_may_have_sent(&mut self, attempt: &Attempt) -> Result<()> {
        self.writer.mark_may_have_sent(&attempt.0)
    }

    pub fn complete(&mut self, attempt: &Attempt, outcome: Outcome, charge: i64) -> Result<()> {
        self.writer.complete(
            &attempt.0,
            match outcome {
                Outcome::NotSent => inner::EffectOutcome::NotSent,
                Outcome::Applied => inner::EffectOutcome::Applied,
                Outcome::NotApplied => inner::EffectOutcome::NotApplied,
                Outcome::Unknown => inner::EffectOutcome::Unknown,
                Outcome::PartiallyApplied => inner::EffectOutcome::PartiallyApplied,
            },
            charge,
        )
    }
}

#[non_exhaustive]
pub struct Attempt(inner::Attempt);

#[non_exhaustive]
pub enum Outcome {
    NotSent,
    Applied,
    NotApplied,
    Unknown,
    PartiallyApplied,
}

#[non_exhaustive]
pub struct Delivery {
    pub id: i64,
    pub operation: String,
    pub kind: &'static str,
    pub actor: String,
    pub sender: String,
    pub scope: String,
    pub component: Option<String>,
    pub payload: Vec<u8>,
    pub at_ms: i64,
    pub attempts: i64,
    pub undelivered: bool,
}

#[non_exhaustive]
pub struct Hold {
    pub id: i64,
    pub actor: String,
    pub reason: &'static str,
    pub source: String,
    pub points: i64,
    pub held_at_ms: i64,
    pub until_ms: Option<i64>,
    pub enforced: bool,
}

/// Keep this guard until all objects in the snapshot have been copied.
#[non_exhaustive]
pub struct Backup(inner::BackupReader);

impl Backup {
    pub fn vacuum_into(&mut self, target: &Path) -> Result<()> {
        self.0.vacuum_into(target)
    }
}

#[non_exhaustive]
pub struct Checkpoint {
    pub total_frames: u64,
    pub checkpointed_frames: u64,
    pub uncheckpointed_frames: u64,
    pub background_writes_paused: bool,
}

impl Writer {
    pub fn backup(&self) -> Result<Backup> {
        self.writer.checkpoints().backup().map(Backup)
    }

    pub fn status(&self) -> Checkpoint {
        let status = self.writer.checkpoints().status();
        Checkpoint {
            total_frames: status.total_frames,
            checkpointed_frames: status.checkpointed_frames,
            uncheckpointed_frames: status.uncheckpointed_frames,
            background_writes_paused: status.background_writes_paused,
        }
    }
}
