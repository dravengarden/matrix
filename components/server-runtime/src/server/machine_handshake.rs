//! The Machine connection handshake: challenge, signed hello verification,
//! encryption key binding, protocol negotiation and Welcome.

use super::*;
use signal_codes::{SignalCode, record_failure};

fn handshake_io_cause(error: &anyhow::Error) -> String {
    error
        .downcast_ref::<std::io::Error>()
        .map_or_else(|| "RandomnessError".into(), signal_codes::io_cause)
}
fn handshake_transport_cause(error: &axum::Error) -> String {
    std::error::Error::source(error)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .map_or_else(|| "TransportReadError".into(), signal_codes::io_cause)
}

/// The results of an accepted Machine handshake that the connection needs.
pub struct MachineHandshake {
    pub store: Store,
    pub hello: crate::machine_protocol::MachineHello,
    pub signing_public_key: String,
    pub challenge_id: String,
    pub protocol: u16,
    pub connection_mode: &'static str,
    pub plugins_reported: bool,
    pub device_report: Option<serde_json::Value>,
}

/// The oldest Machine protocol this Controller admits. The wire crate's
/// `MIN_MACHINE_PROTOCOL_VERSION` stays 1 because it is pinned to the retained
/// worker; the Controller raises its own floor instead. Measured 2026-11-05:
/// every enrolled Machine runs a release speaking 40 or 41, and every
/// rollback generation since 2026-10-22 speaks at least 37
/// (docs/compatibility-exits.md).
pub const MACHINE_PROTOCOL_FLOOR: u16 = 37;

/// Challenge a connecting Machine and verify its signed hello against the
/// enrolled key. Returns the verified hello with its challenge id.
pub async fn verified_machine_hello(
    socket: &mut WebSocket,
    store: &Store,
) -> Option<(crate::machine_protocol::MachineHello, String)> {
    let (hello, _, challenge_id, _, _) =
        verified_machine_hello_with_presence(socket, store).await?;
    Some((hello, challenge_id))
}

type VerifiedHello = (
    crate::machine_protocol::MachineHello,
    String,
    String,
    bool,
    Option<serde_json::Value>,
);

fn extensions(
    raw: &str,
    key: &str,
    machine: &str,
    challenge: &str,
) -> (bool, Option<serde_json::Value>) {
    let Ok(frame) = serde_json::from_str::<serde_json::Value>(raw) else {
        return (false, None);
    };
    let hello = &frame["hello"];
    let plugins = hello["plugins"].is_array() || hello["providers"].is_array();
    (
        plugins,
        crate::config::device_report::verified(key, machine, challenge, &frame["device_report"]),
    )
}

