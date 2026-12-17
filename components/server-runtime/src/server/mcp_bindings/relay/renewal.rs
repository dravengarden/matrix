//! Keepalive is Controller-owned. Neither a delayed ACK nor a new policy epoch
//! may revive the original admission; the independent watcher keeps revoking it.
use super::*;

/// Why a session is renewed no further.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Lapse {
    Authority,
    /// The Machine did not extend the process: it stopped it while idle, or
    /// its answer was lost. That says nothing about a message in flight.
    Process,
}

impl From<&'static str> for Lapse {
    fn from(_: &'static str) -> Self {
        Self::Authority
    }
}

pub fn start(state: &Arc<AppState>, id: &str, session: &Arc<Session>) {
    let state = Arc::downgrade(state);
    let session = Arc::downgrade(session);
    let id = id.to_owned();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let (Some(state), Some(session)) = (state.upgrade(), session.upgrade()) else {
                return;
            };
            if let Err(lapse) = renew(&state, &session).await {
                end(&state.extensions.mcp, &id, &session, &lapse);
                return;
            }
        }
    });
}

pub(super) fn end(relay: &Relay, id: &str, session: &Session, lapse: &Lapse) {
    match lapse {
        Lapse::Authority => relay.retire(id, session),
        Lapse::Process => relay.forget(id),
    }
}

async fn renew(state: &AppState, session: &Session) -> Result<(), Lapse> {
    session.current(state)?;
    let candidate = session
        .admission
        .lock()
        .renewal(&state.extensions.bindings, &state.hub)?;
    extend(session, candidate.profile(&state.service_id)).await?;
    session.current(state)?;
    session
        .admission
        .lock()
        .commit_renewal(candidate, &state.extensions.bindings, &state.hub)?;
    Ok(())
}

/// Asks the Machine to extend the process, within the current admission.
pub(super) async fn extend(
    session: &Session,
    profile: crate::mcp_binding::ProcessProfile,
) -> Result<(), Lapse> {
    let mut cancelled = session.subscribe_cancellation()?;
    let deadline = session.admission.lock().deadline();
    let request = TransportRequest::Renew {
        handle: session.remote.handle.clone(),
        profile: Box::new(profile),
    };
    let remote = &session.remote;
    let response = tokio::select! {
        biased;
        _ = cancelled.changed() => return Err(Lapse::Authority),
        () = tokio::time::sleep_until(deadline) => return Err(Lapse::Authority),
        response = remote.control.mcp_request_on_connection(&remote.connection, request) => response,
    };
    if response == Ok(json!({"renewed":true})) {
        Ok(())
    } else {
        Err(Lapse::Process)
    }
}
