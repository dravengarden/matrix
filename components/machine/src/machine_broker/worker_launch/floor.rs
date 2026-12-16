//! Worker network-policy and Machine-floor confinement helpers.

use super::*;

/// The `systemd-run` property enforcing a signed Provider network policy on
/// the whole worker unit, including the native agent and its MCP children.
pub(in crate::machine_broker) fn network_property(policy: RuntimeNetworkPolicy) -> &'static str {
    match policy {
        RuntimeNetworkPolicy::Ipv4OnlyV1 => {
            "--property=RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK"
        }
    }
}

/// Resolve the `systemd-run` network-confinement property for `session`.
///
/// Always applies unit-level `RestrictAddressFamilies=` unless `policy` is
/// `Ipv4OnlyV1`, the session has validated finalized colocated `direct-native`
/// admission (`colocated_launch`), the host explicitly opted into
/// `host_ipv4_only_egress`, and live verification of PID 1's `user-<euid>.slice`
/// cgroup v2 eBPF IPv6 firewall succeeds. Any verification failure fails closed
/// back to unit-level `RestrictAddressFamilies=`.
#[cfg(test)]
pub(in crate::machine_broker) async fn resolve_worker_network_property(
    session: &StartSession,
    policy: Option<RuntimeNetworkPolicy>,
    host_ipv4_only_egress: Option<&super::super::host_ipv4_only::HostIpv4OnlyEgressConfig>,
) -> Option<&'static str> {
    resolve_worker_network_property_with(
        session,
        policy,
        host_ipv4_only_egress,
        super::super::host_ipv4_only::verify_host_cgroup_ipv4_only,
    )
    .await
}

