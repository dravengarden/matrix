//! Dark alternative to the Hub bridge. The lane has one handler for this kind
//! and claims an unverifiable effect once. Never fall back to the bridge.
//! A binding transfer must drain old flights before publishing its new owner.
use std::path::PathBuf;

use crate::session_binding::rows as binding;
use tokio::sync::oneshot;

use super::{
    Arc, BoxFuture, EffectHandler, EffectReply, EffectRequest, KIND, Ledger, Line, LocalCas,
    OwnedSemaphorePermit, PREFIX, Prompt, Semaphore, Text, rows,
};
use crate::{
    actor_ledger::{Connection, CoreTables, WriteClass},
    file_origin::Origins,
    ledger_format,
    matrix_session_rules::session::Stage,
    remote_runtime::handoff::{self, FinalGate, Handoff, NotWritten, Outcome},
    server::client_commands::build_prompt_blocks,
};
use anyhow::{Context as _, Result, bail, ensure};

mod record;
#[cfg(test)]
mod tests;

pub mod ports;
use super::{ACCOUNT_REFUSED, EffectOutcome, FROM_SEQ, PASSES, UNSTARTED, not_applied, refused};
use ports::*;
use record::Flight;
use serde_json::json;

fn unstarted(reason: &str) -> EffectReply {
    not_applied(json!({"reason":reason, PASSES:true, UNSTARTED:true}))
}

fn denial(r: Refusal) -> EffectReply {
    not_applied(json!({"reason":r.reason, PASSES:r.passes, ACCOUNT_REFUSED:r.account}))
}

pub struct Direct<T> {
    ledger: Ledger,
    origins: Arc<Origins>,
    floor: PathBuf,
    transport: Arc<T>,
}

impl<T: Ports> Direct<T> {
    /// Only after the reader and the session binding schema have shipped.
    /// The caller must first resolve any session hold from startup. Use the
    /// same origins that observed this Home, including its state directory.
    pub fn new(
        ledger: Ledger,
        origins: Arc<Origins>,
        floor: PathBuf,
        transport: Arc<T>,
    ) -> Result<Self> {
        ensure!(
            ledger_format::WRITES.contains(&ledger_format::PROMPT_SENDS),
            "direct sends disabled"
        );
        ledger.install_core::<record::Sends>()?;
        Ok(Self {
            ledger,
            origins,
            floor,
            transport,
        })
    }

    async fn prepare(&self, e: &Expected) -> Result<T::SessionIdentity, Refusal> {
        let unsupported = || Refusal {
            reason: "direct delivery requires Codex and the default account".into(),
            passes: false,
            account: false,
            unknown: None,
        };
        let line = self.transport.line(&e.session).ok_or_else(unsupported)?;
        if !handoff::PROVIDERS.contains(&line.provider.as_str())
            || line.account != crate::provider_account::ProviderAccountId::default().as_str()
        {
            return Err(unsupported());
        }
        let id = self
            .transport
            .prepare(&self.ledger, self.ledger.cas(), e.clone())
            .await?;
        if id.session() != e.session || id.provider() != line.provider || !id.account().is_default()
        {
            return Err(unsupported());
        }
        self.transport.admit_dispatch(&e.session).await?;
        Ok(id)
    }

