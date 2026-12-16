//! `MachineCommand` family routed by `handle_machine_command`: Provider login and logout flows.

use super::*;

pub(super) fn handle(command: MachineCommand, context: MachineCommandContext) {
    let MachineCommandContext {
        protocol,
        events,
        components,
        providers,
        durable_state,
        zed_adapter_socket,
        login_sessions,
        ..
    } = context;
    match command {
        MachineCommand::QueryLoginStop { request_id, login } => {
            let observation = login_account_store(&providers, &login.account_id, protocol)
                .and_then(|store| {
                    anyhow::ensure!(!login.account_id.is_default(), "named account required");
                    store.observe_login_stop(&login)
                })
                .ok()
                .flatten();
            let _ = events.send(MachineEvent::LoginStopObserved {
                request_id,
                observation,
            });
        }
        MachineCommand::NativeLogout { request_id, logout } => {
            spawn_native_logout(
                protocol,
                request_id,
                logout,
                providers,
                durable_state,
                login_sessions,
                events,
            );
        }
        MachineCommand::BeginNativeLogin {
            request_id,
            provider,
            account_id,
            spec,
        } => {
            let Some(lease) = reserve_login(
                &providers,
                protocol,
                &provider,
                &account_id,
                &request_id,
                &events,
            ) else {
                return;
            };
            let scoped = login_account_store(&providers, &account_id, protocol).and_then(|store| {
                // The native login itself requires a signed identity recipe
                // of the installed Provider; only named accounts own one.
                anyhow::ensure!(!account_id.is_default(), "native account required");
                Ok(store)
            });
            match scoped {
                Ok(providers) => native_login::start(
                    request_id,
                    provider,
                    spec,
                    providers,
                    events,
                    login_sessions,
                    lease,
                ),
                Err(error) => {
                    let _ = events.send(MachineEvent::CommandResult {
                        busy: None,
                        request_id,
                        accepted: false,
                        detail: Some(error.to_string()),
                    });
                }
            }
        }
        MachineCommand::BeginLogin {
            request_id,
            provider,
            account_id,
            auth_method,
        } => {
            begin_login(
                request_id,
                provider,
                account_id,
                auth_method,
                protocol,
                providers,
                events,
                components,
                zed_adapter_socket,
                login_sessions,
            );
        }
        MachineCommand::CancelLogin { request_id } => {
            let accepted = cancel_admitted_login(&providers, &login_sessions, &request_id);
            let _ = events.send(MachineEvent::CommandResult {
                busy: None,
                request_id,
                accepted,
                detail: (!accepted).then_some(
                    "login request is inactive or cleanup remains unconfirmed".to_owned(),
                ),
            });
        }
        MachineCommand::CancelLoginRequest {
            request_id,
            login_request_id,
        } => {
            let accepted = cancel_admitted_login(&providers, &login_sessions, &login_request_id);
            let _ = events.send(MachineEvent::CommandResult {
                busy: None,
                request_id,
                accepted,
                detail: (!accepted).then_some(
                    "login request is inactive or cleanup remains unconfirmed".to_owned(),
                ),
            });
        }
        MachineCommand::SubmitLoginCode { request_id, code } => {
            let accepted = submit_login_code(&login_sessions, &request_id, &code);
            let _ = events.send(MachineEvent::CommandResult {
                busy: None,
                request_id,
                accepted,
                detail: (!accepted).then_some("login request is not accepting a code".to_owned()),
            });
        }
        other => tracing::error!(
            command = ?std::mem::discriminant(&other),
            "machine command routed to the wrong family (command_login)"
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn begin_login(
    request_id: String,
    provider: String,
    account_id: crate::provider_account::ProviderAccountId,
    auth_method: Option<String>,
    protocol: u16,
    providers: Arc<MachinePluginStore>,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    components: Arc<ComponentStore>,
    zed_adapter_socket: Option<PathBuf>,
    login_sessions: LoginSessions,
) {
    let Some(lease) = reserve_login(
        &providers,
        protocol,
        &provider,
        &account_id,
        &request_id,
        &events,
    ) else {
        return;
    };
    let providers = match login_account_store(&providers, &account_id, protocol) {
        Ok(providers) => providers,
        Err(error) => {
            let _ = events.send(MachineEvent::CommandResult {
                busy: None,
                request_id,
                accepted: false,
                detail: Some(error.to_string()),
            });
            return;
        }
    };
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let (input_tx, input_rx) = tokio::sync::mpsc::channel(1);
    let done_guard = {
        let mut sessions = login_sessions.lock();
        let std::collections::hash_map::Entry::Vacant(entry) = sessions.entry(request_id.clone())
        else {
            let _ = events.send(MachineEvent::CommandResult {
                busy: None,
                request_id,
                accepted: false,
                detail: Some("authentication request is already active".into()),
            });
            return;
        };
        let (session, done_guard) = LoginSession::for_account(
            provider.clone(),
            providers.account_id().clone(),
            cancel_tx,
            input_tx,
        );
        entry.insert(session);
        done_guard
    };
    tokio::spawn(async move {
        let _done_guard = done_guard;
        let store = Arc::clone(&providers);
        crate::account_admission::finite(
            lease,
            &store,
            run_login(
                request_id,
                provider,
                auth_method,
                events,
                components,
                providers,
                zed_adapter_socket,
                LoginIo {
                    cancel: cancel_rx,
                    input: input_rx,
                    sessions: login_sessions,
                },
            ),
        )
        .await;
    });
}

fn reserve_login(
    providers: &MachinePluginStore,
    protocol: u16,
    provider: &str,
    account: &crate::provider_account::ProviderAccountId,
    request: &str,
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
) -> Option<Option<crate::account_admission::Lease>> {
    match providers.admissions.reserve_for_protocol(
        protocol,
        provider,
        account,
        crate::machine_protocol::account_admission::HolderKind::Login,
        request,
    ) {
        Ok(lease) => Some(lease),
        Err(error) => {
            let busy = crate::account_admission::busy(&error);
            let _ = events.send(MachineEvent::CommandResult {
                request_id: request.to_owned(),
                accepted: false,
                detail: Some(error.to_string()),
                busy: busy.clone(),
            });
            // Login UI and async observers use the normal LoginState path.
            let _ = events.send(MachineEvent::LoginState {
                request_id: request.to_owned(),
                provider: provider.to_owned(),
                state: AuthState::Error,
                account_label: None,
                detail: Some(error.to_string()),
                busy,
            });
            None
        }
    }
}

async fn stop_holder(
    providers: &MachinePluginStore,
    durable_state: &crate::machine_broker::DurableStateView,
    login_sessions: &LoginSessions,
    holder: &crate::machine_protocol::account_admission::Holder,
) -> anyhow::Result<()> {
    use crate::machine_protocol::account_admission::HolderKind;
    let ticket = providers.admissions.begin_stop(holder)?;
    match holder.busy.holder_kind {
        HolderKind::Worker => durable_state.stop_admission_worker(ticket).await,
        kind => {
            if kind == HolderKind::Login
                && let Some(request) = &holder.request_id
            {
                request_login_cancel(login_sessions, request);
            }
            ticket.stop_processes(providers).await?;
            ticket.finish(providers).await
        }
    }
}

pub(super) fn account_admission(command: MachineCommand, context: MachineCommandContext) {
    let (request_id, provider, account_id, stop) = match command {
        MachineCommand::QueryAccountAdmission {
            request_id,
            provider,
            account_id,
        } => (request_id, provider, account_id, None),
        MachineCommand::StopAccountAdmission {
            request_id,
            provider,
            account_id,
            operation_id,
        } => (request_id, provider, account_id, Some(operation_id)),
        _ => return,
    };
    tokio::spawn(async move {
        let providers = &context.providers;
        let result = async {
            let holder = providers.admissions.query(&provider, &account_id)?;
            if let Some(operation) = stop.as_deref() {
                let holder = holder.as_ref().context("account admission not held")?;
                anyhow::ensure!(
                    holder.busy.operation_id == operation,
                    "account admission holder changed"
                );
                stop_holder(
                    providers,
                    &context.durable_state,
                    &context.login_sessions,
                    holder,
                )
                .await?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        let holder = providers
            .admissions
            .query(&provider, &account_id)
            .ok()
            .flatten();
        let _ = context.events.send(MachineEvent::AccountAdmissionObserved {
            request_id,
            holder,
            stopped: stop.is_some() && result.is_ok(),
            detail: result.err().map(|e| e.to_string()),
        });
    });
}

async fn reserve_logout(
    protocol: u16,
    providers: &MachinePluginStore,
    durable_state: &crate::machine_broker::DurableStateView,
    logins: &LoginSessions,
    logout: &crate::provider_account::NativeLogoutRequest,
) -> anyhow::Result<Option<crate::account_admission::Lease>> {
    use crate::machine_protocol::account_admission::HolderKind;
    let claim = || {
        providers.admissions.reserve_for_protocol(
            protocol,
            &logout.provider_id,
            &logout.account_id,
            HolderKind::Logout,
            &logout.operation_id,
        )
    };
    match claim() {
        Ok(lease) => Ok(lease),
        Err(error)
            if crate::account_admission::busy(&error)
                .is_some_and(|busy| busy.holder_kind != HolderKind::Logout) =>
        {
            let expected = crate::account_admission::busy(&error);
            let Some(holder) = providers
                .admissions
                .query(&logout.provider_id, &logout.account_id)?
            else {
                return claim();
            };
            // Do not stop a successor that won admission after the contended claim.
            if expected.as_ref() != Some(&holder.busy) {
                return Err(holder.busy.into());
            }
            if stop_holder(providers, durable_state, logins, &holder)
                .await
                .is_err()
            {
                return Err(holder.busy.into());
            }
            claim()
        }
        Err(error) => Err(error),
    }
}

fn spawn_native_logout(
    protocol: u16,
    request_id: String,
    logout: crate::provider_account::NativeLogoutRequest,
    providers: Arc<MachinePluginStore>,
    durable_state: crate::machine_broker::DurableStateView,
    login_sessions: LoginSessions,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
) {
    tokio::spawn(async move {
        let lease = match reserve_logout(
            protocol,
            &providers,
            &durable_state,
            &login_sessions,
            &logout,
        )
        .await
        {
            Ok(lease) => lease,
            Err(error) => {
                let _ = events.send(MachineEvent::NativeLogoutObserved {
                    request_id,
                    observation: None,
                    busy: crate::account_admission::busy(&error),
                });
                return;
            }
        };
        let scoped =
            login_account_store(&providers, &logout.account_id, protocol).and_then(|store| {
                anyhow::ensure!(
                    !logout.account_id.is_default()
                        && !login_sessions.lock().contains_key(&logout.login_request_id),
                    "native login must be stopped before logout"
                );
                Ok(store)
            });
        let mut observation = crate::account_admission::finite(lease, &providers, async {
            match scoped {
                Ok(store) if crate::provider_account::named_only(&logout.provider_id) => {
                    let _account_gate = store.lock_account_fence_gate(&logout.account_id).await;
                    let store_for_fence = Arc::clone(&store);
                    let account_for_fence = logout.account_id.clone();
                    let provider_for_fence = logout.provider_id.clone();
                    let fenced = tokio::task::spawn_blocking(move || {
                        store_for_fence.ensure_account_fenced_for_logout(
                            &account_for_fence,
                            &provider_for_fence,
                        )
                    })
                    .await
                    .is_ok_and(|res| res.is_ok());
                    let quiesced = fenced
                        && !has_active_account_login(
                            &login_sessions,
                            &logout.provider_id,
                            &logout.account_id,
                        )
                        && durable_state
                            .account_workers_quiesced(&logout.provider_id, &logout.account_id)
                            .await
                            .is_ok()
                        && store
                            .recover_fenced_native_auth_processes(&logout.provider_id)
                            .await
                            .is_ok();
                    if quiesced {
                        native_logout::observe(&store, logout).await
                    } else {
                        None
                    }
                }
                Ok(store) => native_logout::observe(&store, logout).await,
                Err(_) => None,
            }
        })
        .await;
        // A Controller below the account-sandbox protocol denies the
        // sandbox cleanup fields; it never sent a sandboxed logout.
        if protocol < crate::machine_protocol::ACCOUNT_FENCE_PROTOCOL_VERSION
            && let Some(observation) = observation.as_mut()
        {
            observation.credential_cleared = None;
            observation.history_retained = None;
        }
        let _ = events.send(MachineEvent::NativeLogoutObserved {
            busy: None,
            request_id,
            observation,
        });
    });
}

/// The login scope of `account`: the default store, or a named account
/// scope admitted only from an account-aware Controller.
pub(super) fn login_account_store(
    providers: &Arc<MachinePluginStore>,
    account: &crate::provider_account::ProviderAccountId,
    protocol: u16,
) -> anyhow::Result<Arc<MachinePluginStore>> {
    if account.is_default() {
        anyhow::ensure!(
            providers.account_id().is_default(),
            "login account scope mismatch"
        );
        return Ok(Arc::clone(providers));
    }
    anyhow::ensure!(
        protocol >= crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION,
        "named account login requires an account-aware Controller"
    );
    Ok(Arc::new(providers.for_account(account)?))
}

pub(super) fn refuse_portable_login(
    login: &LoginIo,
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    request_id: String,
    detail: String,
) {
    login.sessions.lock().remove(&request_id);
    let _ = events.send(MachineEvent::CommandResult {
        busy: None,
        request_id,
        accepted: false,
        detail: Some(detail),
    });
}

pub(super) async fn spawn_portable_login_process(
    (mut process, mut unit_guard): (tokio::process::Command, network_policy::TransientUnitGuard),
    network_required: bool,
    providers: &MachinePluginStore,
    login: &LoginIo,
    request: &str,
    deadline: tokio::time::Instant,
) -> Result<
    (
        tokio::process::Child,
        Option<login_process::Containment>,
        network_policy::TransientUnitGuard,
    ),
    String,
> {
    if network_required && unit_guard.unit_binding().is_none() {
        return Err("signed login network policy unavailable".into());
    }
    // The wrapper's systemd-run process and its service unit are separate
    // trees. Pin the unit before spawn, and give the admission lease both.
    if unit_guard.bind_cgroup(providers).await.is_err() {
        unit_guard.disarm();
        return Err("login unit cgroup unavailable".into());
    }
    process
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let admission = crate::account_admission::current();
    let containment =
        if providers.account_id().is_default() && admission.is_none() && !network_required {
            None
        } else {
            match login_process::Containment::prepare(&mut process) {
                Ok(containment) => Some(containment),
                Err(_) => {
                    unit_guard.disarm();
                    return Err("named login process containment unavailable".into());
                }
            }
        };
    let child = if let Some(lease) = admission.as_ref() {
        lease
            .spawn_bound(
                containment
                    .as_ref()
                    .expect("serialized containment")
                    .identity(),
                unit_guard.unit_binding(),
                None,
                || {
                    login
                        .spawn(request, deadline, &mut process)
                        .map_err(anyhow::Error::msg)
                },
            )
            .map_err(|error| error.to_string())
    } else {
        login.spawn(request, deadline, &mut process)
    };
    match child {
        Ok(child) => Ok((child, containment, unit_guard)),
        Err(error) => {
            unit_guard.disarm();
            Err(error)
        }
    }
}

pub(super) async fn finish_portable_login_process(
    status: &mut Result<std::process::ExitStatus, login_process::Failure>,
    mut unit_guard: network_policy::TransientUnitGuard,
    providers: &MachinePluginStore,
    contained: bool,
    (provider, request): (&str, &str),
    candidate_cleanup: &mut crate::machine_plugins::AuthCandidateCleanup,
) {
    // As for native login, a completed systemd-run leader is not enough:
    // never release or export the candidate until its unit is also gone.
    if unit_guard.finish(providers, status.is_err()).await.is_err() {
        *status = Err(login_process::Failure::Cleanup);
    }
    if !matches!(status, Err(login_process::Failure::Cleanup)) {
        if contained
            && providers
                .mark_auth_candidate_tree_exited(provider, request)
                .is_err()
        {
            *status = Err(login_process::Failure::Cleanup);
        } else {
            candidate_cleanup.process_exited();
        }
    }
}

fn cancel_admitted_login(
    providers: &Arc<MachinePluginStore>,
    sessions: &LoginSessions,
    request: &str,
) -> bool {
    let ticket = match providers.admissions.login_holder(request) {
        Ok(Some(holder)) => match providers.admissions.begin_stop(&holder) {
            Ok(ticket) => Some(ticket),
            Err(_) => return false,
        },
        Ok(None) => None,
        Err(_) => return false,
    };
    let accepted = request_login_cancel(sessions, request);
    if let Some(ticket) = ticket {
        let providers = providers.clone();
        tokio::spawn(async move {
            if ticket.stop_processes(&providers).await.is_ok() {
                let _ = ticket.finish(&providers).await;
            }
        });
    }
    accepted
}

#[cfg(test)]
mod confinement_tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn antigravity_portable_login_requires_signed_network_confinement() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(root.path());
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../plugins/antigravity/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        // The manifest carries this exact host-enforced policy, including
        // for its portable sign-in command.
        let network = package.manifest.runtime.network;
        assert_eq!(
            network,
            Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1)
        );
        let (wrapped, mut unit) = crate::machine_floor::with_profile(|| {
            network_policy::authentication_process_with_network(
                "antigravity",
                Path::new("/fixture/agy"),
                &[],
                &BTreeMap::new(),
                &cowboy_provider_sdk::AuthTerminal::Pipes,
                root.path(),
                network,
            )
        });
        let argv: Vec<_> = wrapped
            .as_std()
            .get_args()
            .map(|a| a.to_str().unwrap())
            .collect();
        assert_eq!(
            argv[argv.len() - 5..],
            [
                "/matrix-warp-enter",
                "--proxy-socket",
                "/proxy.sock",
                "--",
                "/fixture/agy"
            ]
        );
        assert_eq!(wrapped.as_std().get_program(), "systemd-run");
        assert!(
            wrapped
                .as_std()
                .get_args()
                .any(|arg| arg == "--property=RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK")
        );
        assert!(wrapped.as_std().get_args().any(|arg| {
            arg.to_str().is_some_and(|s| {
                s.starts_with("--property=UnsetEnvironment=") && s.contains("HTTPS_PROXY")
            })
        }));
        assert!(!wrapped.as_std().get_args().any(|arg| {
            arg.to_str().is_some_and(|s| {
                s.starts_with("--setenv=HTTP_PROXY=")
                    || s.starts_with("--setenv=HTTPS_PROXY=")
                    || s.starts_with("--setenv=ALL_PROXY=")
                    || s.starts_with("--setenv=http_proxy=")
                    || s.starts_with("--setenv=https_proxy=")
            })
        }));
        assert!(unit.unit_binding().is_some());
        // No test ever starts or stops a real systemd unit.
        unit.disarm();
        let (_cancel, cancel) = tokio::sync::watch::channel(false);
        let (_sender, input) = tokio::sync::mpsc::channel(1);
        let login = LoginIo {
            cancel,
            input,
            sessions: Default::default(),
        };
        let unconfined = network_policy::authentication_process_with_network(
            "antigravity",
            Path::new("/fixture/agy"),
            &[],
            &BTreeMap::new(),
            &cowboy_provider_sdk::AuthTerminal::Pipes,
            root.path(),
            None,
        );
        let result = spawn_portable_login_process(
            unconfined,
            true,
            &scoped,
            &login,
            "fixture",
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await;
        assert!(
            matches!(result, Err(message) if message == "signed login network policy unavailable")
        );
    }
}
