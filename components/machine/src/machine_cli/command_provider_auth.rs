//! `MachineCommand` family routed by `handle_machine_command`: Provider authentication, native profiles and usage, and native bindings.

use super::*;

/// Roll the account's workers this apply (or an interrupted earlier attempt
/// of its generation, recorded durably before its replica became current)
/// owes. The record is kept until the broker took the roll, so a retry of
/// the generation (no longer "advanced") rolls again; it is deduplicated by
/// account, Provider and generation.
fn roll_owed_workers(
    providers: &MachinePluginStore,
    runtime_commands: &tokio::sync::mpsc::UnboundedSender<crate::runtime_wire::Frame>,
    envelope: &crate::machine_protocol::SealedProviderAuth,
    receipt: &crate::machine_plugins::PluginInventoryReceipt,
) {
    let pending = providers.pending_roll(&envelope.account_id, &receipt.provider_id);
    let Some(provider) = provider_auth_roll_target(receipt, envelope.action.clone())
        .or_else(|| pending.map(|_| receipt.provider_id.clone()))
    else {
        return;
    };
    let taken = runtime_commands.send(crate::runtime_wire::Frame::CoreCommand {
        command: crate::runtime_wire::CoreCommand::RollProvider {
            provider: provider.clone(),
            account_id: Some(envelope.account_id.clone()),
            vault_only: envelope.action == crate::machine_protocol::ProviderAuthAction::Apply,
        },
    });
    if taken.is_ok()
        && let Err(error) =
            providers.clear_pending_roll(&envelope.account_id, &provider, receipt.auth_generation)
    {
        tracing::warn!(%error, %provider, "clearing a taken worker roll");
    }
}

pub(super) fn handle(
    command: MachineCommand,
    context: MachineCommandContext,
    execution: &PluginExecutionScope,
) {
    let MachineCommandContext {
        protocol,
        events,
        providers,
        login_sessions,
        runtime_commands,
        ..
    } = context;
    match command {
        MachineCommand::ApplyProviderAuth {
            request_id,
            envelope,
        } => apply_provider_auth(
            protocol,
            events,
            providers,
            runtime_commands,
            request_id,
            envelope,
        ),
        MachineCommand::FinalizeProviderAuthCandidate {
            request_id,
            provider_id,
            account_id,
            auth_method,
            candidate_request_id,
        } => {
            let mut sessions = login_sessions.lock();
            let result =
                login_account_store(&providers, &account_id, protocol).and_then(|providers| {
                    if let Some(session) = sessions.get(&candidate_request_id) {
                        anyhow::ensure!(
                            session.candidate.as_ref().is_some_and(
                                |candidate| candidate.matches(&provider_id, &account_id)
                            ),
                            "candidate is still running or belongs to another authentication scope"
                        );
                    }
                    providers.finalize_auth_candidate(
                        &provider_id,
                        &auth_method,
                        &candidate_request_id,
                    )?;
                    if let Some(candidate) = sessions
                        .get_mut(&candidate_request_id)
                        .and_then(|session| session.candidate.as_mut())
                    {
                        candidate.discard()?;
                    }
                    Ok(())
                });
            if result.is_ok() {
                sessions.remove(&candidate_request_id);
            }
            let _ = events.send(MachineEvent::CommandResult {
                busy: None,
                request_id,
                accepted: result.is_ok(),
                detail: result.err().map(|error| format!("{error:#}")),
            });
        }
        MachineCommand::ExportNativeLogin {
            request_id,
            request,
        } => {
            export_native_login(protocol, events, providers, request_id, *request);
        }
        MachineCommand::QueryNativeProfile {
            request_id,
            provider,
            account_id,
            generation,
            login_request_id,
        } => observe_native_profile(
            protocol,
            events,
            providers,
            (
                request_id,
                provider,
                account_id,
                generation,
                login_request_id,
            ),
        ),
        usage @ MachineCommand::CollectNativeUsage { .. } => {
            collect_native_usage(protocol, events, providers, execution, usage);
        }
        reset @ MachineCommand::ConsumeNativeReset { .. } => {
            consume_native_reset(protocol, events, providers, execution, reset);
        }
        MachineCommand::PrepareNativeBinding {
            request_id,
            binding,
        } => {
            let accepted = protocol >= crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION
                && providers.prepare_native_binding(&binding).is_ok();
            let _ = events.send(MachineEvent::NativeBindingPrepared {
                request_id,
                binding: accepted.then_some(binding),
            });
        }
        other => tracing::error!(
            command = ?std::mem::discriminant(&other),
            "machine command routed to the wrong family (command_provider_auth)"
        ),
    }
}