    async fn send(
        &self,
        request: EffectRequest,
        place: OwnedSemaphorePermit,
    ) -> Result<EffectReply> {
        ensure!(
            Arc::ptr_eq(place.semaphore(), &self.transport.places()),
            "wrong dispatch lane"
        );
        let prompt: Prompt = serde_json::from_value(request.payload.clone())?;
        ensure!(
            prompt.kind == KIND
                && request.actor.strip_prefix(PREFIX) == Some(&prompt.session)
                && request.effect_id
                    == super::super::prompt_effect(
                        &prompt.session,
                        prompt.generation,
                        prompt.epoch
                    ),
            "foreign prompt"
        );
        ensure!(
            prompt.supervision.is_none()
                && !prompt
                    .cmid
                    .as_deref()
                    .is_some_and(|id| id.starts_with(crate::superagent::PROMPT_PREFIX)),
            "supervised prompt needs its own authority"
        );
        // The guard also covers cancellation of the pending handoff. A move
        // must take the same session's exclusive side before changing owners.
        let _owner = self
            .transport
            .ownership(&prompt.session)
            .write_owned()
            .await;
        let ledger = self.ledger.clone();
        let origins = self.origins.clone();
        let loaded = tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                let tx = db.unchecked_transaction()?;
                origins.check_open_ledger(&tx)?;
                Flight::load(&tx, ledger.cas(), request, prompt)
            })
        })
        .await??;
        let (flight, body) = match loaded {
            record::Prepared::Known(reply) => return Ok(reply),
            record::Prepared::New(flight, body) => (Arc::<Flight>::from(flight), body),
        };
        let e = &flight.expected;
        let prepared = self.prepare(e).await;
        if let Err(r) = &prepared {
            ensure!(
                r.unknown.is_none(),
                "account evidence unavailable: {}",
                r.reason
            );
        }
        let blocks = build_prompt_blocks(&body.text, &body.content).context("empty prompt")?;
        let content = blocks
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()?;
        #[cfg(test)]
        tests::hit("prepared")?;
        let origins = self.origins.clone();
        let mark = flight.clone();
        let floor = self.floor.clone();
        let ports = self.transport.clone();
        let seq = self
            .ledger
            .core::<record::Sends, _>(WriteClass::Control, move |tx| {
                origins.check_open_ledger(tx)?;
                if let Some(reason) = mark.check(tx)? {
                    return Ok(Err(reason));
                }
                if !cfg!(test) {
                    ledger_format::mark_in_use(tx, &floor, ledger_format::PROMPT_SENDS)?;
                }
                let seq = ports.from_seq(tx, &mark.expected.session)?;
                mark.insert(tx)?;
                #[cfg(test)]
                tests::hit("marking")?;
                Ok(Ok(seq))
            })
            .await?;
        let seq = match seq {
            Ok(seq) => seq,
            Err(reason) => return Ok(unstarted(reason)),
        };
        #[cfg(test)]
        tests::hit("marked")?;
        let mut reply = match prepared {
            Err(r) => denial(r),
            Ok(id) => {
                let handoff = Handoff {
                    session_id: e.session.clone(),
                    part: e.part,
                    worker_epoch: e.worker.clone(),
                    command_id: flight.command_id.clone(),
                    turn_id: flight.request.effect_id.clone(),
                    cmid: flight.prompt.cmid.clone(),
                    content,
                    provider: id.provider().into(),
                    account: id.account().clone(),
                };
                self.handoff(flight.clone(), id, handoff, seq).await?
            }
        };
        drop(place);
        if reply.outcome == EffectOutcome::NotApplied && reply.result.get(UNSTARTED).is_none() {
            reply.result[UNSTARTED] = json!(true);
        }
        #[cfg(test)]
        tests::hit("received")?;
        let origins = self.origins.clone();
        let reply = self
            .ledger
            .core::<record::Sends, _>(WriteClass::Control, move |tx| {
                origins.check_open_ledger(tx)?;
                flight.settle(tx, &reply)?;
                #[cfg(test)]
                tests::hit("settling")?;
                Ok(reply)
            })
            .await?;
        #[cfg(test)]
        tests::hit("settled")?;
        Ok(reply)
    }

    async fn handoff(
        &self,
        flight: Arc<Flight>,
        prepared: T::SessionIdentity,
        prompt: Handoff,
        seq: u64,
    ) -> Result<EffectReply> {
        let ledger = self.ledger.clone();
        let ports = self.transport.clone();
        let origins = self.origins.clone();
        let check = flight.clone();
        let (report, mut verdict) = oneshot::channel();
        // Runs on the connection task. Neither the start permit nor the
        // connection's protected write crosses an await after admission.
        let gate: FinalGate = Box::new(move || {
            let e = &check.expected;
            if report.is_closed() {
                return Err("handoff cancelled".into());
            }
            let decision = ledger
                .read(|db| {
                    let tx = db.unchecked_transaction()?;
                    origins.check_open_ledger(&tx)?;
                    check.pending(&tx)?;
                    #[cfg(test)]
                    tests::hit("checked")?;
                    match ports.admit(&tx, ledger.cas(), e, &prepared) {
                        Ok(start) => {
                            ensure!(
                                start.is_for(&e.session, e.prompt, &e.worker),
                                "wrong admission"
                            );
                            Ok(Ok(()))
                        }
                        Err(r) => Ok(Err(r)),
                    }
                })
                .map_err(|error| error.to_string())?;
            let result = decision.as_ref().map(|_| ()).map_err(|r| r.reason.clone());
            match report.send(decision) {
                Ok(()) => result,
                Err(Ok(())) => Err("handoff cancelled".to_owned()),
                Err(Err(refusal)) => Err(refusal.reason),
            }
        });
        let settled = self.transport.connection().hand_off(prompt, gate).await;
        let e = &flight.expected;
        ensure!(
            settled.command_id == flight.command_id
                && settled.session_id == e.session
                && settled.part == e.part
                && settled.worker_epoch == e.worker,
            "unmatched handoff receipt"
        );
        match settled.outcome {
            Outcome::Unknown | Outcome::NotWritten(NotWritten::Repeated) => {
                bail!("prompt may have left")
            }
            Outcome::Delivered | Outcome::Refused(_) => {
                ensure!(
                    matches!(verdict.try_recv(), Ok(Ok(()))),
                    "no matching admission"
                );
                if let Outcome::Refused(reason) = settled.outcome {
                    // The worker answered a written frame. Its start counts.
                    return Ok(not_applied(json!({"reason":reason, UNSTARTED:false})));
                }
                Ok(EffectReply {
                    outcome: EffectOutcome::Applied,
                    actual_minor: 0,
                    result: json!({FROM_SEQ:seq}),
                })
            }
            Outcome::NotWritten(NotWritten::Gate(reason)) => match verdict.try_recv() {
                Ok(Err(r)) => Ok(denial(r)),
                _ => Ok(refused(&reason)),
            },
            Outcome::NotWritten(reason) => Ok(refused(match reason {
                NotWritten::NotConnected => "worker not connected",
                NotWritten::TooLate => "handoff expired",
                NotWritten::Worker(r) | NotWritten::Unsupported(r) => r,
                NotWritten::Repeated | NotWritten::Gate(_) => unreachable!(),
            })),
        }
    }
}

