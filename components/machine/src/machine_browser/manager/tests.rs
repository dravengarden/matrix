//! Manager tests against synthetic instances: a real control socket served by
//! the test as a fake launcher, a fake cgroup directory, and a Plugin store in
//! a temporary state root. Nothing here reaches systemd.

use super::*;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

mod confirmation;
mod fake_units;
mod idle_and_navigation;
mod inventory;
mod legacy_keys;
mod memory_budget;
mod network;
mod reset_receipts;
mod retention;
mod room_and_deadline;

use fake_units::{FakeUnit, FakeUnits};

struct Fixture {
    _temp: tempfile::TempDir,
    manager: Arc<BrowserManager>,
    /// The synthetic systemd the manager lists, observes and stops units
    /// through; the fixture's unit is live and never confirms its exit.
    units: Arc<FakeUnits>,
    account: ProviderAccountId,
    /// The fake launcher's side of the control connection.
    launcher: tokio::net::UnixStream,
    cgroup: PathBuf,
    instance: Arc<Instance>,
}

pub(super) fn plan() -> MachineBrowserRuntimePlan {
    let contract: cowboy_plugin_sdk::MachineBrowserContract = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../plugins/machine-browser/contract.json"),
        )
        .unwrap(),
    )
    .unwrap();
    MachineBrowserRuntimePlan {
        plugin_id: "machine-browser".into(),
        plugin_version: contract.version.clone(),
        generation_digest: "sha256:aa".into(),
        command: "cowboy-browser-launcher".into(),
        runtime_root: PathBuf::from("/nonexistent/runtime"),
        launcher: PathBuf::from("/nonexistent/runtime/usr/libexec/cowboy-browser-launcher"),
        contract,
    }
}

async fn fixture() -> Fixture {
    fixture_on(None).await
}

/// The fixture on a Device whose configuration file reads `device_toml`.
async fn fixture_on(device_toml: Option<&str>) -> Fixture {
    fixture_with(device_toml, Duration::from_secs(600)).await
}

/// The fixture with its instance's runtime cap `runtime_left` from now.
async fn fixture_with(device_toml: Option<&str>, runtime_left: Duration) -> Fixture {
    fixture_network(device_toml, runtime_left, None).await
}

async fn fixture_network(
    device_toml: Option<&str>,
    runtime_left: Duration,
    network: Option<BrowserNetwork>,
) -> Fixture {
    fixture_headroom(device_toml, runtime_left, network, || Some(8 << 30)).await
}

async fn fixture_headroom(
    device_toml: Option<&str>,
    runtime_left: Duration,
    network: Option<BrowserNetwork>,
    headroom: fn() -> Option<u64>,
) -> Fixture {
    let device_config = device_toml.map(|text| {
        let report = crate::config::check_text(crate::config::Scope::Device, text, None);
        crate::config::Handle::new(report.config.expect("valid Device configuration"))
    });
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let store = MachinePluginStore::new(
        &state,
        crate::machine_protocol::Platform::Linux,
        "x86_64".into(),
    )
    .unwrap();
    let units = Arc::new(FakeUnits::default());
    units.set(
        "cowboy-browser-inst-1",
        FakeUnit::live("invocation").unstoppable(),
    );
    let manager = BrowserManager::build(
        &state,
        Arc::new(store),
        device_config,
        headroom,
        Box::leak(Box::new(Ledger::new())),
        Arc::clone(&units) as Arc<dyn UnitControl>,
    )
    .unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let revision = state_file::read_control(&manager.account_dir(&account).unwrap())
        .unwrap()
        .profile_revision;
    let runtime_dir = temp.path().join("run");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let listener =
        tokio::net::UnixListener::bind(runtime_dir.join(super::super::launcher::CONTROL_SOCKET))
            .unwrap();
    let (control, accepted) = tokio::join!(
        Control::connect(&runtime_dir, Duration::from_secs(5)),
        listener.accept()
    );
    let cgroup = temp.path().join("cgroup");
    std::fs::create_dir_all(cgroup.join("browser")).unwrap();
    std::fs::write(
        cgroup.join("browser/cgroup.events"),
        "populated 1\nfrozen 1\n",
    )
    .unwrap();
    let mut settings = Settings::from_config(None);
    settings.disk_low_watermark = 0;
    let instance = Arc::new(Instance::new(InstanceParts {
        account_id: account.clone(),
        instance_id: "inst-1".into(),
        incarnation: 7,
        deadline_ms: unix_ms() + i64::try_from(runtime_left.as_millis()).unwrap(),
        unit: "cowboy-browser-inst-1".into(),
        runtime_dir,
        cgroup_dir: cgroup.clone(),
        invocation_id: "invocation".into(),
        scale: 1,
        profile_revision: revision,
        plan: Arc::new(plan()),
        settings,
        report: ReadyReport::default(),
        control: control.unwrap(),
        phase: Phase::Detached,
        geometry: Geometry {
            width: 1280,
            height: 800,
        },
        last_snapshot: None,
        capacity: manager.capacity.try_reserve(1),
        network,
        policy_variant: None,
    }));
    *manager.slot(&account).instance.lock() = Some(Arc::clone(&instance));
    Fixture {
        _temp: temp,
        manager,
        units,
        account,
        launcher: accepted.unwrap().0,
        cgroup,
        instance,
    }
}