fn apply_provider_auth(
    protocol: u16,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    providers: Arc<MachinePluginStore>,
    runtime_commands: tokio::sync::mpsc::UnboundedSender<crate::runtime_wire::Frame>,
    request_id: String,
    envelope: Box<crate::machine_protocol::SealedProviderAuth>,
) {
    if let Some(detail) = named_auth_refusal(&envelope, protocol).or_else(|| {
        providers
            .check_custody(&envelope)
            .err()
            .map(|_| "pinned_custody_refused")
    }) {
        let _ = events.send(MachineEvent::CommandResult {
            busy: None,
            request_id,
            accepted: false,
            detail: Some(detail.into()),
        });
        return;
    }
    let lease = providers.admissions.reserve_for_protocol(
        protocol,
        &envelope.provider_id,
        &envelope.account_id,
        if envelope.action == crate::machine_protocol::ProviderAuthAction::Wipe {
            crate::machine_protocol::account_admission::HolderKind::Logout
        } else {
            crate::machine_protocol::account_admission::HolderKind::Login
        },
        &request_id,
    );
    tokio::spawn(async move {
        let applied = match lease {
            Ok(lease) => {
                crate::account_admission::finite(lease, &providers, providers.apply_auth(&envelope))
                    .await
            }
            Err(error) => Err(error),
        };
        match applied {
            Ok(receipt) => {
                if envelope.provider_id == "codex"
                    && !envelope.account_id.is_default()
                    && providers
                        .for_account(&envelope.account_id)
                        .and_then(|store| store.idle_applied(receipt.auth_generation))
                        .is_err()
                {
                    let _ = events.send(MachineEvent::CommandResult {
                        request_id,
                        accepted: false,
                        busy: None,
                        detail: None,
                    });
                    return;
                }
                // Before the receipt: once the Controller records it,
                // no retry of this generation comes back.
                roll_owed_workers(&providers, &runtime_commands, &envelope, &receipt);
                let _ = events.send(MachineEvent::ProviderAuthReceipt {
                    request_id: request_id.clone(),
                    provider_id: receipt.provider_id,
                    account_id: envelope.account_id.clone(),
                    auth_generation: receipt.auth_generation,
                    replica_state: receipt.replica_state,
                    materialization_state: receipt.materialization_state,
                    detail: None,
                });
                // Applying an authoritative generation can migrate a
                // complete legacy refresh into the writable runtime
                // projection via an atomic directory rename. Publish
                // observations directly instead of relying on a
                // platform-specific filesystem event shape.
                publish_provider_auth_observations(&providers, &events, true, protocol).await;
                let _ = events.send(MachineEvent::CommandResult {
                    busy: None,
                    request_id,
                    accepted: true,
                    detail: None,
                });
            }
            Err(error) => {
                let _ = events.send(MachineEvent::ProviderAuthReceipt {
                    request_id: request_id.clone(),
                    provider_id: envelope.provider_id.clone(),
                    account_id: envelope.account_id.clone(),
                    auth_generation: envelope.auth_generation,
                    replica_state: crate::machine_protocol::ProviderReplicaState::Failed,
                    materialization_state:
                        crate::machine_protocol::ProviderMaterializationState::Failed,
                    detail: Some(format!("{error:#}")),
                });
                let _ = events.send(MachineEvent::CommandResult {
                    busy: crate::account_admission::busy(&error),
                    request_id,
                    accepted: false,
                    detail: Some(format!("{error:#}")),
                });
            }
        }
    });
}