impl<T: Ports> EffectHandler for Direct<T> {
    fn session_places(&self) -> Option<Arc<Semaphore>> {
        Some(self.transport.places())
    }
    fn line(&self, request: &EffectRequest) -> Option<Line> {
        self.transport.line(request.actor.strip_prefix(PREFIX)?)
    }
    fn dispatch(&self, _: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async { bail!("direct delivery requires a lane permit") })
    }
    fn dispatch_from(
        &self,
        request: EffectRequest,
        place: OwnedSemaphorePermit,
    ) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(self.send(request, place))
    }
}

/// Only ledgers with the new tables need the origin witness. On a changed
/// copy the bridge has no proof that the prompt can leave.
pub(super) fn bridge_read<T>(
    ledger: &Ledger,
    origins: Option<&Origins>,
    read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    ledger.read(|db| {
        let tx = db.unchecked_transaction()?;
        let moved: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE name IN ('core_session_parts','core_delivery_sends'))",
            [],
            |row| row.get(0),
        )?;
        if moved {
            origins.context("no Home witness")?.check_open_ledger(&tx)?;
        }
        read(&tx)
    })
}

/// The bridge still serves pre-binding ledgers. A transfer in progress has
/// neither sender. The lane's single claim prevents racing a second handler.
pub(super) fn bridge_allowed(
    db: &Connection,
    session: &str,
    item: &str,
    cmid: Option<&str>,
    effect: &str,
    owner_request: bool,
) -> Result<bool> {
    let installed = |table: &str| -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=?)",
            [table],
            |row| row.get(0),
        )?)
    };
    if installed("core_session_parts")? && binding::part(db, session)?.place != binding::Place::Main
    {
        return Ok(false);
    }
    // Even after a return the bridge cannot retry an uncertain direct command.
    if installed("core_delivery_sends")? {
        return record::available(db, session, item, cmid, effect, owner_request);
    }
    Ok(true)
}