/// A manager with one running synthetic instance, for tests outside the
/// manager proving that what they exercise never reaches a browser.
pub(crate) struct RunningBrowser(Fixture);

impl RunningBrowser {
    pub(crate) async fn start() -> Self {
        Self(fixture().await)
    }

    pub(crate) fn attach(
        &self,
        events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    ) -> UplinkGuard {
        self.0.manager.attach(
            events,
            reqwest::Url::parse("https://controller.invalid/").unwrap(),
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        )
    }

    /// The instance still runs exactly as started: registered, detached,
    /// never stopped, and its launcher received no command.
    pub(crate) async fn assert_untouched(&mut self) {
        let fixture = &mut self.0;
        assert_eq!(fixture.instance.live.lock().phase, Phase::Detached);
        assert!(fixture.instance.live.lock().navigable());
        assert!(
            fixture
                .manager
                .slot(&fixture.account)
                .instance
                .lock()
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &fixture.instance))
        );
        assert!(fixture.units.terminations().is_empty());
        let mut reader = tokio::io::BufReader::new(&mut fixture.launcher);
        let mut line = String::new();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), reader.read_line(&mut line))
                .await
                .is_err(),
            "the launcher received {line:?}"
        );
    }
}

/// Read the Machine's next command, failing if the job ends first.
async fn read_command(
    launcher: &mut tokio::net::UnixStream,
    job: &mut tokio::task::JoinHandle<Result<()>>,
) -> serde_json::Value {
    let mut reader = tokio::io::BufReader::new(launcher);
    let mut line = String::new();
    tokio::select! {
        read = reader.read_line(&mut line) => {
            read.unwrap();
        }
        ended = job => panic!("snapshot job ended before its command: {ended:?}"),
    }
    serde_json::from_str(&line).unwrap()
}

#[tokio::test]
async fn rejected_lease_renewals_release_the_live_lock_first() {
    let fixture = fixture().await;
    let reference = fixture.instance.reference();
    let manager = Arc::clone(&fixture.manager);
    // No attachment, then a stale one: both answer instead of deadlocking.
    let answered = tokio::task::spawn_blocking(move || {
        let none = manager.lease("r1", &reference, "a1", unix_ms() + 10_000);
        manager.current(&reference).unwrap().live.lock().attachment = Some(Attachment {
            id: "a2".into(),
            lease_expires: Instant::now() + Duration::from_secs(30),
            stream: None,
        });
        let stale = manager.lease("r2", &reference, "a1", unix_ms() + 10_000);
        let renewed = manager.lease("r3", &reference, "a2", unix_ms() + 10_000);
        (none, stale, renewed)
    });
    let (none, stale, renewed) = tokio::time::timeout(Duration::from_secs(5), answered)
        .await
        .expect("lease rejection deadlocked")
        .unwrap();
    assert_eq!(none.unwrap().reason, Some(Reason::Superseded));
    assert_eq!(stale.unwrap().reason, Some(Reason::Superseded));
    assert!(renewed.is_none());
}

