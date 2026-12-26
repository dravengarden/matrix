//! Intake submits the same automation prompt as a client. Its operation is
//! short-lived, but the session remembers message and request IDs.
use super::*;
use crate::{
    matrix_session_rules::session::{Event, Kind, New, Text as Given},
    server::external_intake::dispatch_id_for,
    session_rows::{ClientId, Use},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::server) enum Intake {
    /// None means queued. The actor decides when this prompt may leave.
    Accepted {
        sent: Option<u64>,
    },
    Repeated,
    HandledElsewhere,
    Refused,
    /// The caller must keep the original key.
    Unknown,
}

pub(super) const ELSEWHERE: &str =
    "SELECT 1 FROM core_session_commands WHERE kind='request' AND id=? AND session_id<>? LIMIT 1";

pub(super) fn elsewhere(db: &Connection, session: &str, request: &str) -> Result<bool> {
    Ok(db.prepare_cached(ELSEWHERE)?.exists((request, session))?)
}

fn prior(db: &Connection, id: &str, request: &str, cmid: &str) -> Result<Option<Intake>> {
    let tx = db.unchecked_transaction()?;
    if elsewhere(&tx, id, request)? {
        return Ok(Some(Intake::HandledElsewhere));
    }
    let known = session_rows::command(&tx, id, ClientId::Request(request))?.is_some()
        || session_rows::command(&tx, id, ClientId::Message(cmid))?.is_some()
        || session_rows::used(&tx, id, cmid, Use::Ever)?;
    Ok(known.then_some(Intake::Repeated))
}

impl<B: PoolBackend, E: ActorPackExecutor> Sessions<'_, B, E> {
    pub async fn intake(
        &self,
        target: View<'_>,
        correlation: &str,
        key: &str,
        text: String,
    ) -> Intake {
        if key.trim().is_empty()
            || !std::ptr::eq(target.ledger, self.host.ledger())
            || target.scope != self.scope
        {
            return Intake::Refused;
        }
        let meta = target.meta;
        let id = &meta.id;
        let cmid = format!("intake:{}", dispatch_id_for(key, id));
        let request = format!("intake/{}", crate::admin::hex_sha256(key.as_bytes()));
        let recorded = || self.host.ledger().read(|db| prior(db, id, &request, &cmid));
        // A lost reply may itself be why the worker is now busy. A repeat
        // observes a receipt only, even if the session has since stopped.
        match recorded() {
            Ok(Some(answer)) => return answer,
            Err(_) => return Intake::Unknown,
            Ok(None) => {}
        }
        if !target.active(correlation) || target.state.stop_asked {
            return Intake::Refused;
        }
        let op = format!("client/submit/{cmid}");
        let hash = crate::admin::hex_sha256(format!("{id}/{op}").as_bytes());
        let rule = Rule::Submit {
            new: New {
                id: format!("i{}", &hash[..24]),
                cmid: Some(cmid.clone()),
                kind: Kind::Prompt,
                text: Given::Given,
            },
            by: Origin::Automation,
            origin: Some(Origin::Automation),
            front: false,
            managed: false,
        };
        let command = target.decide(rule, Some(text), Some(request.clone()));
        match self
            .commit(target, None, &op, command, Some(request.clone()))
            .await
        {
            Ok(None | Some(Reply::Repeated { .. })) => Intake::Repeated,
            Ok(Some(Reply::Done { events, sent })) => {
                if events.iter().any(|e| matches!(e, Event::Duplicate { .. })) {
                    Intake::Repeated
                } else {
                    Intake::Accepted { sent }
                }
            }
            Ok(Some(Reply::Worked { .. })) => Intake::Unknown,
            // Resolve a racing claim or lost reply without sending again.
            Err(error) => match recorded() {
                Ok(Some(answer)) => answer,
                Ok(None) if error.is::<session_actor::Refused>() => Intake::Refused,
                _ => Intake::Unknown,
            },
        }
    }
}