async fn verified_machine_hello_with_presence(
    socket: &mut WebSocket,
    store: &Store,
) -> Option<VerifiedHello> {
    let challenge_id = match random_machine_token() {
        Ok(value) => value,
        Err(error) => {
            record_failure(
                SignalCode::CowboyMachineHandshakeFailed,
                "challenge",
                &handshake_io_cause(&error),
            );
            return None;
        }
    };
    let nonce = match random_machine_token() {
        Ok(value) => value,
        Err(error) => {
            record_failure(
                SignalCode::CowboyMachineHandshakeFailed,
                "nonce",
                &handshake_io_cause(&error),
            );
            return None;
        }
    };
    let expires_at_ms = now_ms().saturating_add(MACHINE_HANDSHAKE_TIMEOUT.as_millis() as i64);
    let challenge = crate::machine_protocol::MachineFrame::Challenge {
        challenge_id: challenge_id.clone(),
        nonce: nonce.clone(),
        expires_at_ms,
        proof_version: 3,
    };
    if send_json(socket, &challenge).await.is_err() {
        record_failure(
            SignalCode::CowboyMachineHandshakeFailed,
            "challenge_send",
            "TransportSendError",
        );
        return None;
    }
    let incoming = match tokio::time::timeout(MACHINE_HANDSHAKE_TIMEOUT, socket.recv()).await {
        Ok(Some(Ok(Message::Text(text)))) => text,
        Ok(Some(Ok(_))) => {
            record_failure(
                SignalCode::CowboyMachineHandshakeFailed,
                "hello",
                "NonTextFrame",
            );
            return None;
        }
        Ok(Some(Err(error))) => {
            record_failure(
                SignalCode::CowboyMachineHandshakeFailed,
                "hello",
                &handshake_transport_cause(&error),
            );
            return None;
        }
        Ok(None) => {
            record_failure(
                SignalCode::CowboyMachineHandshakeFailed,
                "hello",
                "Disconnected",
            );
            return None;
        }
        Err(_elapsed) => {
            record_failure(SignalCode::CowboyMachineHandshakeFailed, "hello", "Timeout");
            return None;
        }
    };
    let crate::machine_protocol::MachineFrame::Hello { hello } =
        (match serde_json::from_str(&incoming) {
            Ok(frame) => frame,
            Err(error) => {
                record_failure(
                    SignalCode::CowboyMachineHandshakeFailed,
                    "hello_decode",
                    &format!("json_{:?}", error.classify()),
                );
                return None;
            }
        })
    else {
        return None;
    };
    if hello.challenge_id.as_deref() != Some(&challenge_id) {
        return None;
    }
    let signature = hello.challenge_signature.as_deref()?;
    let public_key = match store.machine_public_key(&hello.machine_id).await {
        Ok(Some(value)) => value,
        Ok(None) => return None,
        Err(error) => {
            tracing::error!(%error, machine = %hello.machine_id, "loading Machine identity");
            return None;
        }
    };
    if now_ms() > expires_at_ms {
        return None;
    }
    let proof = if hello.max_protocol
        >= crate::machine_protocol::PLUGIN_HOST_EXECUTION_PROTOCOL_VERSION
    {
        crate::machine_protocol::challenge_proof_v3(&challenge_id, &nonce, expires_at_ms, &hello)
    } else if hello.max_protocol >= 3 {
        crate::machine_protocol::challenge_proof_v2(&challenge_id, &nonce, expires_at_ms, &hello)
    } else {
        crate::machine_protocol::challenge_proof_v1(&challenge_id, &nonce, expires_at_ms, &hello)
    };
    let signature = signature.to_owned();
    let verify_key = public_key.clone();
    let verified = tokio::task::spawn_blocking(move || {
        crate::machine_auth::verify(&verify_key, &proof, &signature)
    })
    .await;
    if !matches!(verified, Ok(Ok(true))) {
        let cause = match &verified {
            Ok(Ok(false)) => "VerificationRefused",
            Ok(Err(_error)) => "VerificationError",
            Err(error) if error.is_cancelled() => "JoinCancelled",
            Err(_) => "JoinPanic",
            Ok(Ok(true)) => unreachable!("verified"),
        };
        record_failure(SignalCode::CowboyMachineHandshakeFailed, "verify", cause);
        return None;
    }
    let (plugins_reported, device_report) =
        extensions(&incoming, &public_key, &hello.machine_id, &challenge_id);
    Some((
        hello,
        public_key,
        challenge_id,
        plugins_reported,
        device_report,
    ))
}