#[tokio::test]
async fn a_refused_copy_removes_its_staging_and_releases_the_budget() {
    let mut fixture = fixture().await;
    let mut job = {
        let manager = Arc::clone(&fixture.manager);
        let instance = Arc::clone(&fixture.instance);
        tokio::spawn(async move { manager.snapshot_job(&instance).await })
    };
    let command = read_command(&mut fixture.launcher, &mut job).await;
    assert_eq!(command["command"], "snapshot");
    let generation = command["generation"].as_u64().unwrap();
    let staging = state_file::staging_root(&fixture.manager.account_dir(&fixture.account).unwrap())
        .join(state_file::generation_name(generation));
    assert!(staging.is_dir());
    assert_eq!(
        std::fs::read_to_string(fixture.cgroup.join("browser/cgroup.freeze")).unwrap(),
        "1"
    );
    let reply = format!(
        "{{\"id\":{},\"ok\":false,\"error\":\"copy failed\",\"kind\":\"internal\"}}\n",
        command["id"]
    );
    fixture.launcher.write_all(reply.as_bytes()).await.unwrap();
    assert!(job.await.unwrap().is_err());
    // Thawed, removed, released; nothing left for a stop to clean.
    assert_eq!(
        std::fs::read_to_string(fixture.cgroup.join("browser/cgroup.freeze")).unwrap(),
        "0"
    );
    assert!(!staging.exists());
    assert_eq!(fixture.manager.staging.reserved_bytes(), 0);
    assert!(fixture.instance.abandoned.lock().is_none());
    assert!(!fixture.instance.copy_running());
}

#[tokio::test]
async fn a_cancelled_copy_keeps_its_staging_reserved_until_confirmed_exit() {
    let mut fixture = fixture().await;
    let mut job = {
        let manager = Arc::clone(&fixture.manager);
        let instance = Arc::clone(&fixture.instance);
        tokio::spawn(async move { manager.snapshot_job(&instance).await })
    };
    // The launcher never answers: the copier may still be writing.
    let command = read_command(&mut fixture.launcher, &mut job).await;
    let generation = command["generation"].as_u64().unwrap();
    let account_dir = fixture.manager.account_dir(&fixture.account).unwrap();
    let staging =
        state_file::staging_root(&account_dir).join(state_file::generation_name(generation));
    assert!(fixture.instance.copy_running());
    // Supervision is not blocked by the copy and a stop cancels it at once.
    fixture.instance.cancel_copy();
    assert!(fixture.instance.copy_released().await);
    assert!(job.await.unwrap().is_err());
    assert!(staging.is_dir());
    assert!(fixture.manager.staging.reserved_bytes() > 0);
    assert_eq!(
        fixture
            .instance
            .abandoned
            .lock()
            .as_ref()
            .map(|(generation, _)| *generation),
        Some(generation)
    );
    // Another snapshot of the account is refused while the staging is held.
    assert!(
        fixture
            .manager
            .admit_staging(
                &fixture.account,
                &account_dir,
                generation + 1,
                &fixture.instance.settings
            )
            .is_err()
    );
    // Confirmed exit: the staging is removed, then budget and slot released.
    assert_eq!(fixture.manager.capacity.used(), 1);
    fixture.manager.finish_stopped(&fixture.instance);
    assert!(!staging.exists());
    assert_eq!(fixture.manager.staging.reserved_bytes(), 0);
    assert_eq!(fixture.manager.capacity.used(), 0);
    assert!(
        fixture
            .manager
            .slot(&fixture.account)
            .instance
            .lock()
            .is_none()
    );
}

#[tokio::test]
async fn an_unconfirmed_unit_blocks_its_account_fence() {
    let fixture = fixture().await;
    assert!(!fixture.manager.fence_blocked(&fixture.account));
    fixture.manager.unconfirmed.lock().insert(
        1,
        Unconfirmed::unit("cowboy-browser-inst-1", Some(&fixture.account)),
    );
    assert!(fixture.manager.fence_blocked(&fixture.account));
    let other: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    assert!(!fixture.manager.fence_blocked(&other));
    // An unrecorded unit may belong to any account.
    fixture
        .manager
        .unconfirmed
        .lock()
        .insert(2, Unconfirmed::unit("cowboy-browser-x", None));
    assert!(fixture.manager.fence_blocked(&other));
}

