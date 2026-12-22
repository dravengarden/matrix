//! Handlers for individual Machine events, called from the Machine
//! connection loop with the connection state they read or update.

use super::*;

mod usage_batch;

/// Bounded per-connection job queue for off-loop Provider usage ingestion so
/// SQLite write waits never stall Machine heartbeat or Pong intake.
const USAGE_BATCH_QUEUE_CAPACITY: usize = 8;

pub struct UsageBatchJob {
    pub current_providers: Vec<crate::machine_protocol::PluginInventory>,
    pub producer_id: String,
    pub first_sequence: u64,
    pub last_sequence: u64,
    pub events: Vec<crate::machine_protocol::ProviderUsageEvent>,
}

/// Spawn one bounded per-connection usage ingestion worker. Batches that
/// overflow the queue or fail stay unacknowledged on the Machine's spool.
pub fn spawn_usage_worker(
    state: Arc<AppState>,
    store: Store,
    machine_id: String,
    connection_epoch: String,
    connection: crate::machine_control::ConnectionToken,
    liveness: machine_connection::MachineLivenessHandle,
) -> (mpsc::Sender<UsageBatchJob>, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = mpsc::channel::<UsageBatchJob>(USAGE_BATCH_QUEUE_CAPACITY);
    let task = tokio::spawn(async move {
        let mut declined_usage_batch = None;
        while let Some(job) = rx.recv().await {
            if !state.machine_control.is_current(&connection) {
                break;
            }
            if ingest_machine_usage_batch(
                &state,
                &store,
                &machine_id,
                &connection_epoch,
                &connection,
                &liveness,
                &job.current_providers,
                &mut declined_usage_batch,
                job.producer_id,
                job.first_sequence,
                job.last_sequence,
                job.events,
            )
            .await
            .is_err()
            {
                break;
            }
        }
    });
    (tx, task)
}

/// The usage a Machine keeps because this Controller cannot take it, already
/// reported on this connection.
#[derive(Debug, PartialEq, Eq)]
pub struct DeclinedUsage {
    producer_id: String,
    first_sequence: u64,
    /// The end of the batch when all it can take is stored; `None` to retry.
    stored_through: Option<u64>,
}

/// Store what this Controller can take of one Provider usage batch from a
/// Machine and acknowledge it up to the first event that must wait; that one is
/// reported once and stays on the Machine.
#[allow(clippy::too_many_arguments)]
pub async fn ingest_machine_usage_batch(
    state: &Arc<AppState>,
    store: &Store,
    machine_id: &str,
    connection_epoch: &str,
    connection: &crate::machine_control::ConnectionToken,
    liveness: &machine_connection::MachineLivenessHandle,
    current_providers: &[crate::machine_protocol::PluginInventory],
    declined_usage_batch: &mut Option<DeclinedUsage>,
    producer_id: String,
    first_sequence: u64,
    last_sequence: u64,
    events: Vec<crate::machine_protocol::ProviderUsageEvent>,
) -> anyhow::Result<()> {
    let plugin_runtime = state.plugin_catalog.runtime();
    let shared_gateways = plugin_runtime
        .as_ref()
        .map_or_else(BTreeSet::new, |runtime| {
            provider_usage_shared_gateways(current_providers, runtime, &state.provider_catalog)
        });
    let sorted = usage_batch::sort(
        &producer_id,
        (first_sequence, last_sequence),
        events,
        |event| {
            plugin_runtime.as_ref().is_some_and(|runtime| {
                provider_usage_source_is_authorized(
                    current_providers,
                    runtime,
                    &shared_gateways,
                    &producer_id,
                    &event.provider,
                    &event.agent,
                )
            })
        },
    );
    let mut result = Ok(());
    let declined = match sorted {
        Err(reason) => Some((first_sequence, reason.to_owned(), None)),
        Ok(batch) => {
            let held = batch.held.clone().map(|(sequence, reason)| {
                let declined = DeclinedUsage {
                    producer_id: producer_id.clone(),
                    first_sequence: sequence,
                    stored_through: Some(last_sequence),
                };
                (declined, reason)
            });
            // The Machine repeats what waits; the events behind it are stored.
            if held.as_ref().is_some_and(|(declined, _)| {
                declined.first_sequence == first_sequence
                    && declined_usage_batch.as_ref() == Some(declined)
            }) {
                return Ok(());
            }
            match usage_batch::settle(store, machine_id, connection_epoch, &producer_id, &batch)
                .await
            {
                Ok(usage_batch::Settled::Stored(acknowledged)) => {
                    if let Some(sequence) = acknowledged {
                        result =
                            acknowledge_usage(state, connection, liveness, &producer_id, sequence);
                    }
                    held.map(|(declined, reason)| {
                        (declined.first_sequence, reason, declined.stored_through)
                    })
                }
                Ok(usage_batch::Settled::Superseded) => {
                    return Err(anyhow::anyhow!(
                        "Machine epoch superseded or revoked during provider usage ingestion"
                    ));
                }
                Err(error) => Some((first_sequence, format!("{error:#}"), None)),
            }
        }
    };
    if let Some((first_sequence, reason, stored_through)) = declined {
        let declined = DeclinedUsage {
            producer_id,
            first_sequence,
            stored_through,
        };
        report_declined_usage(machine_id, declined, &reason, declined_usage_batch);
    }
    result
}

fn acknowledge_usage(
    state: &Arc<AppState>,
    connection: &crate::machine_control::ConnectionToken,
    liveness: &machine_connection::MachineLivenessHandle,
    producer_id: &str,
    sequence: u64,
) -> anyhow::Result<()> {
    let ack = crate::machine_protocol::MachineCommand::ProviderUsageAck {
        producer_id: producer_id.to_owned(),
        sequence,
    };
    anyhow::ensure!(
        state
            .machine_control
            .send_command_if_current(connection, ack),
        "Machine connection retired before acknowledging provider usage"
    );
    liveness.touch();
    Ok(())
}