pub(super) fn reserve_usage(
    providers: &MachinePluginStore,
    protocol: u16,
    provider: &str,
    account: &crate::provider_account::ProviderAccountId,
    request_id: &str,
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
) -> Option<Option<crate::account_admission::Lease>> {
    match providers.admissions.reserve_for_protocol(
        protocol,
        provider,
        account,
        crate::machine_protocol::account_admission::HolderKind::Usage,
        request_id,
    ) {
        Ok(lease) => Some(lease),
        Err(error) => {
            let _ = events.send(MachineEvent::PluginHostResponse {
                request_id: request_id.to_owned(),
                accepted: false,
                started: false,
                payload: None,
                detail: Some(error.to_string()),
                busy: crate::account_admission::busy(&error),
            });
            None
        }
    }
}

fn collect_native_usage(
    protocol: u16,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    providers: Arc<MachinePluginStore>,
    execution: &PluginExecutionScope,
    command: MachineCommand,
) {
    let MachineCommand::CollectNativeUsage {
        request_id,
        profile,
    } = command
    else {
        return;
    };
    let account = profile.account_id.clone();
    let provider = profile.provider_id.clone();
    let generation = profile.generation;
    let Some(lease) = reserve_usage(
        &providers,
        protocol,
        &provider,
        &account,
        &request_id,
        &events,
    ) else {
        return;
    };
    let invocation = execution.native_usage(*profile);
    tokio::spawn(async move {
        let result = crate::account_admission::finite(lease, &providers, async {
            if protocol >= crate::machine_protocol::NATIVE_USAGE_PROTOCOL_VERSION {
                providers.collect_native_usage(invocation).await
            } else {
                Err(anyhow::anyhow!("machine_usage_update_required"))
            }
        })
        .await;
        let detail = result.as_ref().err().map(|error| {
            let code = crate::machine_protocol::native_usage_error_code(&error.to_string());
            tracing::warn!(account = account.as_str(), %provider, generation, reason = code, "Native account usage failed");
            code.to_owned()
        });
        let _ = events.send(MachineEvent::PluginHostResponse {
            busy: None,
            request_id,
            accepted: result.is_ok(),
            started: detail.as_deref() != Some("containment_unavailable"),
            payload: result.ok(),
            detail,
        });
    });
}

/// Answer `ConsumeNativeReset` with the collector's own reply (success or its
/// closed refusal) or a closed Machine code. `started` keeps whether the
/// collector may have reached the Provider, so the Controller never retries an
/// unknown outcome.
fn consume_native_reset(
    protocol: u16,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    providers: Arc<MachinePluginStore>,
    execution: &PluginExecutionScope,
    command: MachineCommand,
) {
    let MachineCommand::ConsumeNativeReset {
        request_id,
        profile,
        request,
        dispatch,
    } = command
    else {
        return;
    };
    let account = profile.account_id.clone();
    let provider = profile.provider_id.clone();
    let generation = profile.generation;
    let Some(lease) = reserve_usage(
        &providers,
        protocol,
        &provider,
        &account,
        &request_id,
        &events,
    ) else {
        return;
    };
    let invocation = execution.native_usage(*profile);
    tokio::spawn(async move {
        let result = crate::account_admission::finite(lease, &providers, async {
            if protocol >= crate::machine_protocol::NATIVE_RESET_SPACING_PROTOCOL_VERSION {
                providers
                    .consume_native_reset(invocation, &request, &dispatch)
                    .await
            } else {
                Err(anyhow::anyhow!("machine_usage_update_required").into())
            }
        })
        .await;
        let event = match result {
            Ok(payload) => MachineEvent::PluginHostResponse {
                busy: None,
                request_id,
                accepted: true,
                started: true,
                payload: Some(payload),
                detail: None,
            },
            Err(failure) => {
                let code =
                    crate::machine_protocol::native_usage_error_code(&failure.error.to_string());
                tracing::warn!(
                    account = account.as_str(),
                    generation,
                    started = failure.started,
                    reason = code,
                    "Native account reset failed"
                );
                MachineEvent::PluginHostResponse {
                    busy: None,
                    request_id,
                    accepted: false,
                    started: failure.started,
                    payload: None,
                    detail: Some(code.to_owned()),
                }
            }
        };
        let _ = events.send(event);
    });
}