#[test]
fn completing_a_fence_deletes_the_profile_and_lifts_the_writer_version() {
    for kind in [OperationKind::Reset, OperationKind::Revoke] {
        let temp = tempfile::tempdir().unwrap();
        let account = temp.path();
        let mut record = ControlRecord {
            browser_version: Some("144.0.1.1".into()),
            generation_digest: Some("sha256:bb".into()),
            current_generation: Some(3),
            current_generation_at_ms: Some(1),
            pending: Some(PendingOperation {
                kind,
                operation_id: "op".into(),
                next_profile_revision: 5,
                started_at_ms: 1,
            }),
            ..ControlRecord::default()
        };
        std::fs::create_dir_all(state_file::snapshots_root(account).join("gen-3")).unwrap();
        complete_fenced(account, &mut record).unwrap();
        assert!(!state_file::browser_root(account).exists());
        let stored = state_file::read_control(account).unwrap();
        assert_eq!(stored.profile_revision, 5);
        assert_eq!(stored.browser_version, None);
        assert_eq!(stored.generation_digest, None);
        assert!(stored.pending.is_none());
        // An older runtime opens the reset profile instead of refusing it.
        assert_eq!(
            compare_versions(stored.browser_version.as_deref(), "143.0.7499.40"),
            VersionOrder::Unrecorded
        );
    }
}

#[tokio::test]
async fn a_retired_sign_in_open_is_refused_and_touches_no_instance() {
    let fixture = fixture().await;
    let viewport = Viewport {
        width: 1280,
        height: 800,
        scale: 1,
    };
    let sign_in = || Purpose::SignIn {
        login_request_id: "login-1".into(),
    };
    // Against the account's running tab: refused, the tab is unchanged.
    let refused = fixture
        .manager
        .open(
            "o1",
            fixture.account.clone(),
            "inst-1".into(),
            sign_in(),
            viewport,
            (None, PolicyVariant::Default),
        )
        .await;
    assert_eq!(refused.state, State::Hibernated);
    assert_eq!(refused.reason, Some(Reason::NotAvailable));
    assert_eq!(fixture.instance.live.lock().phase, Phase::Detached);
    assert!(
        fixture
            .manager
            .slot(&fixture.account)
            .instance
            .lock()
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &fixture.instance))
    );
    assert!(fixture.units.terminations().is_empty());
    // With no instance: refused before any admission or start.
    let other: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let refused = fixture
        .manager
        .open(
            "o2",
            other.clone(),
            "inst-2".into(),
            sign_in(),
            viewport,
            (None, PolicyVariant::Default),
        )
        .await;
    assert_eq!(refused.reason, Some(Reason::NotAvailable));
    assert!(fixture.manager.slot(&other).instance.lock().is_none());
    assert!(fixture.manager.capacity.try_reserve(4).is_some());
}