/// What this Controller cannot accept stays unacknowledged in the Machine's
/// spool and the connection is kept: under release skew a newer Machine's
/// usage would otherwise reconnect-loop every session there. Report it once
/// per connection.
fn report_declined_usage(
    machine_id: &str,
    declined: DeclinedUsage,
    reason: &str,
    known: &mut Option<DeclinedUsage>,
) {
    let reported = known.as_ref().is_some_and(|known| {
        known.producer_id == declined.producer_id && known.first_sequence == declined.first_sequence
    });
    if !reported {
        tracing::warn!(
            machine = %machine_id,
            producer_id = %declined.producer_id,
            first_sequence = declined.first_sequence,
            %reason,
            "provider usage declined; left unacknowledged on the Machine"
        );
    }
    *known = Some(declined);
}

/// Promote a temporary Provider login a Machine completed for a Service request,
/// in the background, and record the Machine as seen.
#[allow(clippy::too_many_arguments)]
pub fn accept_machine_service_auth_candidate(
    state: &Arc<AppState>,
    hello: &crate::machine_protocol::MachineHello,
    liveness: &machine_connection::MachineLivenessHandle,
    request_id: String,
    provider_id: String,
    account_id: crate::provider_account::ProviderAccountId,
    native_identity: Option<crate::provider_account::NativeIdentity>,
    auth_method: String,
    provider_version: String,
    generation_digest: String,
    auth_contract_fingerprint: String,
    portable_schema: String,
    bundle: std::collections::BTreeMap<String, String>,
    account_label: Option<String>,
) -> anyhow::Result<()> {
    let candidate_state = Arc::clone(state);
    let candidate_machine_id = hello.machine_id.clone();
    tokio::spawn(async move {
        if let Err(error) = accept_service_auth_candidate(
            &candidate_state,
            &candidate_machine_id,
            &request_id,
            &provider_id,
            &account_id,
            native_identity.as_ref(),
            &auth_method,
            &provider_version,
            &generation_digest,
            &auth_contract_fingerprint,
            &portable_schema,
            bundle,
            account_label,
        )
        .await
        {
            tracing::warn!(%error, %provider_id, "temporary Provider login could not be promoted");
            // A rejected candidate from another account must not
            // poison the legitimate request's transient status.
            // Serialize failure publication with promotion. An
            // older rejected candidate must not overwrite a later
            // successful commit's status.
            let executors = candidate_state.provider_auth_executors.lock();
            let Some(executor) = executors.get(&request_id).filter(|executor| {
                !executor.promotion_started
                    && executor.accepts_candidate(
                        &candidate_machine_id,
                        &account_id,
                        &provider_id,
                        &auth_method,
                        &provider_version,
                        &generation_digest,
                        &auth_contract_fingerprint,
                    )
            }) else {
                return;
            };
            let Some(scope) = executor.auth_scope(&candidate_state.accounts) else {
                return;
            };
            scope.fail_authentication(&provider_id, &request_id);
            candidate_state.machine_control.record_service_login(
                &candidate_machine_id,
                crate::machine_control::ServiceLoginNotice {
                    request_id,
                    provider: provider_id,
                    state: crate::machine_protocol::AuthState::Error,
                    account_label: None,
                    detail: Some(error),
                },
            );
        }
    });
    liveness.touch();
    Ok(())
}

/// Accept a refreshed Provider credential a Machine observed, when it matches
/// the expected generation and an installed Provider.
#[allow(clippy::too_many_arguments)]
pub fn accept_machine_auth_refresh_candidate(
    state: &Arc<AppState>,
    hello: &crate::machine_protocol::MachineHello,
    liveness: &machine_connection::MachineLivenessHandle,
    current_providers: &[crate::machine_protocol::PluginInventory],
    native_identity: Option<crate::provider_account::NativeIdentity>,
    request_id: String,
    provider_id: String,
    account_id: crate::provider_account::ProviderAccountId,
    expected_generation: u64,
    provider_version: String,
    generation_digest: String,
    auth_contract_fingerprint: String,
    portable_schema: String,
    auth_method: String,
    bundle: std::collections::BTreeMap<String, String>,
) -> anyhow::Result<()> {
    let refresh_state = Arc::clone(state);
    let refresh_machine_id = hello.machine_id.clone();
    let installed = current_providers
        .iter()
        .find(|installed| installed.plugin_id == provider_id)
        .cloned();
    tokio::spawn(async move {
        let outcome = accept_provider_auth_refresh_candidate(
            &refresh_state,
            &refresh_machine_id,
            installed,
            &request_id,
            &provider_id,
            &account_id,
            native_identity.as_ref(),
            expected_generation,
            &provider_version,
            &generation_digest,
            &auth_contract_fingerprint,
            &portable_schema,
            &auth_method,
            bundle,
        )
        .await;
        if let Err(error) = outcome {
            tracing::warn!(
                %error,
                machine = %refresh_machine_id,
                %provider_id,
                expected_generation,
                "Machine-refreshed Provider credentials were rejected"
            );
            if let Err(reconcile_error) = sync_provider_account_auth_to_machine(
                &refresh_state.accounts,
                &refresh_machine_id,
                &provider_id,
                &account_id,
            )
            .await
            {
                tracing::warn!(
                    error = %reconcile_error,
                    machine = %refresh_machine_id,
                    %provider_id,
                    "restoring authoritative Provider credentials after rejected refresh"
                );
            }
        }
    });
    liveness.touch();
    Ok(())
}