/// Named portable account usage (protocol 50). Only a closed reason code
/// leaves the Machine; see `machine_plugins::native_usage::portable`.
pub(super) fn portable_usage(
    command: MachineCommand,
    context: MachineCommandContext,
    execution: &PluginExecutionScope,
) {
    let MachineCommand::CollectPortableUsage {
        request_id,
        request,
    } = command
    else {
        return;
    };
    let MachineCommandContext {
        protocol,
        events,
        providers,
        ..
    } = context;
    let account = request.account_id.clone();
    let provider = request.plugin_id.clone();
    let Some(lease) = reserve_usage(
        &providers,
        protocol,
        &provider,
        &account,
        &request_id,
        &events,
    ) else {
        return;
    };
    let invocation = execution.portable_usage(*request).with_protocol(protocol);
    tokio::spawn(async move {
        let result = crate::account_admission::finite(lease, &providers, async {
            if protocol >= crate::machine_protocol::PORTABLE_USAGE_PROTOCOL_VERSION {
                providers.collect_portable_usage(invocation).await
            } else {
                Err(anyhow::anyhow!("machine_usage_update_required"))
            }
        })
        .await;
        let detail = result.as_ref().err().map(|error| {
            let code = crate::machine_protocol::portable_usage::portable_usage_error_code(
                &error.to_string(),
            );
            tracing::warn!(account = account.as_str(), %provider, reason = code, "Portable account usage failed");
            code.to_owned()
        });
        let busy = result
            .as_ref()
            .err()
            .and_then(crate::account_admission::busy);
        let _ = events.send(MachineEvent::PluginHostResponse {
            busy: (protocol
                >= crate::machine_protocol::SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION)
                .then_some(busy)
                .flatten(),
            request_id,
            accepted: result.is_ok(),
            started: !matches!(
                detail.as_deref(),
                Some("containment_unavailable" | "account_busy")
            ),
            payload: result.ok(),
            detail,
        });
    });
}

/// Immediate banked reset of a named portable account (protocol 51). Only
/// the closed reset reply or a closed code leaves the Machine.
pub(super) fn portable_reset(
    command: MachineCommand,
    context: MachineCommandContext,
    execution: &PluginExecutionScope,
) {
    let MachineCommand::ConsumePortableReset {
        request_id,
        request,
    } = command
    else {
        return;
    };
    let MachineCommandContext {
        protocol,
        events,
        providers,
        ..
    } = context;
    let account = request.account_id.clone();
    let provider = request.plugin_id.clone();
    let Some(lease) = reserve_usage(
        &providers,
        protocol,
        &provider,
        &account,
        &request_id,
        &events,
    ) else {
        return;
    };
    let invocation = execution.portable_reset(*request).with_protocol(protocol);
    tokio::spawn(async move {
        let result = crate::account_admission::finite(lease, &providers, async {
            if protocol >= crate::machine_protocol::portable_usage::PORTABLE_RESET_PROTOCOL_VERSION
            {
                providers.consume_portable_reset(invocation).await
            } else {
                Err(anyhow::anyhow!("machine_usage_update_required").into())
            }
        })
        .await;
        let event = match result {
            Ok(payload) => MachineEvent::PluginHostResponse {
                busy: None,
                request_id,
                accepted: true,
                started: true,
                payload: Some(payload),
                detail: None,
            },
            Err(failure) => {
                let code =
                    crate::machine_protocol::native_usage_error_code(&failure.error.to_string());
                let code = if code == "native_usage_unavailable" {
                    crate::machine_protocol::portable_usage::portable_usage_error_code(
                        &failure.error.to_string(),
                    )
                } else {
                    code
                };
                tracing::warn!(account = account.as_str(), %provider, started = failure.started,
                    reason = code, "Portable account reset failed");
                MachineEvent::PluginHostResponse {
                    busy: None,
                    request_id,
                    accepted: false,
                    started: failure.started,
                    payload: None,
                    detail: Some(code.to_owned()),
                }
            }
        };
        let _ = events.send(event);
    });
}