#[tokio::test]
async fn an_uninstall_drain_holds_opens_and_refuses_unconfirmed_exits() {
    let fixture = fixture().await;
    // The fixture's instance is not a real unit; forget it for this test.
    *fixture.manager.slot(&fixture.account).instance.lock() = None;
    let draining = || fixture.manager.starts.counts().0;
    let hold = fixture.manager.drain_instances(&|| Ok(())).await.unwrap();
    assert_eq!(draining(), 1);
    assert!(fixture.manager.starts.enter().is_none());
    drop(hold);
    assert_eq!(draining(), 0);
    fixture
        .manager
        .unconfirmed
        .lock()
        .insert(1, Unconfirmed::unit("cowboy-browser-x", None));
    assert!(fixture.manager.drain_instances(&|| Ok(())).await.is_err());
    assert_eq!(draining(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_s_lifecycle_commands_run_in_arrival_order() {
    let fixture = fixture().await;
    *fixture.manager.slot(&fixture.account).instance.lock() = None;
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    let _uplink = fixture.manager.attach(
        events,
        reqwest::Url::parse("https://controller.invalid/").unwrap(),
        crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
    );
    for index in 0..24 {
        let command = if index % 3 == 0 {
            Command::Query {
                account_id: fixture.account.clone(),
            }
        } else {
            Command::Revoke {
                account_id: fixture.account.clone(),
                operation_id: format!("op-{index}"),
            }
        };
        fixture.manager.dispatch(
            format!("r{index:02}"),
            command,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        );
    }
    let mut order = Vec::new();
    while order.len() < 24 {
        let event = tokio::time::timeout(Duration::from_secs(10), received.recv())
            .await
            .unwrap()
            .unwrap();
        if let MachineEvent::Browser {
            browser: Event::State(state),
        } = event
            && let Some(request) = state.request_id
        {
            order.push(request);
        }
    }
    let expected: Vec<String> = (0..24).map(|index| format!("r{index:02}")).collect();
    assert_eq!(order, expected);
    let record =
        state_file::read_control(&fixture.manager.account_dir(&fixture.account).unwrap()).unwrap();
    assert_eq!(record.last_operation.unwrap().operation_id, "op-23");
}

#[tokio::test]
async fn an_open_never_reuses_a_unit_with_another_network_policy() {
    let fixture = fixture().await;
    let viewport = Viewport {
        width: 1280,
        height: 800,
        scale: 1,
    };
    // The record persists the policy the unit was started with; earlier
    // records without one read as unrestricted.
    let record = fixture.instance.record(&fixture.manager.boot_id);
    assert_eq!(record.network, None);
    let mut value = serde_json::to_value(&record).unwrap();
    assert!(value.get("network").is_none());
    value["network"] = serde_json::json!("ipv4_only_v1");
    let restricted: state_file::InstanceRecord = serde_json::from_value(value).unwrap();
    assert_eq!(restricted.network, Some(BrowserNetwork::Ipv4OnlyV1));
    // The same policy reuses the running unit.
    let reused = fixture
        .manager
        .open(
            "o1",
            fixture.account.clone(),
            "inst-1".into(),
            Purpose::Tab,
            viewport,
            (None, PolicyVariant::Default),
        )
        .await;
    assert_eq!(reused.instance.incarnation, fixture.instance.incarnation);
    assert!(fixture.units.terminations().is_empty());
    // An IPv4-only open replaces the unrestricted unit. The fake launcher
    // hangs up rather than leaving the stop request to its 20-second timeout.
    drop(fixture.launcher);
    fixture.units.make_stoppable("cowboy-browser-inst-1");
    let replaced = fixture
        .manager
        .open(
            "o2",
            fixture.account.clone(),
            "inst-1".into(),
            Purpose::Tab,
            viewport,
            (Some(BrowserNetwork::Ipv4OnlyV1), PolicyVariant::Default),
        )
        .await;
    assert_eq!(replaced.state, State::Hibernated);
    assert!(replaced.unsaved_state_lost);
    assert_eq!(replaced.reason, Some(Reason::Failed));
    assert!(!fixture.units.terminations().is_empty());
    assert!(
        !fixture
            .manager
            .slot(&fixture.account)
            .instance
            .lock()
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &fixture.instance))
    );
}

#[tokio::test]
async fn an_ipv4_only_device_runs_every_unit_ipv4_only_and_reports_it() {
    let fixture = fixture_on(Some("schema = 1\n[browser]\nipv4_only = true\n")).await;
    assert_eq!(
        fixture.manager.enforced_network,
        Some(BrowserNetwork::Ipv4OnlyV1)
    );
    let viewport = Viewport {
        width: 1280,
        height: 800,
        scale: 1,
    };
    // A surviving unit is adopted only with the enforced policy.
    assert!(fixture.manager.complies(Some(BrowserNetwork::Ipv4OnlyV1)));
    assert!(!fixture.manager.complies(None));
    // The fixture's unit is unrestricted: whatever an open names (here
    // nothing, as for a standalone), it is replaced, never reused. The
    // fake launcher hangs up rather than leaving its stop to time out.
    drop(fixture.launcher);
    fixture.units.make_stoppable("cowboy-browser-inst-1");
    let replaced = fixture
        .manager
        .open(
            "o1",
            fixture.account.clone(),
            "inst-1".into(),
            Purpose::Tab,
            viewport,
            (None, PolicyVariant::Default),
        )
        .await;
    assert_eq!(replaced.state, State::Hibernated);
    assert!(!fixture.units.terminations().is_empty());
    // A Device without the setting enforces (and reports) nothing.
    let plain = fixture_on(None).await;
    assert_eq!(plain.manager.enforced_network, None);
    assert!(plain.manager.complies(None));
}

#[tokio::test]
async fn an_ipv4_only_device_trusts_a_survivors_policy_only_for_its_recorded_invocation() {
    // Only a known, equal invocation identifies the recorded start.
    assert!(reconcile::invocation_identified("inv-1", "inv-1"));
    assert!(!reconcile::invocation_identified("inv-1", ""));
    assert!(!reconcile::invocation_identified("", ""));
    assert!(!reconcile::invocation_identified("inv-1", "inv-2"));
    let enforcing = fixture_on(Some("schema = 1\n[browser]\nipv4_only = true\n")).await;
    let ipv4 = Some(BrowserNetwork::Ipv4OnlyV1);
    assert!(enforcing.manager.survivor_serves(ipv4, true));
    // A record naming the policy proves nothing for an unidentified unit:
    // it is stopped (with its snapshot) instead of registered.
    assert!(!enforcing.manager.survivor_serves(ipv4, false));
    assert!(!enforcing.manager.survivor_serves(None, true));
    assert!(!enforcing.manager.survivor_serves(None, false));
    // A Device without the setting adopts as before.
    let plain = fixture_on(None).await;
    assert!(plain.manager.survivor_serves(None, false));
    assert!(plain.manager.survivor_serves(ipv4, true));
}

#[tokio::test]
async fn a_capability_change_during_the_hello_reaches_the_controller() {
    let fixture = fixture().await;
    let attach = |events| {
        fixture.manager.attach(
            events,
            reqwest::Url::parse("https://controller.invalid/").unwrap(),
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        )
    };
    // The hello carried exactly the current capability: nothing to repeat.
    let current = fixture.manager.hello_capability();
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    let uplink = attach(events);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !std::iter::from_fn(|| received.try_recv().ok()).any(|event| matches!(
            event,
            MachineEvent::Browser {
                browser: Event::Capability(_) | Event::CapabilityLost
            }
        ))
    );
    drop(uplink);
    // The host changed between the hello and the watcher's first sample.
    let stale = match &current {
        Some(_) => None,
        None => Some(Capability {
            guarded_policy: None,
            plugin_id: "machine-browser".into(),
            plugin_version: "0.0.0".into(),
            generation_digest: "sha256:00".into(),
            available: true,
            reason: None,
            max_instances: 1,
            supports_ipv4_only: None,
            network: None,
        }),
    };
    *fixture.manager.hello_capability.lock() = Some(stale);
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    let _uplink = attach(events);
    let event = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(MachineEvent::Browser {
                browser: browser @ (Event::Capability(_) | Event::CapabilityLost),
            }) = received.recv().await
            {
                return browser;
            }
        }
    })
    .await
    .expect("the changed capability was not published");
    match current {
        Some(capability) => assert_eq!(event, Event::Capability(capability)),
        None => assert_eq!(event, Event::CapabilityLost),
    }
}

