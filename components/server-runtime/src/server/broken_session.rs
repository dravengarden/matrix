//! The owner deletes a moved session whose history stays broken.
//!
//! Such a session is held: nobody knows what its last rows did, so the usual
//! deletion and the retention refuse it. Here the owner says that what is not
//! stored may be lost. Only a restart reads a session anew, so before one has
//! failed at it nothing is given up. This starts no worker and sends no prompt;
//! a worker that is there is stopped as at every deletion.

use std::sync::Arc;
use std::time::Duration;

use super::{AppState, session_trash, startup_restore};

const LIMIT: Duration = Duration::from_secs(10);

/// `confirmed` is the owner's word that what is not stored may be lost.
///
/// # Errors
/// Why the session stays. Nothing has changed then.
pub(super) async fn delete(state: &Arc<AppState>, id: &str, confirmed: bool) -> Result<(), String> {
    if !confirmed {
        return Err(
            "what is not stored of the session would be lost; confirm it with lose_unstored_output"
                .into(),
        );
    }
    let hub = &state.hub;
    let store = state.store.as_ref().ok_or("there is no durable Store")?;
    if hub.session_info(id).is_none() {
        return Err("unknown session".into());
    }
    let broken = || {
        if !hub.output_is_in_ledger(id) || hub.history_unavailable(id).is_none() {
            return Err("the session is not broken; delete it as any other");
        }
        if hub.output_is_paused(id) {
            return Err("its output only waits for the ledger; it goes on by itself");
        }
        if hub.output_is_held(id) && !hub.output_stays_held(id) {
            return Err("restart the Controller first: that reads the session again");
        }
        Ok(())
    };
    broken()?;
    // One ledger that is down breaks all its sessions, and none of them is lost.
    if let Err(error) = store.ledger_answers().await {
        return Err(format!("repair the ledger first: {error:#}"));
    }
    // Nothing but a start ends the hold of an output, and the last one did not.
    // A history is read again and again.
    let look = async {
        Ok(hub.output_is_held(id) || startup_restore::still_broken(hub, store, id).await?)
    };
    match tokio::time::timeout(LIMIT, look).await {
        Err(_) => return Err("the session cannot be checked now; try again later".into()),
        Ok(Err(error)) => {
            let error: anyhow::Error = error;
            return Err(format!("the session cannot be checked: {error:#}"));
        }
        Ok(Ok(false)) => {
            return Err("its history can be read again; it goes on within a minute".into());
        }
        Ok(Ok(true)) => {}
    }
    let failed = |error: anyhow::Error| format!("{error:#}");
    store.note_abandoned(id).await.map_err(failed)?;
    // It may have come back meanwhile.
    let deleted = broken().map_err(str::to_owned).and_then(|()| {
        hub.abandon_output(id, true);
        session_trash::delete_now(state, id)
    });
    if deleted.is_err() {
        hub.abandon_output(id, false);
        store.keep_after_all(Some(id)).await.map_err(failed)?;
    } else {
        tracing::warn!(session = %id, "the owner deletes a broken session with what is not stored of it");
    }
    deleted
}