/// Idle renewal of a named portable account's sign-in (protocol 52). Only a
/// closed outcome or a closed code leaves the Machine; a refreshed credential
/// leaves through the ordinary refresh observation.
pub(super) fn portable_renewal(
    command: MachineCommand,
    context: MachineCommandContext,
    execution: &PluginExecutionScope,
) {
    let MachineCommand::RenewPortableCredential {
        request_id,
        request,
    } = command
    else {
        return;
    };
    let MachineCommandContext {
        protocol,
        events,
        providers,
        ..
    } = context;
    let account = request.account_id.clone();
    let provider = request.plugin_id.clone();
    let Some(lease) = reserve_usage(
        &providers,
        protocol,
        &provider,
        &account,
        &request_id,
        &events,
    ) else {
        return;
    };
    let invocation = execution.portable_renewal(*request).with_protocol(protocol);
    tokio::spawn(async move {
        let result = crate::account_admission::finite(lease, &providers, async {
            if protocol
                >= crate::machine_protocol::portable_usage::PORTABLE_RENEWAL_PROTOCOL_VERSION
            {
                providers.renew_portable_credential(invocation).await
            } else {
                Err(anyhow::anyhow!("machine_usage_update_required").into())
            }
        })
        .await;
        let event = match result {
            Ok(payload) => {
                tracing::info!(account = account.as_str(), %provider,
                    outcome = payload["outcome"].as_str().unwrap_or_default(),
                    "Portable account renewal finished");
                MachineEvent::PluginHostResponse {
                    busy: None,
                    request_id,
                    accepted: true,
                    started: true,
                    payload: Some(payload),
                    detail: None,
                }
            }
            Err(failure) => {
                let code = crate::machine_protocol::portable_usage::portable_usage_error_code(
                    &failure.error.to_string(),
                );
                tracing::warn!(account = account.as_str(), %provider, started = failure.started,
                    reason = code, "Portable account renewal failed");
                MachineEvent::PluginHostResponse {
                    busy: None,
                    request_id,
                    accepted: false,
                    started: failure.started,
                    payload: None,
                    detail: Some(code.to_owned()),
                }
            }
        };
        let _ = events.send(event);
    });
}

