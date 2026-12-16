//! Native-owned login. Credential files remain in the reserved runtime home.
use super::*;
use crate::failure_signals::{observe, report as report_failure};
use crate::provider_account::NativeLoginSpec;
use signal_codes::SignalCode;

fn report_record(error: &anyhow::Error, phase: &'static str) {
    report_failure(error, SignalCode::CowboyNativeProfileRecordFailed, phase);
}

pub(super) fn start(
    request: String,
    provider: String,
    spec: NativeLoginSpec,
    providers: Arc<MachinePluginStore>,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    sessions: LoginSessions,
    lease: Option<crate::account_admission::Lease>,
) {
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let (input_tx, input_rx) = tokio::sync::mpsc::channel(1);
    let done_guard = {
        let mut entries = sessions.lock();
        let std::collections::hash_map::Entry::Vacant(entry) = entries.entry(request.clone())
        else {
            let _ = events.send(MachineEvent::CommandResult {
                busy: None,
                request_id: request,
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
        let mut login = LoginIo {
            cancel: cancel_rx,
            input: input_rx,
            sessions,
        };
        let result = crate::account_admission::finite(lease, &providers, async {
            let result = run(&request, &provider, &spec, &providers, &events, &mut login).await;
            // A confirmed stop of the admission must also observe that
            // this request no longer owns a login registry entry.
            login.sessions.lock().remove(&request);
            result
        })
        .await;
        let _ = events.send(MachineEvent::LoginState {
            busy: None,
            request_id: request,
            provider,
            state: if result.is_ok() {
                AuthState::Pending
            } else {
                AuthState::Error
            },
            account_label: None,
            detail: Some(result.err().unwrap_or_else(|| {
                "native completion recorded locally; awaiting Controller admission".into()
            })),
        });
    });
}

fn observe_login_record(result: anyhow::Result<()>) {
    observe(
        result,
        SignalCode::CowboyNativeProfileRecordFailed,
        "login_unstarted",
    );
}

#[allow(clippy::too_many_lines)]
async fn run(
    request: &str,
    provider: &str,
    spec: &NativeLoginSpec,
    providers: &MachinePluginStore,
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    login: &mut LoginIo,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + login_process::TIMEOUT;
    let record_unstarted = || {
        observe_login_record(providers.record_native_login_unstarted(
            provider,
            spec.generation,
            request,
        ))
    };
    login_process::check(&login.cancel, deadline).map_err(|error| error.detail().to_owned())?;
    providers
        .recover_abandoned_native_logins(provider, request)
        .await
        .inspect_err(|error| report_record(error, "login_recover"))
        .map_err(|_| "an interrupted native login is still running; retry shortly".to_owned())?;
    let prepared = providers
        .prepare_native_profile(provider, request, spec)
        .inspect_err(|error| report_record(error, "login_prepare"))
        .map_err(|_| {
            "native login preparation failed; reconcile any reserved profile".to_owned()
        })?;
    let cowboy_provider_sdk::AuthExecutor::CommandV1 {
        arguments,
        terminal,
        challenge,
        mut environment,
        preflight,
        ..
    } = prepared.method.executor
    else {
        record_unstarted();
        return Err("native command login required".into());
    };
    let mut relay = ChallengeRelay {
        request,
        provider,
        device: challenge == cowboy_provider_sdk::AuthChallenge::DeviceCode,
        events,
        url: None,
        code: None,
        sent: false,
        expires_at_ms: unix_ms().saturating_add(login_process::TIMEOUT.as_millis() as i64),
    };
    if apply_auth_preflight(&prepared.home, &preflight).is_err() {
        record_unstarted();
        return Err("native login preflight failed; profile remains reserved".to_owned());
    }
    for step in &preflight {
        if let cowboy_provider_sdk::AuthPreflight::EnvFileKeyRequiredV1 { key, .. } = step
            && let Ok(value) = std::env::var(key)
        {
            environment.entry(key.clone()).or_insert(value);
        }
    }
    let (mut process, mut unit_guard) = network_policy::authentication_process_with_network(
        provider,
        &prepared.command,
        &arguments,
        &environment,
        &terminal,
        &prepared.home,
        prepared.network,
    );
    process
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if unit_guard.bind_cgroup(providers).await.is_err() {
        unit_guard.disarm();
        record_unstarted();
        return Err("native login unit cgroup unavailable; profile remains reserved".to_owned());
    }
    let Ok(containment) = login_process::Containment::prepare(&mut process) else {
        unit_guard.disarm();
        record_unstarted();
        return Err("native login containment unavailable; profile remains reserved".to_owned());
    };
    let child = spawn_admitted_login(
        login,
        providers,
        provider,
        spec.generation,
        request,
        deadline,
        containment.identity(),
        &mut unit_guard,
        &mut process,
    )?;
    relay.starting();
    let status = login_process::run_contained(
        child,
        &mut login.cancel,
        &mut login.input,
        deadline,
        |line| relay.line(&line),
        containment,
    )
    .await;
    record_login_exit(
        providers,
        provider,
        spec.generation,
        request,
        &mut unit_guard,
        &status,
    )
    .await?;
    let sessions = login.sessions.lock();
    let status = login_process::reconcile(
        status,
        sessions.contains_key(request),
        &login.cancel,
        deadline,
    )
    .map_err(|error| format!("{}; native profile remains reserved", error.detail()))?;
    if !status.success() {
        return Err("native login did not complete; profile remains reserved".into());
    }
    // Serialize completion with cancellation. Failure, task abortion and a
    // lost event all retain the native home; none rerun login or export tokens.
    let profile = providers
        .complete_native_profile(provider, spec.generation, request)
        .inspect_err(|error| report_record(error, "login_complete"))
        .map_err(|_| "native identity verification failed; profile remains reserved".to_owned())?;
    events
        .send(MachineEvent::NativeProfileCompleted { profile })
        .map_err(|_| "Controller disconnected; native completion retained locally".into())
}

async fn record_login_exit(
    providers: &MachinePluginStore,
    provider: &str,
    generation: u64,
    request: &str,
    unit_guard: &mut network_policy::TransientUnitGuard,
    status: &Result<std::process::ExitStatus, login_process::Failure>,
) -> Result<(), String> {
    // run() returns Cleanup whenever the leader's wait is unconfirmed. All
    // other returned outcomes have reaped the leader, including cancellation.
    // Confirm the transient systemd unit exited BEFORE recording tree exit.
    if matches!(status, Err(login_process::Failure::Cleanup)) {
        observe(
            unit_guard.finish(providers, true).await,
            SignalCode::CowboyNativeProfileRecordFailed,
            "login_finish",
        );
    } else {
        unit_guard
            .finish(providers, status.is_err())
            .await
            .inspect_err(|error| report_record(error, "login_unit_exit"))
            .map_err(|_| {
                "native login unit exit unconfirmed; reconciliation required".to_owned()
            })?;
        providers
            .record_native_login_tree_exit(
                provider,
                generation,
                request,
                matches!(status, Ok(exit) if exit.success()),
            )
            .inspect_err(|error| report_record(error, "login_tree_exit"))
            .map_err(|_| {
                "native login exit persistence failed; reconciliation required".to_owned()
            })?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn spawn_bound_login(
    login: &LoginIo,
    providers: &MachinePluginStore,
    provider: &str,
    generation: u64,
    request: &str,
    deadline: tokio::time::Instant,
    identity: &crate::cgroup::ContainmentIdentity,
    unit_guard: &mut network_policy::TransientUnitGuard,
    process: &mut tokio::process::Command,
) -> Result<tokio::process::Child, String> {
    // Canonical lock order: `login_sessions` -> `auth_candidates`. Holding both
    // across cancel/fence checks, reservation persistence, and synchronous spawn
    // prevents a login from starting after cancellation or an account Stop fence.
    let sessions = login.sessions.lock();
    if !sessions.contains_key(request) {
        drop(sessions);
        unit_guard.disarm();
        observe_login_record(
            providers.record_native_login_unstarted(provider, generation, request),
        );
        return Err(login_process::Failure::Cancelled.detail().into());
    }
    if let Err(error) = login_process::check(&login.cancel, deadline) {
        drop(sessions);
        unit_guard.disarm();
        observe_login_record(
            providers.record_native_login_unstarted(provider, generation, request),
        );
        return Err(error.detail().to_owned());
    }
    providers
        .bind_and_spawn_native_login_process(
            provider,
            generation,
            request,
            identity,
            unit_guard.unit_binding(),
            || process.spawn(),
        )
        .inspect_err(|error| report_record(error, "login_bind_spawn"))
        .map_err(|_| {
            unit_guard.disarm();
            "native login process launch refused".to_owned()
        })
}

/// Publishes the login challenge once its URL (and, for a device flow, its
/// code) appeared in the authentication process's output.
struct ChallengeRelay<'a> {
    request: &'a str,
    provider: &'a str,
    device: bool,
    events: &'a tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    url: Option<String>,
    code: Option<String>,
    sent: bool,
    expires_at_ms: i64,
}

impl ChallengeRelay<'_> {
    fn starting(&self) {
        let _ = self.events.send(MachineEvent::LoginState {
            busy: None,
            request_id: self.request.into(),
            provider: self.provider.into(),
            state: AuthState::Pending,
            account_label: None,
            detail: Some("starting native browser authorization".into()),
        });
    }

    fn line(&mut self, line: &str) {
        let (next_url, next_code) = login_challenge_tokens(line);
        if next_url.is_some() {
            self.url = next_url;
        }
        if next_code.is_some() {
            self.code = next_code;
        }
        if !self.sent
            && (!self.device || self.code.is_some())
            && let Some(url) = self.url.clone()
        {
            let _ = self.events.send(MachineEvent::LoginChallenge {
                request_id: self.request.into(),
                provider: self.provider.into(),
                verification_url: url,
                user_code: self.code.clone(),
                input_required: !self.device,
                input_label: None,
                secret_input: false,
                expires_at_ms: self.expires_at_ms,
            });
            self.sent = true;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_admitted_login(
    login: &LoginIo,
    providers: &MachinePluginStore,
    provider: &str,
    generation: u64,
    request: &str,
    deadline: tokio::time::Instant,
    identity: &crate::cgroup::ContainmentIdentity,
    unit_guard: &mut network_policy::TransientUnitGuard,
    process: &mut tokio::process::Command,
) -> Result<tokio::process::Child, String> {
    let unit = unit_guard
        .unit_binding()
        .map(|(name, path)| (name.to_owned(), path.map(str::to_owned)));
    let mut spawn = || {
        spawn_bound_login(
            login, providers, provider, generation, request, deadline, identity, unit_guard,
            process,
        )
    };
    if let Some(lease) = crate::account_admission::current() {
        let mut invoked = false;
        let result = lease.spawn_bound(
            identity,
            unit.as_ref()
                .map(|(unit, path)| (unit.as_str(), path.as_deref())),
            None,
            || {
                invoked = true;
                spawn().map_err(anyhow::Error::msg)
            },
        );
        if !invoked {
            // The admission fence refused before the native journal's own
            // bind-and-spawn closure ran. No unit or process was dispatched.
            unit_guard.disarm();
            observe_login_record(
                providers.record_native_login_unstarted(provider, generation, request),
            );
        }
        result.map_err(|error| error.to_string())
    } else {
        spawn()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn account_admission_native_login_refused_before_bind_settles_journal() {
        use crate::machine_protocol::account_admission::HolderKind;
        let temp = tempfile::tempdir().unwrap();
        let root = MachinePluginStore::new_for_account_fence_test(temp.path());
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let store = root.for_account(&account).unwrap();
        let path = store.seed_unstarted_native_auth_for_test(false);
        store
            .admissions
            .mark_serialized_for_test("claude-code", &account);
        let lease = store
            .admissions
            .reserve("claude-code", &account, HolderKind::Login, "login-1", None)
            .unwrap()
            .unwrap();
        let holder = store
            .admissions
            .query("claude-code", &account)
            .unwrap()
            .unwrap();
        let ticket = store.admissions.begin_stop(&holder).unwrap();
        let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
        let (input, input_rx) = tokio::sync::mpsc::channel(1);
        let (session, _done) =
            LoginSession::for_account("claude-code".into(), account.clone(), cancel, input);
        let sessions = LoginSessions::default();
        sessions.lock().insert("login-1".into(), session);
        let login = LoginIo {
            cancel: cancel_rx,
            input: input_rx,
            sessions,
        };
        let (mut command, mut unit) = network_policy::authentication_process_with_network(
            "claude-code",
            Path::new("false"),
            &[],
            &BTreeMap::new(),
            &cowboy_provider_sdk::AuthTerminal::Pipes,
            temp.path(),
            Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1),
        );
        assert!(unit.unit_binding().is_some());
        let identity = crate::cgroup::ContainmentIdentity {
            owner: crate::cgroup::ProcessOwner::current().unwrap(),
            directory: PathBuf::from("/sys/fs/cgroup")
                .join(format!("agent-contained-{}", uuid::Uuid::new_v4())),
            device: 1,
            inode: 1,
            root_inode: Some(1),
        };
        let result = crate::account_admission::scope(Some(lease), async {
            spawn_admitted_login(
                &login,
                &store,
                "claude-code",
                1,
                "login-1",
                tokio::time::Instant::now() + Duration::from_secs(1),
                &identity,
                &mut unit,
                &mut command,
            )
        })
        .await;
        assert!(result.is_err());
        assert!(unit.unit_binding().is_none());
        let profile: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(profile["leader_exited"], true);
        assert_eq!(profile["process_tree_exited"], true);
        assert_eq!(profile["login_succeeded"], false);
        assert!(profile["process"]["containment"].is_null());
        ticket.finish(&store).await.unwrap();
    }

    #[tokio::test]
    async fn account_admission_native_login_stop_has_no_live_registry_entry() {
        use crate::machine_protocol::account_admission::HolderKind;
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(temp.path()));
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let store = Arc::new(store.for_account(&account).unwrap());
        store
            .admissions
            .mark_serialized_for_test("claude-code", &account);
        let lease = store
            .admissions
            .reserve("claude-code", &account, HolderKind::Login, "login-1", None)
            .unwrap();
        let sessions = LoginSessions::default();
        let (events, _rx) = tokio::sync::mpsc::unbounded_channel();
        start(
            "login-1".into(),
            "claude-code".into(),
            spec(),
            store.clone(),
            events,
            sessions.clone(),
            lease,
        );
        assert!(sessions.lock().contains_key("login-1"));
        let ticket = store
            .admissions
            .begin_stop(
                &store
                    .admissions
                    .query("claude-code", &account)
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        assert!(request_login_cancel(&sessions, "login-1"));
        ticket.stop_processes(&store).await.unwrap();
        ticket.finish(&store).await.unwrap();
        assert!(!sessions.lock().contains_key("login-1"));
        assert!(
            store
                .admissions
                .query("claude-code", &account)
                .unwrap()
                .is_none()
        );
    }

    fn spec() -> NativeLoginSpec {
        NativeLoginSpec {
            generation: 1,
            method: "native".into(),
            provider_version: "fixture".into(),
            generation_digest: "sha256:fixture".into(),
        }
    }

    #[test]
    fn native_dispatch_requires_account_protocol_and_rejects_secret_fields() {
        let command = MachineCommand::BeginNativeLogin {
            request_id: "request".into(),
            provider: "claude-code".into(),
            account_id: uuid::Uuid::new_v4().to_string().try_into().unwrap(),
            spec: spec(),
        };
        assert_eq!(
            command.minimum_protocol(),
            crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION
        );
        let encoded = serde_json::to_value(command).unwrap();
        assert!(serde_json::from_value::<MachineCommand>(encoded).is_ok());
        let mut invalid = serde_json::to_value(spec()).unwrap();
        invalid["token"] = serde_json::json!("must not be accepted");
        assert!(serde_json::from_value::<NativeLoginSpec>(invalid).is_err());
    }

    #[tokio::test]
    async fn cancelled_native_login_never_prepares_or_dispatches() {
        let temp = tempfile::tempdir().unwrap();
        let root = MachinePluginStore::new(
            temp.path(),
            crate::machine_protocol::Platform::Linux,
            "x86_64".into(),
        )
        .unwrap();
        let store = root
            .for_account(&uuid::Uuid::new_v4().to_string().try_into().unwrap())
            .unwrap();
        let (_cancel_tx, cancel) = tokio::sync::watch::channel(true);
        let (_input_tx, input) = tokio::sync::mpsc::channel(1);
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let mut login = LoginIo {
            cancel,
            input,
            sessions: Default::default(),
        };
        assert_eq!(
            run(
                "request",
                "claude-code",
                &spec(),
                &store,
                &events,
                &mut login,
            )
            .await
            .unwrap_err(),
            "login cancelled"
        );
        assert!(received.try_recv().is_err());
    }
}