pub(super) async fn check_memory_reclaim(worker: bool) {
    let mut fixture =
        fixture_headroom(None, Duration::from_secs(600), None, || Some(2 << 30)).await;
    fixture.units.make_stoppable("cowboy-browser-inst-1");
    room_and_deadline::idle_for_a_minute(&fixture);
    let manager = &fixture.manager;
    let spare = manager.capacity.try_reserve(2).unwrap();
    let slot = fixture.instance.capacity.lock().take().unwrap();
    *fixture.instance.capacity.lock() = Some(slot.with_memory(manager.ledger.force(1536 << 20)));
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let min = if worker { 512 << 20 } else { 768 << 20 };
    let admission = manager.reserve_memory(
        (!worker).then_some(&account),
        (min, min),
        FLOOR_BYTES,
        Instant::now() + Duration::from_secs(5),
        || false,
    );
    let (result, ()) = tokio::join!(
        admission,
        room_and_deadline::answer_graceful_stop(&mut fixture.launcher)
    );
    assert!(matches!(result, Admission::Reserved { waited: true, .. }));
    assert_eq!(manager.ledger.reserved_bytes(), min);
    assert_eq!(manager.capacity.used(), 1);
    drop((spare, result));
    assert_eq!(manager.ledger.reserved_bytes(), 0);
}