/// Document translation on a named portable account (protocol 75). Only the
/// bounded translation reply or a closed code leaves the Machine.
pub(super) fn portable_translation(
    command: MachineCommand,
    context: MachineCommandContext,
    execution: &PluginExecutionScope,
) {
    let MachineCommand::TranslatePortableBlocks {
        request_id,
        request,
    } = command
    else {
        return;
    };
    let MachineCommandContext {
        protocol,
        events,
        providers,
        ..
    } = context;
    let account = request.account_id.clone();
    let provider = request.plugin_id.clone();
    let Some(lease) = reserve_usage(
        &providers,
        protocol,
        &provider,
        &account,
        &request_id,
        &events,
    ) else {
        return;
    };
    let invocation = execution
        .portable_translation(*request)
        .with_protocol(protocol);
    tokio::spawn(async move {
        let result = crate::account_admission::finite(lease, &providers, async {
            if protocol
                >= crate::machine_protocol::portable_usage::PORTABLE_TRANSLATION_PROTOCOL_VERSION
            {
                providers.translate_portable_blocks(invocation).await
            } else {
                Err(anyhow::anyhow!("machine_usage_update_required").into())
            }
        })
        .await;
        let event = match result {
            Ok(payload) => MachineEvent::PluginHostResponse {
                busy: None,
                request_id,
                accepted: true,
                started: true,
                payload: Some(payload),
                detail: None,
            },
            Err(failure) => {
                let code = crate::machine_protocol::portable_usage::portable_usage_error_code(
                    &failure.error.to_string(),
                );
                tracing::warn!(account = account.as_str(), %provider, started = failure.started,
                    reason = code, "Portable account translation failed");
                MachineEvent::PluginHostResponse {
                    busy: None,
                    request_id,
                    accepted: false,
                    started: failure.started,
                    payload: None,
                    detail: Some(code.to_owned()),
                }
            }
        };
        let _ = events.send(event);
    });
}

/// A named envelope carries an account vault's Service-held credential (an
/// entered key or a subscription sign-in), applied into that account's own
/// scope. Named credentials of a native-only Provider (Claude) live solely in
/// its native home and are never delivered this way; an old Controller cannot
/// address account scopes at all.
fn named_auth_refusal(
    envelope: &crate::machine_protocol::SealedProviderAuth,
    protocol: u16,
) -> Option<&'static str> {
    if envelope.account_id.is_default() {
        return None;
    }
    (protocol < crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION
        || (envelope.provider_id == "antigravity"
            && protocol < crate::machine_protocol::ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION)
        || (envelope.action == crate::machine_protocol::ProviderAuthAction::Apply
            && crate::provider_account::portable_credentials_allowed(
                &envelope.account_id,
                &envelope.provider_id,
            )
            .is_err()))
    .then_some("Named Provider account runtime admission is not available")
}

