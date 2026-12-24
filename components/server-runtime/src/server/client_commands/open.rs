use super::*;

/// Web opens inspect history. The Agent API's explicit sessions.wake uses
/// the same authorized command path but requests an admitted worker launch.
#[allow(clippy::too_many_arguments)]
pub fn open_session_command(
    state: &Arc<AppState>,
    session_id: String,
    caller: &crate::prompt_origin::RequestCaller,
) -> Result<(), String> {
    // Do NOT revive an INTERRUPTED session on open. Reviving would flip it
    // to Starting→Running, hiding the fact that its last turn was cut off
    // by a restart — and a stale in-flight tool from that turn would then
    // drive a misleading "working" spinner (the reported bug: after a
    // deploy + reload it looked like the agent was still thinking). Left
    // interrupted, the client shows the "last turn was interrupted — send
    // a message to start a new one" bar and no spinner; submitting a
    // message revives it via the drain. Exited sessions also stay asleep.
    if state.hub.is_left_out(&session_id) {
        // Only to read. The list says why it does not run.
        return Ok(());
    }
    let meta = state.hub.session_info(&session_id).map(|info| info.meta);
    let terminal_provider_error = meta.as_ref().is_some_and(|meta| {
        meta.status == Status::Crashed
            && state
                .hub
                .latest_crash_detail(&session_id)
                .as_deref()
                .is_some_and(|detail| {
                    let behavior = meta
                        .provider_behavior
                        .clone()
                        .unwrap_or_else(|| crate::provider::legacy_behavior(&meta.provider));
                    behavior
                        .matching_error_rule(detail)
                        .is_some_and(|rule| rule.user_detail.is_some())
                })
    });
    if matches!(caller, crate::prompt_origin::RequestCaller::Agent { .. })
        && meta
            .as_ref()
            .is_some_and(|meta| matches!(meta.status, Status::Crashed | Status::Exited))
    {
        if terminal_provider_error {
            return Err("session has a terminal Provider error".into());
        }
        if state.supervisor.has_live_worker(&session_id) {
            return Ok(());
        }
        return state.supervisor.wake_for_queued_prompt(&session_id);
    }
    if terminal_provider_error || state.hub.status(&session_id) == Some(Status::Interrupted) {
        // Interrupted sessions remain stopped until the user submits a
        // message or explicitly sends queued work.
        if terminal_provider_error {
            tracing::info!(
                session_id = %session_id,
                "not auto-reviving session with terminal provider startup error"
            );
        }
        Ok(())
    } else {
        match state.supervisor.open(&session_id) {
            Ok(revived) => {
                if revived {
                    tokio::spawn(session_reclaim::rebalance_after_wake(
                        Arc::clone(state),
                        session_id.clone(),
                    ));
                } else if let Some(meta) = meta.as_ref() {
                    session_provider_updates::request_on_open(state, meta);
                }
                Ok(())
            }
            Err(e) => {
                handle_open_reconciliation_failure(state, &session_id, &e);
                Ok(())
            }
        }
    }
}

fn handle_open_reconciliation_failure(state: &Arc<AppState>, session_id: &str, error: &str) {
    // Only the authoritative Session list can tell a client that its saved
    // focus is gone. Losing a Machine connection does not lose the Session,
    // its history or drafts, and is not an agent error/incident.
    if let Some(info) = state.hub.session_info(session_id) {
        if !state.runtime_router.connected(&info.meta.machine_id) {
            tracing::warn!(session_id, machine = %info.meta.machine_id, error,
                "open deferred — Machine temporarily unavailable; session retained");
            // Publish the same live presence projection used on reconnect.
            // A disconnect's registry update may still be waiting on storage.
            let snapshots = state.machine_snapshots.clone();
            tokio::spawn(async move { snapshots.publish().await });
        } else {
            tracing::warn!(
                session_id,
                error,
                "open reconciliation failed — session retained"
            );
        }
    } else {
        tracing::warn!(
            session_id,
            error,
            "open of unknown/gone session ignored — client will fall back"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::peer_notices::tests::fixture;
    use std::time::Duration;

    #[tokio::test]
    async fn open_disconnected_machine_retains_session_and_publishes_presence() {
        let fixture = fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let key =
            crate::machine_auth::MachineIdentity::load_or_create(fixture._root.path()).unwrap();
        store
            .execute_for_test(&format!(
                "UPDATE machines SET public_key='{}' WHERE id='ovh'",
                key.public_key()
            ))
            .await
            .unwrap();
        let mut meta = crate::store::fixtures::session("peer");
        meta.machine_id = "ovh".to_owned();
        store.insert_session(&meta).await.unwrap();
        assert!(state.hub.project_persisted_session(meta));
        state.hub.set_status("peer", Status::Running, None);
        // The exact failing open from production: known Session, no runtime.
        assert_eq!(
            state.supervisor.open("peer").unwrap_err(),
            r#"machine "ovh" is not connected"#
        );
        let before = state.hub.session_info("peer").unwrap();
        let mut frames = state.hub.subscribe();
        open_session_command(
            state,
            "peer".into(),
            &crate::prompt_origin::RequestCaller::Person,
        )
        .unwrap();
        // The existing Machine projection, not a deletion, status change or
        // session error, informs the Web client.
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match frames.recv().await.unwrap().outbound() {
                    Outbound::Machines { machines, .. } => {
                        assert!(machines.iter().any(|m| m.id == "ovh" && !m.connected));
                        break;
                    }
                    Outbound::SessionRemoved { .. } | Outbound::Error { .. } => {
                        panic!("opening a disconnected Machine must not remove or fail a Session")
                    }
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        let after = state.hub.session_info("peer").unwrap();
        assert_eq!(after.meta.status, before.meta.status);
        assert_eq!(after.event_count, before.event_count);
        assert_eq!(after.queue_count, before.queue_count);
        assert_eq!(after.drafts_count, before.drafts_count);

        open_session_command(
            state,
            "gone".into(),
            &crate::prompt_origin::RequestCaller::Person,
        )
        .unwrap();
        assert!(state.hub.session_info("gone").is_none());
        assert!(frames.try_recv().is_err());
    }
}