async fn resolve_worker_network_property_with<'a, F, Fut>(
    session: &StartSession,
    policy: Option<RuntimeNetworkPolicy>,
    host_ipv4_only_egress: Option<&'a super::super::host_ipv4_only::HostIpv4OnlyEgressConfig>,
    verify: F,
) -> Option<&'static str>
where
    F: FnOnce(&'a super::super::host_ipv4_only::HostIpv4OnlyEgressConfig) -> Fut,
    Fut: std::future::Future<Output = Result<String>>,
{
    let policy = policy?;
    match policy {
        RuntimeNetworkPolicy::Ipv4OnlyV1 => {
            let Some(host_config) = host_ipv4_only_egress else {
                return Some(network_property(policy));
            };
            if colocated_launch(session).is_none() {
                return Some(network_property(policy));
            }
            match verify(host_config).await {
                Ok(slice_unit) => {
                    tracing::info!(
                        session = %session.session_id,
                        provider = %session.provider,
                        slice = %slice_unit,
                        "satisfying ipv4_only_v1 via verified host cgroup IPv6 firewall (omitting RestrictAddressFamilies so setuid sudo works)"
                    );
                    None
                }
                Err(error) => {
                    tracing::warn!(
                        session = %session.session_id,
                        provider = %session.provider,
                        %error,
                        "host cgroup IPv6 firewall verification failed; failing closed to unit RestrictAddressFamilies="
                    );
                    Some(network_property(policy))
                }
            }
        }
    }
}

async fn apply_worker_network_with<'a, F, Fut>(
    command: &mut Command,
    session: &StartSession,
    network: Option<RuntimeNetworkPolicy>,
    host_ipv4_only_egress: Option<&'a super::super::host_ipv4_only::HostIpv4OnlyEgressConfig>,
    verify: F,
) where
    F: FnOnce(&'a super::super::host_ipv4_only::HostIpv4OnlyEgressConfig) -> Fut,
    Fut: std::future::Future<Output = Result<String>>,
{
    if crate::machine_floor::required(&session.provider) {
        if crate::machine_floor::allows_host_cgroup_confinement(&session.provider) {
            if let Some(property) = resolve_worker_network_property_with(
                session,
                network.or(Some(RuntimeNetworkPolicy::Ipv4OnlyV1)),
                host_ipv4_only_egress,
                verify,
            )
            .await
            {
                command.arg(property);
            }
        } else {
            command.arg(crate::machine_floor::PROPERTY);
        }
        command.arg(crate::machine_floor::UNSET);
    } else if let Some(property) =
        resolve_worker_network_property_with(session, network, host_ipv4_only_egress, verify).await
    {
        command.arg(property);
    }
}

// A retained worker may not declare its provider until after Welcome.
fn scoped_worker_allowed(launch: &StartSession, pid: Option<u32>) -> bool {
    !crate::machine_floor::scoped(&launch.provider)
        || (launch
            .execution_binding
            .as_ref()
            .is_some_and(|b| !b.is_colocated())
            && crate::machine_floor::process::isolated(pid).is_ok())
}

impl Broker {
    pub(in crate::machine_broker) fn worker_network(
        &self,
        session: &StartSession,
        provider: Option<&ProviderLaunchContext>,
    ) -> Result<Option<RuntimeNetworkPolicy>> {
        ensure!(
            !crate::machine_floor::scoped(&session.provider)
                || session
                    .execution_binding
                    .as_ref()
                    .is_some_and(|b| !b.is_colocated()),
            "scoped egress requires split execution"
        );
        let network = provider.and_then(|p| p.network);
        if crate::machine_floor::required(&session.provider) {
            self.args
                .provider_store
                .require_custody(&session.provider)?;
            anyhow::ensure!(network.is_some(), "missing signed floor generation");
        }
        crate::machine_floor::p10_runtime::check_worker_launch(session, network.is_some())?;
        if network.is_some() && self.args.spawn_mode != SpawnMode::SystemdUser {
            anyhow::bail!("Provider network policy requires the systemd user spawn mode");
        }
        Ok(network)
    }

    pub(in crate::machine_broker) async fn apply_worker_network(
        &self,
        command: &mut Command,
        session: &StartSession,
        network: Option<RuntimeNetworkPolicy>,
    ) {
        apply_worker_network_with(
            command,
            session,
            network,
            self.args.host_ipv4_only_egress.as_ref(),
            super::super::host_ipv4_only::verify_host_cgroup_ipv4_only,
        )
        .await;
    }

    fn launch_allows_host_cgroup_confinement(launch: &StartSession) -> bool {
        colocated_launch(launch).is_some()
            && crate::machine_floor::allows_host_cgroup_confinement(&launch.provider)
    }

    fn peer_floor_confined(peer: &WorkerPeer, launch: &StartSession) -> bool {
        (peer.floor_confined && scoped_worker_allowed(launch, peer.peer_pid))
            || (peer.host_cgroup_confined && Self::launch_allows_host_cgroup_confinement(launch))
    }

    // Observe all peers before Welcome, including workers predating a restart.
    // A failed check still permits registration for local drain and cleanup.
    pub(in crate::machine_broker) async fn observe_worker_floor(
        &self,
        id: &str,
        connection: u64,
        pid: Option<u32>,
    ) {
        self.attach_worker_peer_pid(id, connection, pid);
        if !crate::machine_floor::configured() {
            return;
        }
        let unit = format!("{}.service", worker_unit_name(&self.args.socket, id));
        let provider = self
            .workers
            .lock()
            .get(id)
            .and_then(|p| p.snapshot.launch.as_ref().map(|l| l.provider.clone()));
        let provider =
            provider.or_else(|| self.sessions.lock().get(id).map(|s| s.provider.clone()));
        let scoped = provider
            .as_deref()
            .is_some_and(crate::machine_floor::scoped);
        let unit_verified = crate::machine_floor::process::verify_unit(&unit, pid, scoped)
            .await
            .is_ok();
        let host_cgroup_verified = if !unit_verified && !scoped {
            #[cfg(target_os = "linux")]
            {
                if let Some(cfg) = self.args.host_ipv4_only_egress.as_ref() {
                    crate::machine_floor::process::verify_unit_pid(&unit, pid)
                        .await
                        .is_ok()
                        && super::super::host_ipv4_only::verify_host_cgroup_ipv4_only(cfg)
                            .await
                            .is_ok()
                } else {
                    false
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        } else {
            false
        };
        let mut launch = {
            let mut workers = self.workers.lock();
            if let Some(peer) = workers
                .get_mut(id)
                .filter(|p| p.connection_id == connection)
            {
                if unit_verified {
                    peer.floor_confined = true;
                }
                if host_cgroup_verified {
                    peer.host_cgroup_confined = true;
                }
                peer.snapshot.launch.clone()
            } else {
                None
            }
        };
        if launch.is_none() {
            launch = self.sessions.lock().get(id).cloned();
        }
        let eligible_host_cgroup = host_cgroup_verified
            && launch
                .as_ref()
                .is_some_and(Self::launch_allows_host_cgroup_confinement);
        crate::machine_floor::p10_runtime::observe_worker_unit_confinement(
            id,
            &unit,
            launch.as_ref().map(|l| l.provider.as_str()),
            unit_verified,
            eligible_host_cgroup,
        );
    }

    pub(in crate::machine_broker) fn observe_worker_floor_after_launch(&self, id: &str) {
        if !crate::machine_floor::configured() {
            return;
        }
        let lease_key = crate::machine_floor::p10_runtime::worker_lease_key(id);
        if crate::machine_floor::p10_runtime::resident_leases().has_lease(&lease_key) {
            return;
        }
        let unit = format!("{}.service", worker_unit_name(&self.args.socket, id));
        let (provider, floor_confined, eligible_host_cgroup) = {
            let workers = self.workers.lock();
            let Some(peer) = workers.get(id) else {
                return;
            };
            let launch = peer.snapshot.launch.as_ref();
            (
                launch.map(|l| l.provider.clone()),
                peer.floor_confined
                    && launch.is_some_and(|l| scoped_worker_allowed(l, peer.peer_pid)),
                peer.host_cgroup_confined
                    && launch.is_some_and(Self::launch_allows_host_cgroup_confinement),
            )
        };
        crate::machine_floor::p10_runtime::observe_worker_unit_confinement(
            id,
            &unit,
            provider.as_deref(),
            floor_confined,
            eligible_host_cgroup,
        );
    }

    pub(in crate::machine_broker) fn floor_prompt_allowed(&self, peer: &WorkerPeer) -> bool {
        if let Some(launch) = peer.snapshot.launch.as_ref()
            && !crate::machine_floor::p10_runtime::worker_lease_allows_prompt(
                &launch.session_id,
                &launch.provider,
            )
        {
            return false;
        }
        if !crate::machine_floor::configured() {
            return true;
        }
        let Some(launch) = peer.snapshot.launch.as_ref() else {
            return false;
        };
        !crate::machine_floor::required(&launch.provider)
            || (Self::peer_floor_confined(peer, launch)
                && peer.floor_binding.as_ref().is_some_and(|(id, digest)| {
                    id == &launch.provider && digest == &launch.provider_generation_digest
                })
                && self
                    .args
                    .provider_store
                    .require_custody(&launch.provider)
                    .is_ok())
    }

    pub(in crate::machine_broker) fn verify_floor_snapshot(
        &self,
        snapshot: &WorkerSnapshot,
        connection: u64,
    ) -> Option<(String, String)> {
        let launch = snapshot.launch.as_ref()?;
        if !crate::machine_floor::required(&launch.provider) {
            return None;
        }
        {
            let workers = self.workers.lock();
            let peer = workers.get(&snapshot.session_id)?;
            if peer.connection_id != connection
                || !Self::peer_floor_confined(peer, launch)
                || peer.floor_binding.is_some()
            {
                return None;
            }
        }
        self.args
            .provider_store
            .verify_worker_contract(launch)
            .ok()?;
        Some((
            launch.provider.clone(),
            launch.provider_generation_digest.clone(),
        ))
    }

    pub(in crate::machine_broker) fn awaiting_launch(peer: &WorkerPeer) -> bool {
        crate::machine_floor::configured() && peer.snapshot.launch.is_none()
    }

    pub(in crate::machine_broker) fn floor_refusal(
        &self,
        worker: Option<&WorkerPeer>,
    ) -> Option<String> {
        worker
            .filter(|w| !Self::awaiting_launch(w) && !self.floor_prompt_allowed(w))
            .map(|_| "unhanded: machine floor refused".into())
    }
}

#[cfg(test)]
mod network_policy_tests {
    use super::*;

    #[test]
    fn ipv4_only_policy_excludes_ipv6_sockets() {
        let property = super::network_property(RuntimeNetworkPolicy::Ipv4OnlyV1);
        assert!(property.contains("AF_INET "));
        assert!(!property.contains("AF_INET6"));
    }

    #[tokio::test]
    async fn resolve_network_property_enforces_colocated_admission_and_verifier_result() {
        let policy = Some(RuntimeNetworkPolicy::Ipv4OnlyV1);
        let expected = Some(network_property(RuntimeNetworkPolicy::Ipv4OnlyV1));
        let host_cfg = super::super::super::host_ipv4_only::HostIpv4OnlyEgressConfig::new(
            std::path::PathBuf::from("/nonexistent/systemctl"),
        );

        let colocated = colocated_antigravity_session();
        assert!(
            colocated_launch(&colocated).is_some(),
            "test fixture must satisfy finalized colocated admission"
        );

        // 1. Without host opt-in -> always unit RestrictAddressFamilies=
        assert_eq!(
            resolve_worker_network_property_with(&colocated, policy, None, |_| async {
                panic!("verifier must not run without host opt-in")
            })
            .await,
            expected
        );

        // 2. With host opt-in + passing verifier -> omit RestrictAddressFamilies=
        assert_eq!(
            resolve_worker_network_property_with(&colocated, policy, Some(&host_cfg), |_| async {
                Ok("user-1000.slice".to_owned())
            })
            .await,
            None
        );

        // 3. With host opt-in + failing verifier -> fail closed to RestrictAddressFamilies=
        assert_eq!(
            resolve_worker_network_property_with(&colocated, policy, Some(&host_cfg), |_| async {
                anyhow::bail!("simulated BPF check failure")
            })
            .await,
            expected
        );

        // 4. Real verifier against nonexistent systemctl also fails closed
        assert_eq!(
            resolve_worker_network_property(&colocated, policy, Some(&host_cfg)).await,
            expected
        );

        // 5. Unbound session -> verifier must not run; always unit RestrictAddressFamilies=
        let mut unbound = colocated_antigravity_session();
        unbound.execution_binding = None;
        assert!(colocated_launch(&unbound).is_none());
        assert_eq!(
            resolve_worker_network_property_with(&unbound, policy, Some(&host_cfg), |_| async {
                panic!("verifier must not run for unbound session")
            })
            .await,
            expected
        );

        // 6. System session -> verifier must not run; always unit RestrictAddressFamilies=
        let mut system_session = colocated_antigravity_session();
        system_session.system = true;
        assert!(colocated_launch(&system_session).is_none());
        assert_eq!(
            resolve_worker_network_property_with(
                &system_session,
                policy,
                Some(&host_cfg),
                |_| async { panic!("verifier must not run for system session") }
            )
            .await,
            expected
        );
    }

    fn command_args(command: &Command) -> Vec<String> {
        command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[tokio::test]
    async fn apply_worker_network_under_machine_floor_respects_host_cgroup_eligibility() {
        let host_cfg = super::super::super::host_ipv4_only::HostIpv4OnlyEgressConfig::new(
            std::path::PathBuf::from("/nonexistent/systemctl"),
        );
        let colocated = colocated_antigravity_session();
        assert!(colocated_launch(&colocated).is_some());

        crate::machine_floor::TEST_ADMITTED_VENDOR
            .scope("antigravity", async {
                // a) colocated direct-native antigravity + passing host-cgroup verifier -> omits PROPERTY, includes UNSET
                for network in [Some(RuntimeNetworkPolicy::Ipv4OnlyV1), None] {
                    let mut cmd = Command::new("systemd-run");
                    apply_worker_network_with(
                        &mut cmd,
                        &colocated,
                        network,
                        Some(&host_cfg),
                        |_| async { Ok("user-1000.slice".to_owned()) },
                    )
                    .await;
                    assert_eq!(command_args(&cmd), vec![crate::machine_floor::UNSET]);
                }

                // b1) colocated direct-native antigravity + failing host-cgroup verifier -> fails closed with PROPERTY + UNSET
                let mut cmd = Command::new("systemd-run");
                apply_worker_network_with(
                    &mut cmd,
                    &colocated,
                    Some(RuntimeNetworkPolicy::Ipv4OnlyV1),
                    Some(&host_cfg),
                    |_| async { anyhow::bail!("simulated BPF check failure") },
                )
                .await;
                assert_eq!(
                    command_args(&cmd),
                    vec![crate::machine_floor::PROPERTY, crate::machine_floor::UNSET]
                );

                // b2) colocated direct-native antigravity + absent host-cgroup config -> fails closed with PROPERTY + UNSET
                let mut cmd = Command::new("systemd-run");
                apply_worker_network_with(
                    &mut cmd,
                    &colocated,
                    Some(RuntimeNetworkPolicy::Ipv4OnlyV1),
                    None,
                    |_| async { panic!("verifier must not run without host opt-in") },
                )
                .await;
                assert_eq!(
                    command_args(&cmd),
                    vec![crate::machine_floor::PROPERTY, crate::machine_floor::UNSET]
                );

                // c1) split-execution antigravity + passing host-cgroup verifier -> fails closed with PROPERTY + UNSET
                let mut split = colocated.clone();
                let split_binding = crate::execution_environment::fixture();
                split.cwd = split_binding.decode().unwrap().runtime.cwd;
                split.execution_binding = Some(split_binding);
                assert!(colocated_launch(&split).is_none());
                let mut cmd = Command::new("systemd-run");
                apply_worker_network_with(
                    &mut cmd,
                    &split,
                    Some(RuntimeNetworkPolicy::Ipv4OnlyV1),
                    Some(&host_cfg),
                    |_| async { panic!("verifier must not run for split-execution antigravity") },
                )
                .await;
                assert_eq!(
                    command_args(&cmd),
                    vec![crate::machine_floor::PROPERTY, crate::machine_floor::UNSET]
                );

                // c2) unbound (non-colocated) antigravity + passing host-cgroup verifier -> fails closed with PROPERTY + UNSET
                let mut unbound = colocated.clone();
                unbound.execution_binding = None;
                assert!(colocated_launch(&unbound).is_none());
                let mut cmd = Command::new("systemd-run");
                apply_worker_network_with(
                    &mut cmd,
                    &unbound,
                    Some(RuntimeNetworkPolicy::Ipv4OnlyV1),
                    Some(&host_cfg),
                    |_| async { panic!("verifier must not run for unbound antigravity") },
                )
                .await;
                assert_eq!(
                    command_args(&cmd),
                    vec![crate::machine_floor::PROPERTY, crate::machine_floor::UNSET]
                );

                // d) Anthropic (claude-code and matrix-pi-anthropic) even with host opt-in -> fails closed with PROPERTY + UNSET
                for provider in ["claude-code", "matrix-pi-anthropic"] {
                    let mut anthropic = colocated.clone();
                    anthropic.provider = provider.into();
                    let mut cmd = Command::new("systemd-run");
                    apply_worker_network_with(
                        &mut cmd,
                        &anthropic,
                        Some(RuntimeNetworkPolicy::Ipv4OnlyV1),
                        Some(&host_cfg),
                        |_| async { panic!("verifier must never run for {provider}") },
                    )
                    .await;
                    assert_eq!(
                        command_args(&cmd),
                        vec![crate::machine_floor::PROPERTY, crate::machine_floor::UNSET]
                    );
                }
            })
            .await;
    }

    #[tokio::test]
    async fn floor_prompt_and_snapshot_require_eligible_colocated_host_cgroup_confinement() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                dir.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        let broker = Broker::new(MachineBrokerArgs {
            socket: dir.path().join("broker.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "worker-gen-1".into(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::clone(&store),
            worktree_root: dir.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });

        let mut colocated = colocated_antigravity_session();
        store.install_floor_worker_fixture(&mut colocated);
        assert!(colocated_launch(&colocated).is_some());

        let mut split = colocated.clone();
        let split_binding = crate::execution_environment::fixture();
        split.cwd = split_binding.decode().unwrap().runtime.cwd;
        split.execution_binding = Some(split_binding);
        assert!(colocated_launch(&split).is_none());

        let mut claude = colocated.clone();
        claude.provider = "claude-code".into();
        claude.session_id = "sess-claude-cgroup".into();
        assert!(colocated_launch(&claude).is_none());

        let make_snapshot = |peer: &WorkerPeer, launch: &StartSession| {
            let mut snapshot = peer.snapshot.clone();
            snapshot.session_id = launch.session_id.clone();
            snapshot.launch = Some(launch.clone());
            snapshot.state = WorkerState::Running;
            snapshot
        };

        // a) colocated direct-native antigravity with host_cgroup_confined=true, floor_confined=false -> binds & allowed
        crate::machine_floor::TEST_ADMITTED_VENDOR
            .scope("antigravity", async {
                let (tx, _rx) = mpsc::unbounded_channel();
                let mut peer = super::super::super::account_unit::new_registered_peer(
                    &colocated.session_id,
                    "epoch-1",
                    "worker-gen-1",
                    None,
                    7,
                    tx,
                    false,
                    false,
                );
                peer.floor_confined = false;
                peer.host_cgroup_confined = true;
                let snapshot = make_snapshot(&peer, &colocated);
                broker
                    .workers
                    .lock()
                    .insert(colocated.session_id.clone(), peer);

                let binding = broker.verify_floor_snapshot(&snapshot, 7);
                assert_eq!(
                    binding,
                    Some((
                        colocated.provider.clone(),
                        colocated.provider_generation_digest.clone(),
                    )),
                    "colocated direct-native antigravity with host_cgroup_confined must bind"
                );
                {
                    let mut workers = broker.workers.lock();
                    let peer = workers.get_mut(&colocated.session_id).unwrap();
                    peer.snapshot = snapshot;
                    peer.floor_binding = binding;
                    crate::machine_floor::with_profile(||assert!(!broker.floor_prompt_allowed(peer)));
                    assert!(
                        broker.floor_prompt_allowed(peer),
                        "colocated direct-native antigravity with host_cgroup_confined must allow prompts"
                    );
                }

                // b1) split-execution antigravity with host_cgroup_confined=true, floor_confined=false -> refused
                let (tx, _rx) = mpsc::unbounded_channel();
                let mut split_peer = super::super::super::account_unit::new_registered_peer(
                    &split.session_id,
                    "epoch-1",
                    "worker-gen-1",
                    None,
                    8,
                    tx,
                    false,
                    false,
                );
                split_peer.floor_confined = false;
                split_peer.host_cgroup_confined = true;
                let split_snapshot = make_snapshot(&split_peer, &split);
                broker
                    .workers
                    .lock()
                    .insert(split.session_id.clone(), split_peer);

                assert!(
                    broker.verify_floor_snapshot(&split_snapshot, 8).is_none(),
                    "split-execution antigravity must NOT bind via host_cgroup_confined"
                );
                {
                    let mut workers = broker.workers.lock();
                    let peer = workers.get_mut(&split.session_id).unwrap();
                    peer.snapshot = split_snapshot;
                    crate::machine_floor::with_profile(|| {
                        peer.floor_confined=true;
                        peer.peer_pid=Some(std::process::id());
                        assert!(!Broker::peer_floor_confined(peer,&split));
                        peer.floor_confined=false;
                    });
                    peer.floor_binding = Some((
                        split.provider.clone(),
                        split.provider_generation_digest.clone(),
                    ));
                    assert!(
                        !broker.floor_prompt_allowed(peer),
                        "split-execution antigravity must NOT allow prompts via host_cgroup_confined"
                    );
                }
            })
            .await;

        // b2) claude-code with host_cgroup_confined=true, floor_confined=false -> refused
        crate::machine_floor::TEST_ADMITTED_VENDOR
            .scope("claude-code", async {
                let (tx, _rx) = mpsc::unbounded_channel();
                let mut claude_peer = super::super::super::account_unit::new_registered_peer(
                    &claude.session_id,
                    "epoch-1",
                    "worker-gen-1",
                    None,
                    9,
                    tx,
                    false,
                    false,
                );
                claude_peer.floor_confined = false;
                claude_peer.host_cgroup_confined = true;
                let claude_snapshot = make_snapshot(&claude_peer, &claude);
                broker
                    .workers
                    .lock()
                    .insert(claude.session_id.clone(), claude_peer);

                assert!(
                    broker.verify_floor_snapshot(&claude_snapshot, 9).is_none(),
                    "claude-code must NOT bind via host_cgroup_confined"
                );
                {
                    let mut workers = broker.workers.lock();
                    let peer = workers.get_mut(&claude.session_id).unwrap();
                    peer.snapshot = claude_snapshot;
                    peer.floor_binding = Some((
                        claude.provider.clone(),
                        claude.provider_generation_digest.clone(),
                    ));
                    assert!(
                        !broker.floor_prompt_allowed(peer),
                        "claude-code must NOT allow prompts via host_cgroup_confined"
                    );
                }
            })
            .await;
    }
}

#[cfg(test)]
#[test]
fn scoped_egress_wraps_entire_worker_and_refuses_colocated() {
    let mut session = colocated_antigravity_session();
    crate::machine_floor::with_profile(|| {
        assert!(
            validate_colocated_launch(&session, None)
                .unwrap_err()
                .to_string()
                .contains("colocated_admission_unavailable")
        );
        assert!(!scoped_worker_allowed(&session, Some(std::process::id())));
        for id in [
            "antigravity",
            "antigravity.google",
            "matrix-pi-gemini",
            "matrix-pi.google",
            "codex",
            "claude-code",
            "matrix-pi-anthropic",
            "matrix-pi-openai",
            "machine-browser",
        ] {
            session.provider = id.into();
            let mut cmd = Command::new("systemd-run");
            append_worker(&mut cmd, &session, Path::new("/matrix-acp-worker"));
            let args: Vec<_> = cmd
                .as_std()
                .get_args()
                .map(|a| a.to_str().unwrap())
                .collect();
            if matches!(
                id,
                "antigravity" | "antigravity.google" | "matrix-pi-gemini" | "matrix-pi.google"
            ) {
                assert_eq!(
                    args,
                    [
                        "/matrix-warp-enter",
                        "--proxy-socket",
                        "/proxy.sock",
                        "--",
                        "/matrix-acp-worker"
                    ]
                );
            } else {
                assert_eq!(args, ["/matrix-acp-worker"]);
            }
        }
    });
    // Without an egress_profile (Hawk/Falcon native), matrix-pi-gemini stays unwrapped.
    for id in ["matrix-pi-gemini", "matrix-pi.google"] {
        session.provider = id.into();
        let mut cmd = Command::new("systemd-run");
        append_worker(&mut cmd, &session, Path::new("/matrix-acp-worker"));
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_str().unwrap())
            .collect();
        assert_eq!(args, ["/matrix-acp-worker"]);
    }
}