/// The credential reply is private and correlated; all errors collapse to
/// refusal without including the file path, probe output or bundle.
fn export_native_login(
    protocol: u16,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    providers: Arc<MachinePluginStore>,
    request_id: String,
    request: crate::machine_protocol::native_promotion::Request,
) {
    tokio::spawn(async move {
        let bundle = if protocol >= crate::machine_protocol::ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION {
            let lease = providers.admissions.reserve_for_protocol(
                protocol,
                &request.profile.provider_id,
                &request.profile.account_id,
                crate::machine_protocol::account_admission::HolderKind::Login,
                &request_id,
            );
            match lease {
                Ok(lease) => crate::account_admission::finite(
                    lease,
                    &providers,
                    tokio::time::timeout(
                        std::time::Duration::from_secs(20),
                        providers.export_native_login(request),
                    ),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .map(Box::new),
                Err(_) => None,
            }
        } else {
            None
        };
        let _ = events.send(MachineEvent::NativeLoginExported { request_id, bundle });
    });
}

/// Answer `QueryNativeProfile`: a login interrupted by a Machine crash (for a
/// sandboxed one, finished by the daemon) is recovered before it is
/// observed, not only when another login starts. A live owner is never
/// touched.
fn observe_native_profile(
    protocol: u16,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    providers: Arc<MachinePluginStore>,
    (request_id, provider, account_id, generation, login_request_id): (
        String,
        String,
        crate::provider_account::ProviderAccountId,
        u64,
        String,
    ),
) {
    tokio::spawn(async move {
        if protocol < crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION {
            let _ = events.send(MachineEvent::NativeProfileObserved {
                request_id,
                profile: None,
            });
            return;
        }
        if let Err(error) = providers
            .recover_abandoned_native_logins(&provider, &login_request_id)
            .await
        {
            tracing::warn!(%provider, generation, error = %format!("{error:#}"), "native login recovery before observation failed");
        }
        let profile = providers
            .observe_native_profile(&account_id, &provider, generation, &login_request_id)
            .ok()
            .map(Box::new);
        let _ = events.send(MachineEvent::NativeProfileObserved {
            request_id,
            profile,
        });
    });
}

pub(super) async fn probe_account_refresh(
    providers: &Arc<MachinePluginStore>,
    candidate: &crate::machine_plugins::ProviderAuthRefreshCandidate,
    protocol: u16,
) -> Option<anyhow::Result<Option<crate::provider_account::NativeIdentity>>> {
    let lease = providers.admissions.reserve_for_protocol(
        protocol,
        &candidate.provider_id,
        &candidate.account_id,
        crate::machine_protocol::account_admission::HolderKind::Login,
        &uuid::Uuid::new_v4().to_string(),
    );
    match lease {
        Ok(lease) => Some(
            crate::account_admission::finite(
                lease,
                providers,
                providers.validate_auth_refresh_candidate(candidate),
            )
            .await,
        ),
        Err(_) => None, // busy refresh observation is retried by the ordinary watcher
    }
}

pub(super) fn probe_declared_auth(
    rules: &crate::plugin_auth_probe::CliAuthRuleSet,
) -> (AuthState, Option<String>) {
    let outcome = crate::plugin_auth_probe::evaluate(rules);
    let state = match outcome.state {
        crate::plugin_auth_probe::CliAuthProbeState::SignedIn => AuthState::SignedIn,
        crate::plugin_auth_probe::CliAuthProbeState::SignedOut => AuthState::SignedOut,
        crate::plugin_auth_probe::CliAuthProbeState::Error => AuthState::Error,
        crate::plugin_auth_probe::CliAuthProbeState::Unsupported => AuthState::Unsupported,
    };
    (state, outcome.detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn custody_denial_precedes_serialized_admission() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(tmp.path()));
        let provider = "matrix-pi-anthropic";
        let envelope: crate::machine_protocol::SealedProviderAuth =
            serde_json::from_value(serde_json::json!({
                "envelope_schema":2, "provider_id":provider,
                "account_id":uuid::Uuid::new_v4().to_string(), "auth_generation":1,
                "auth_contract_fingerprint":"fixture", "projection_schema":"fixture",
                "action":"apply", "ephemeral_public_key":"", "nonce":"", "ciphertext":"",
                "service_public_key":"", "signature":"",
            }))
            .unwrap();
        let account = envelope.account_id.clone();
        store
            .admissions
            .mark_serialized_for_test(provider, &account);
        let protocol = |envelope| {
            MachineCommand::ApplyProviderAuth {
                request_id: "req".into(),
                envelope: Box::new(envelope),
            }
            .minimum_protocol()
        };
        assert_eq!(
            protocol(envelope.clone()),
            crate::machine_protocol::PINNED_CUSTODY_PROTOCOL_VERSION
        );
        let mut wipe = envelope.clone();
        wipe.action = crate::machine_protocol::ProviderAuthAction::Wipe;
        assert_eq!(
            protocol(wipe),
            crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION
        );
        let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (runtime, _commands) = tokio::sync::mpsc::unbounded_channel();
        apply_provider_auth(
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            events,
            store.clone(),
            runtime,
            "req".into(),
            Box::new(envelope),
        );
        assert!(
            matches!(rx.try_recv().unwrap(), MachineEvent::CommandResult {accepted:false,detail:Some(reason),..} if reason == "pinned_custody_refused")
        );
        assert!(
            store
                .admissions
                .query(provider, &account)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn only_vault_named_accounts_receive_service_credentials() {
        let envelope = |provider: &str, account: crate::provider_account::ProviderAccountId| {
            serde_json::from_value::<crate::machine_protocol::SealedProviderAuth>(
                serde_json::json!({
                    "envelope_schema": 2, "provider_id": provider, "account_id": account,
                    "auth_generation": 1, "auth_contract_fingerprint": "sha256:x",
                    "projection_schema": "p", "action": "apply",
                    "ephemeral_public_key": "", "nonce": "", "ciphertext": "",
                    "service_public_key": "", "signature": ""
                }),
            )
            .unwrap()
        };
        let named: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let current = crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION;
        for provider in [
            "claude-deepseek",
            "codex-deepseek",
            "deepseek-harness",
            "codex",
            "grok",
        ] {
            assert_eq!(
                named_auth_refusal(&envelope(provider, named.clone()), current),
                None
            );
            assert!(named_auth_refusal(&envelope(provider, named.clone()), current - 1).is_some());
        }
        let mut wipe = envelope("claude-code", named.clone());
        wipe.action = crate::machine_protocol::ProviderAuthAction::Wipe;
        assert!(named_auth_refusal(&wipe, current).is_none());
        assert!(named_auth_refusal(&wipe, current - 1).is_some());
        // Claude named accounts stay native per Machine.
        assert!(named_auth_refusal(&envelope("claude-code", named.clone()), current).is_some());
        assert_eq!(
            named_auth_refusal(&envelope("claude-code", Default::default()), 0),
            None
        );
    }
}

#[cfg(test)]
mod protocol_tests {
    use super::*;

    #[test]
    fn named_auth_refusal_antigravity_requires_protocol_68() {
        let mut envelope: crate::machine_protocol::SealedProviderAuth =
            serde_json::from_value(serde_json::json!({
                "envelope_schema":2, "provider_id":"antigravity",
                "account_id":uuid::Uuid::new_v4().to_string(), "auth_generation":1,
                "auth_contract_fingerprint":"fixture", "projection_schema":"fixture",
                "action":"apply", "ephemeral_public_key":"", "nonce":"", "ciphertext":"",
                "service_public_key":"", "signature":"",
            }))
            .unwrap();
        for action in [
            crate::machine_protocol::ProviderAuthAction::Apply,
            crate::machine_protocol::ProviderAuthAction::Wipe,
        ] {
            envelope.action = action;
            assert!(named_auth_refusal(&envelope, 67).is_some());
            assert!(named_auth_refusal(&envelope, 68).is_none());
        }
        envelope.provider_id = "claude-code".into();
        assert!(named_auth_refusal(&envelope, 68).is_none());
        envelope.action = crate::machine_protocol::ProviderAuthAction::Apply;
        assert!(named_auth_refusal(&envelope, 68).is_some());
        envelope.provider_id = "codex".into();
        assert!(named_auth_refusal(&envelope, 67).is_none());
    }
}

pub(super) fn idle_renewal(command: MachineCommand, context: MachineCommandContext) {
    let MachineCommand::IdleRenewal {
        ref account_id,
        ref request_id,
        ..
    } = command
    else {
        return;
    };
    let MachineCommandContext {
        events,
        providers,
        durable_state,
        protocol,
        ..
    } = context;
    let collecting =
        matches!(&command, MachineCommand::IdleRenewal { phase, .. } if phase == "collect");
    let request_id = request_id.clone();
    let store = providers.for_account(account_id);
    let lease = providers.admissions.reserve_for_protocol(
        protocol,
        "codex",
        account_id,
        crate::machine_protocol::account_admission::HolderKind::Usage,
        &request_id,
    );
    tokio::spawn(async move {
        let result = async {
            let store = store?;
            crate::account_admission::finite(
                lease?,
                &providers,
                store.idle_operation(&command, &durable_state),
            )
            .await
        }
        .await;
        let unused = collecting && matches!(result, Ok(None));
        let accepted = result.is_ok();
        if let Ok(Some(event)) = result {
            let _ = events.send(event);
        }
        let _ = events.send(MachineEvent::CommandResult {
            request_id,
            accepted,
            busy: None,
            detail: unused.then(|| "idle-unused".into()),
        });
    });
}
