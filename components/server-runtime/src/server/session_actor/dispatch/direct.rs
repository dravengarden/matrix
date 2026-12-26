//! Dark alternative to the Hub bridge. The lane has one handler for this kind
//! and claims an unverifiable effect once. Never fall back to the bridge.
//! A binding transfer must drain old flights before publishing its new owner.
use std::path::PathBuf;

use cowboy::session_binding::rows as binding;
use tokio::sync::oneshot;

use super::{
    Arc, BoxFuture, EffectHandler, EffectReply, EffectRequest, KIND, Ledger, Line, Origin,
    OwnedSemaphorePermit, PREFIX, Prompt, Semaphore, Text, rows,
};
use crate::{
    actor_ledger::{Connection, CoreTables, WriteClass},
    ledger_format,
    matrix_session_rules::session::Stage,
    supervisor::p10::EgressVendor,
};
use anyhow::{Context as _, Result, bail, ensure};

mod record;
#[cfg(test)]
mod tests;

/// From the authenticated connection and its session, never the prompt payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub line: Line,
    pub part: u64,
    pub revision: i64,
    pub worker: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub session: String,
    pub owner: u64,
    pub effect: String,
    pub target: Target,
}

pub struct Frame {
    pub command: Command,
    pub body: Text,
    pub cmid: Option<String>,
    pub requested: bool,
    pub origin: Option<Origin>,
    pub by: Origin,
}

pub enum Handoff {
    /// Only before writing a byte or passing the frame to another owner.
    Refused,
    /// The connection reports the command it actually delivered. Loss of
    /// that connection is uncertain, even if the same worker comes back.
    Written {
        from_seq: u64,
        delivered: oneshot::Receiver<Command>,
    },
}

/// No live implementation. Admission must use the shared dispatch places,
/// account policy, holds and start budget. It cannot launch or write.
pub trait Transport: Send + Sync + 'static {
    type Admission: Send + 'static;

    fn places(&self) -> Arc<Semaphore>;
    fn target(&self, session: &str) -> Option<Target>;
    fn admit<'a>(&'a self, frame: &'a Frame) -> BoxFuture<'a, Result<Option<Self::Admission>>>;

    /// Nonblocking. Under the protected write lock compare the exact target,
    /// recheck all holds, limits and spacing and consume one start at the write.
    /// Never enqueue for later, reconnect or retry. Ambiguity is an error.
    fn try_write(&self, admission: Self::Admission, frame: Frame) -> Result<Handoff>;
}

pub struct Direct<T> {
    ledger: Ledger,
    floor: PathBuf,
    transport: Arc<T>,
}

fn allowed(target: &Target) -> bool {
    let provider = target.line.provider.trim();
    !provider.is_empty()
        && !target.line.account.trim().is_empty()
        && !target.worker.is_empty()
        && !provider.to_ascii_lowercase().contains("claude")
        && EgressVendor::from_provider(provider) != EgressVendor::Anthropic
}

impl<T: Transport> Direct<T> {
    /// Only after the reader and the session binding schema have shipped.
    pub fn new(ledger: Ledger, floor: PathBuf, transport: Arc<T>) -> Result<Self> {
        ensure!(
            ledger_format::WRITES.contains(&ledger_format::PROMPT_SENDS),
            "direct sends disabled"
        );
        ledger.install_core::<record::Sends>()?;
        Ok(Self {
            ledger,
            floor,
            transport,
        })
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
        let target = self
            .transport
            .target(&prompt.session)
            .context("missing worker authority")?;
        ensure!(allowed(&target), "provider refused for direct delivery");
        let command = Command {
            session: prompt.session.clone(),
            owner: prompt.generation,
            effect: request.effect_id.clone(),
            target,
        };
        let flight = Arc::new(record::Flight {
            request,
            prompt,
            command,
        });
        let ledger = self.ledger.clone();
        let check = flight.clone();
        let prepared =
            tokio::task::spawn_blocking(move || ledger.read(|db| check.prepare(db, ledger.cas())))
                .await??;
        let frame = match prepared {
            record::Prepared::Known(reply) => return Ok(reply),
            record::Prepared::New(frame) => *frame,
        };
        let admission = self.transport.admit(&frame).await?;
        #[cfg(test)]
        tests::hit("prepared")?;
        let mark = flight.clone();
        let floor = self.floor.clone();
        self.ledger
            .core::<record::Sends, _>(WriteClass::Control, move |tx| {
                mark.check(tx)?;
                if !cfg!(test) {
                    ledger_format::mark_in_use(tx, &floor, ledger_format::PROMPT_SENDS)?;
                }
                mark.insert(tx)?;
                #[cfg(test)]
                tests::hit("marking")?;
                Ok(())
            })
            .await?;
        #[cfg(test)]
        tests::hit("marked")?;

        let transport = self.transport.clone();
        let check = flight.clone();
        let handoff = self
            .ledger
            .between_commits(move |db| {
                let _place = place;
                let Some(admission) = admission else {
                    return Ok(Handoff::Refused);
                };
                check.check(db)?;
                let target = transport.target(&frame.command.session);
                if target.as_ref() != Some(&frame.command.target) {
                    return Ok(Handoff::Refused);
                }
                #[cfg(test)]
                tests::hit("checked")?;
                transport.try_write(admission, frame)
            })
            .await?;
        let seq = match handoff {
            Handoff::Refused => None,
            Handoff::Written {
                from_seq,
                delivered,
            } => {
                ensure!(delivered.await? == flight.command, "unmatched delivery");
                Some(from_seq)
            }
        };
        #[cfg(test)]
        tests::hit("received")?;
        self.ledger
            .core::<record::Sends, _>(WriteClass::Control, move |tx| {
                flight.settle(tx, seq)?;
                #[cfg(test)]
                tests::hit("settling")?;
                Ok(())
            })
            .await?;
        #[cfg(test)]
        tests::hit("settled")?;
        Ok(record::reply(seq))
    }
}

impl<T: Transport> EffectHandler for Direct<T> {
    fn session_places(&self) -> Option<Arc<Semaphore>> {
        Some(self.transport.places())
    }
    fn line(&self, request: &EffectRequest) -> Option<Line> {
        Some(
            self.transport
                .target(request.actor.strip_prefix(PREFIX)?)?
                .line,
        )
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

/// The bridge still serves pre-binding ledgers. A transfer in progress has
/// neither sender. The lane's single claim prevents racing a second handler.
pub(super) fn bridge_allowed(
    db: &Connection,
    session: &str,
    item: &str,
    cmid: Option<&str>,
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
        return Ok(db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM core_delivery_sends
             WHERE session=? AND (item=? OR cmid=?) AND outcome!='refused')",
            (session, item, cmid),
            |row| row.get(0),
        )?);
    }
    Ok(true)
}