/// Per-Machine async mutex ordering durable `machine_connected` epoch writes
/// with live `machine_control` / `runtime_router` registration so a delayed
/// handshake cannot overwrite a newer connection.
pub async fn machine_registration_lock(machine_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
    static LOCKS: std::sync::LazyLock<
        parking_lot::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    > = std::sync::LazyLock::new(|| parking_lot::Mutex::new(std::collections::HashMap::new()));
    let lock = {
        let mut guard = LOCKS.lock();
        Arc::clone(
            guard
                .entry(machine_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    };
    lock.lock_owned().await
}

/// Challenge, verify and welcome a connecting Machine: issue a nonce, check
/// the signed hello against the enrolled key, bind its encryption key,
/// negotiate the protocol, record the connection and send Welcome. Returns
/// None after any refusal or failure, having done the same cleanup as before.
pub async fn machine_handshake(
    socket: &mut WebSocket,
    state: &Arc<AppState>,
) -> Option<MachineHandshake> {
    let Some(store) = state.store.as_ref().cloned() else {
        let _ = send_json(
            socket,
            &crate::machine_protocol::MachineFrame::Reject {
                reason: "Machine connections require persistence".to_owned(),
            },
        )
        .await;
        return None;
    };
    let (hello, signing_public_key, challenge_id, plugins_reported, device_report) =
        verified_machine_hello_with_presence(socket, &store).await?;
    if hello.max_protocol >= 3 {
        let Some(encryption_public_key) = hello.encryption_public_key.as_deref() else {
            tracing::warn!(machine = %hello.machine_id, "protocol-three Machine omitted encryption key");
            return None;
        };
        if let Err(error) = store
            .bind_machine_encryption_public_key(
                &hello.machine_id,
                &signing_public_key,
                encryption_public_key,
            )
            .await
        {
            tracing::warn!(%error, machine = %hello.machine_id, "Machine encryption key rejected");
            return None;
        }
    }
    let Some(protocol) = crate::machine_protocol::negotiate(
        MACHINE_PROTOCOL_FLOOR,
        crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        hello.min_protocol,
        hello.max_protocol,
    ) else {
        let _ = send_json(
            socket,
            &crate::machine_protocol::MachineFrame::Reject {
                reason: "no compatible Machine protocol".to_owned(),
            },
        )
        .await;
        return None;
    };
    let platform = match hello.platform {
        crate::machine_protocol::Platform::Linux => "linux",
        crate::machine_protocol::Platform::Macos => "macos",
    };
    let connection_mode = match hello.connection_mode {
        crate::machine_protocol::ConnectionMode::LocalUds => "local",
        crate::machine_protocol::ConnectionMode::OutboundTls => "outbound_wss",
    };
    let mut inventory = serde_json::json!({
        "components": &hello.components,
        "provider_contracts": &hello.provider_contracts,
        "plugin_contracts": &hello.plugin_contracts,
        "workspaces": &hello.workspaces,
        "workspace_revision": &hello.workspace_revision,
        "workspace_owner": &hello.workspace_owner,
        "capacity": &hello.capacity,
    });
    if plugins_reported
        && let (Some(map), Ok(plugins_val)) = (
            inventory.as_object_mut(),
            serde_json::to_value(&hello.plugins),
        )
    {
        map.insert("plugins".to_owned(), plugins_val);
    }
    {
        let _reg_guard = machine_registration_lock(&hello.machine_id).await;
        // Capture exact delivery receipt revisions at the moment the
        // authenticated hello is accepted (before any later connection can
        // record a newer delivery), then apply them immediately after commit.
        let contradicted_hello_deliveries = plugins_reported.then(|| {
            super::provider_auth_flow::reconciler::snapshot_contradicted_deliveries(
                state,
                &hello.machine_id,
                &hello.plugins,
            )
        });
        if let Err(error) = store
            .machine_connected(
                &hello.machine_id,
                &signing_public_key,
                &challenge_id,
                platform,
                &hello.arch,
                connection_mode,
                &inventory,
            )
            .await
        {
            tracing::error!(%error, machine = %hello.machine_id, "recording Machine connection");
            return None;
        }
        if let Some(contradicted) = contradicted_hello_deliveries
            && !contradicted.is_empty()
        {
            super::provider_auth_flow::reconciler::apply_contradicted_deliveries(
                state,
                &hello.machine_id,
                &contradicted,
            );
        }
    }
    if send_json(
        socket,
        &crate::machine_protocol::MachineFrame::Welcome {
            protocol,
            controller_epoch: 0,
            heartbeat_interval_ms: MACHINE_HEARTBEAT_MS,
            desired_components: state.desired_machine_components.current().automatic(),
        },
    )
    .await
    .is_err()
    {
        let _ = store
            .machine_disconnected(
                &hello.machine_id,
                &challenge_id,
                MACHINE_RECONNECT_GRACE_SECONDS,
            )
            .await;
        state.machine_snapshots.publish().await;
        return None;
    }
    Some(MachineHandshake {
        store,
        hello,
        signing_public_key,
        challenge_id,
        protocol,
        connection_mode,
        device_report,
        plugins_reported,
    })
}

#[cfg(test)]
#[test]
pub fn runtime_reconciliation_covers_machine_retry_and_snapshot_settlement() {
    assert_eq!(
        RUNTIME_RECONCILIATION_GRACE,
        std::time::Duration::from_secs(45)
    );
    assert!(
        RUNTIME_RECONCILIATION_GRACE
            > std::time::Duration::from_secs(CONTROLLER_RECONNECT_MAX_BACKOFF_SECONDS)
    );
}

#[cfg(test)]
mod floor_tests {
    use super::MACHINE_PROTOCOL_FLOOR;
    use crate::machine_protocol::{
        MACHINE_PROTOCOL_VERSION, MIN_MACHINE_PROTOCOL_VERSION, negotiate,
    };

    #[test]
    fn the_controller_refuses_machines_below_its_measured_floor() {
        assert!(
            (MIN_MACHINE_PROTOCOL_VERSION..=MACHINE_PROTOCOL_VERSION)
                .contains(&MACHINE_PROTOCOL_FLOOR)
        );
        let admit = |machine_max| {
            negotiate(
                MACHINE_PROTOCOL_FLOOR,
                MACHINE_PROTOCOL_VERSION,
                1,
                machine_max,
            )
        };
        assert_eq!(admit(MACHINE_PROTOCOL_FLOOR - 1), None);
        assert_eq!(admit(MACHINE_PROTOCOL_FLOOR), Some(MACHINE_PROTOCOL_FLOOR));
        assert_eq!(
            admit(MACHINE_PROTOCOL_VERSION),
            Some(MACHINE_PROTOCOL_VERSION)
        );
    }
}
