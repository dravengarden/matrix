//! How often a Controller may start the Claude usage collector or spend a
//! reset, across restarts (specs/changes/chg-zvd8v2-actor-abi-v1, req-ev1a11).
//!
//! The production poller and reset timer run against a fake Machine. A restart
//! is a new process state over a copy of the usage files, as a killed process
//! leaves them. Time passes by ageing the times in those files.
use super::usage::signed_in_as;
use super::*;
use crate::account_controls::AccountState;
use crate::machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent};
use crate::provider_account::ProviderAccountId;
use crate::usage::UsageService;
use provider_accounts::usage::{read_one, refresh_one, reset::schedule, run};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod reset_timer;
mod several;

const MINUTE: i64 = 60_000;
const MACHINE: &str = "ovh";
/// Longer than anything here takes on a busy host.
const BUSY: Duration = Duration::from_secs(60);
const FILES: [&str; 2] = ["usage-rate-limits.json", "usage-named.json"];

fn usage_service(state: &AccountsState, directory: &Path) -> UsageService {
    UsageService::with_plugin_catalog(
        state.store.clone(),
        Some(directory.join("usage-snapshot.json")),
        Arc::clone(&state.plugin_catalog),
        Arc::clone(&state.machine_control),
    )
    .with_config(state.service_config.clone())
}

/// The next process: nothing in memory carries over except what a restart
/// reads back or reconnects to.
fn process(state: &AccountsState, directory: &Path) -> Arc<AccountsState> {
    Arc::new(AccountsState {
        service_id: state.service_id.clone(),
        service_config_path: state.service_config_path.clone(),
        service_config: state.service_config.clone(),
        hub: state.hub.clone(),
        store: state.store.clone(),
        supervisor: Arc::clone(&state.supervisor),
        shutdown: state.shutdown.clone(),
        runtime_router: Arc::clone(&state.runtime_router),
        machine_control: Arc::clone(&state.machine_control),
        browsers: provider_accounts::browser::coordinator::Coordinator::default(),
        account_controls: Arc::default(),
        plugin_catalog: Arc::clone(&state.plugin_catalog),
        provider_catalog: Arc::clone(&state.provider_catalog),
        provider_auth: Arc::clone(&state.provider_auth),
        provider_auth_sync: Arc::new(provider_auth_sync::Coordinator::default()),
        provider_auth_executors: Arc::new(parking_lot::Mutex::new(HashMap::new())),
        plugin_lifecycle_fences: PluginLifecycleFences::default(),
        usage: usage_service(state, directory),
        public_origins: Arc::clone(&state.public_origins),
        product_auth_enabled: state.product_auth_enabled,
        device_access: Arc::clone(&state.device_access),
        product_authentication: Arc::clone(&state.product_authentication),
    })
}

/// Move every recorded time into the past.
fn age(value: &mut Value, by_ms: i64) {
    match value {
        Value::Number(number) => {
            if let Some(at) = number.as_i64().filter(|at| *at > 1_000_000_000_000) {
                *value = json!(at - by_ms);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| age(item, by_ms)),
        Value::Object(fields) => fields.values_mut().for_each(|item| age(item, by_ms)),
        _ => {}
    }
}

/// The fake Machine's side of the usage commands.
#[derive(Default)]
struct Requests {
    collections: usize,
    collected_at_ms: i64,
    resets: usize,
    /// The request ID of each reset, as the Provider sees it.
    reset_ids: Vec<String>,
    /// When each collection and each reset (`true`) was asked for.
    starts: Vec<(i64, bool)>,
    silent: bool,
    /// The account has no reset to spend.
    no_grants: bool,
    /// The Machine refuses a reset, before or after its collector has started.
    refuses: Option<bool>,
}

struct Scene {
    root: tempfile::TempDir,
    state: Arc<AccountsState>,
    account: ProviderAccountId,
    /// With [`Self::account`].
    accounts: Vec<ProviderAccountId>,
    requests: Arc<parking_lot::Mutex<Requests>>,
    restarts: usize,
}

impl Scene {
    async fn new() -> Self {
        Self::with_accounts(&["usage"]).await
    }

    async fn with_accounts(names: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        // A file, as in production. A Store in memory is gone when a killed task
        // takes its one connection along.
        let url = format!(
            "sqlite://{}?mode=rwc",
            root.path().join("m.sqlite3").display()
        );
        let pins = ["claude-code=ovh".into()];
        let (state, store) = provider_accounts::browser::navigate_tests::restricted_state_on(
            &url,
            root.path(),
            &pins,
        )
        .await;
        store
            .execute_for_test(
                "INSERT INTO users(id, username, password_algo, password_hash) \
                 VALUES ('owner', 'owner', 'fixture', 'unused')",
            )
            .await
            .unwrap();
        let accounts = signed_in_as(&state, names).await;
        let requests = Arc::new(parking_lot::Mutex::new(Requests::default()));
        let (tx, mut commands) = tokio::sync::mpsc::unbounded_channel();
        let connection = state.machine_control.install(
            MACHINE.into(),
            "epoch".into(),
            false,
            MACHINE_PROTOCOL_VERSION,
            tx,
        );
        let (control, seen) = (Arc::clone(&state.machine_control), Arc::clone(&requests));
        tokio::spawn(async move {
            while let Some(command) = commands.recv().await {
                let mut seen = seen.lock();
                let mut refused = None;
                let (request_id, payload) = match command {
                    MachineCommand::CollectNativeUsage { request_id, .. } => {
                        seen.collections += 1;
                        seen.starts.push((now_ms(), false));
                        seen.collected_at_ms = now_ms();
                        let status = if seen.no_grants { "used" } else { "available" };
                        let credits = json!({"credits":[{"id":"grant:1","status":status}]});
                        let limits = json!({"rateLimitResetCredits": credits});
                        (
                            request_id,
                            json!({"status":"available","rate_limits":limits}),
                        )
                    }
                    MachineCommand::ConsumeNativeReset {
                        request_id,
                        request,
                        ..
                    } => {
                        seen.resets += 1;
                        seen.starts.push((now_ms(), true));
                        seen.reset_ids.push(request.idempotency_key);
                        refused = seen.refuses;
                        (request_id, json!({"outcome":"reset","credit_id":"grant:1"}))
                    }
                    _ => continue,
                };
                if seen.silent {
                    continue;
                }
                control.record_remote(
                    &connection,
                    MachineEvent::PluginHostResponse {
                        request_id,
                        accepted: refused.is_none(),
                        started: refused.unwrap_or(true),
                        payload: refused.is_none().then_some(payload),
                        busy: None,
                        detail: None,
                    },
                );
            }
        });
        let mut scene = Self {
            state: process(&state, root.path()),
            root,
            account: accounts[0].clone(),
            accounts,
            requests,
            restarts: 0,
        };
        // An absent ledger waits out one interval; let it pass.
        scene.poll().await;
        assert_eq!(scene.collections(), 0, "no ledger means no collection yet");
        scene.restart(5 * MINUTE);
        scene
    }

    fn collections(&self) -> usize {
        self.requests.lock().collections
    }

    fn directory(&self, restart: usize) -> PathBuf {
        match restart {
            0 => self.root.path().to_path_buf(),
            n => self.root.path().join(format!("process-{n}")),
        }
    }

    /// Kill the Controller and start the next one `after_ms` later.
    fn restart(&mut self, after_ms: i64) {
        let from = self.directory(self.restarts);
        self.restarts += 1;
        let to = self.directory(self.restarts);
        std::fs::create_dir(&to).unwrap();
        for name in FILES {
            let Ok(text) = std::fs::read(from.join(name)) else {
                continue;
            };
            let mut value: Value = serde_json::from_slice(&text).unwrap();
            age(&mut value, after_ms);
            std::fs::write(to.join(name), serde_json::to_vec(&value).unwrap()).unwrap();
        }
        self.state = process(&self.state, &to);
    }

    /// The periodic poller's first pass, with people pressing Refresh.
    async fn poll(&self) {
        let before = self.requests.lock().starts.len();
        let poller = tokio::spawn(run(Arc::clone(&self.state)));
        // Only a silent Machine keeps a refresh waiting.
        let limit = match self.requests.lock().silent {
            true => Duration::from_millis(500),
            false => BUSY,
        };
        for _ in 0..3 {
            let refresh = refresh_one(&self.state, "owner", &self.account);
            let _ = tokio::time::timeout(limit, refresh).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.settled(before).await;
        poller.abort();
    }

    /// Whether a silent Machine got a request since `before`.
    fn unanswered(&self, before: usize) -> bool {
        let seen = self.requests.lock();
        seen.silent && seen.starts.len() > before
    }

    /// Until no collection and no reset is under way, or a silent Machine has
    /// the request. What is still under way when the Controller is killed would
    /// otherwise go on in the next process, on a host that is slow enough.
    async fn settled(&self, before: usize) {
        let under_way = async {
            for account in &self.accounts {
                let slot = self.state.usage.native.entry("owner", account.as_str());
                while slot.collection.try_lock().is_err() && !self.unanswered(before) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        };
        tokio::time::timeout(BUSY, under_way).await.unwrap();
    }

    /// What a start does before the timer. Nothing was restored.
    async fn checked_for_a_restore(&self) {
        let store = self.state.store.as_ref().unwrap();
        let main = crate::file_origin::DataFile::Main;
        store.origins().suppose(main, None);
        assert!(
            store
                .withdraw_resets_after_restore(now_ms())
                .await
                .is_empty()
        );
        assert!(store.reset_timers_may_run());
    }

    /// Store `state` for the account, as a refusal or a person would.
    async fn hold(&self, state: AccountState) {
        let change = crate::store::account_controls::StateChange {
            account_id: self.account.as_str(),
            owner_user_id: "owner",
            provider_id: "claude-code",
            state,
            reason: "fixture",
            until_ms: None,
            expected_revision: None,
            fence: None,
            now_ms: now_ms(),
        };
        let store = self.state.store.as_ref().unwrap();
        store.set_account_state(&change).await.unwrap().unwrap();
    }

    async fn sql(&self, sql: &str) {
        let store = self.state.store.as_ref().unwrap();
        store.execute_for_test(sql).await.unwrap();
    }

    async fn read(&self) -> Value {
        read_one(&self.state, "owner", &self.account).await.unwrap()
    }

    /// The five minutes until the next collection is due, and its poll.
    async fn next_poll(&mut self) -> usize {
        self.restart(5 * MINUTE);
        self.poll().await;
        self.collections()
    }

    /// A reset that is due now.
    async fn schedule_reset(&self) {
        let auth = account_caller_cases()
            .into_iter()
            .find_map(|(auth, person)| person.then_some(auth));
        let routes = accounts_routes().with_state(self.state.clone());
        let client = AccountTestClient::new(routes, auth.unwrap()).await;
        let path = format!("{ROOT}/{}/usage/reset/schedule", self.account.as_str());
        let body = json!({"confirm":"confirm","fire_at_ms":now_ms() + 10 * MINUTE});
        allowed::ok(&client, "PUT", &path, body).await;
        self.reset_due_since(1).await;
    }

    async fn reset_due_since(&self, ms: i64) {
        let store = self.state.store.as_ref().unwrap();
        let row = store.account_reset_schedule("owner", self.account.as_str());
        let row = row.await.unwrap().unwrap();
        let (key, authority) = (&row.idempotency_key, &row.authority);
        let account = self.account.as_str();
        store
            .upsert_account_reset_schedule("owner", account, now_ms() - ms, key, authority)
            .await
            .unwrap();
    }

    /// The reset timer's first look, until every due schedule was put off,
    /// withdrawn, or claimed and dispatched.
    async fn look_for_resets(&self) {
        let before = self.requests.lock().starts.len();
        let timer = tokio::spawn(schedule::run(Arc::clone(&self.state)));
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        let store = self.state.store.as_ref().unwrap();
        let looked = async {
            let due = async || store.due_account_reset_schedules(now_ms(), 100).await;
            while !due().await.unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(BUSY, looked).await.unwrap();
        self.settled(before).await;
        timer.abort();
    }
}

/// Restarting every minute collects no more often than never restarting: one
/// collection per account interval.
#[tokio::test]
async fn restarts_and_refreshes_do_not_collect_claude_usage_more_often() {
    let mut scene = Scene::new().await;
    for minute in 0..20 {
        scene.poll().await;
        assert_eq!(scene.collections(), minute / 5 + 1, "minute {minute}");
        scene.restart(MINUTE);
    }
}

/// A Controller killed while a collection runs does not repeat it early.
#[tokio::test]
async fn a_collection_cut_off_by_a_restart_is_not_repeated_early() {
    let mut scene = Scene::new().await;
    scene.requests.lock().silent = true;
    scene.poll().await;
    assert_eq!(scene.collections(), 1);
    scene.requests.lock().silent = false;
    for _ in 0..4 {
        scene.restart(MINUTE);
        scene.poll().await;
        assert_eq!(scene.collections(), 1);
    }
    scene.restart(MINUTE);
    scene.poll().await;
    assert_eq!(scene.collections(), 2);
}

/// A scheduled reset is claimed before it is sent, so one whose outcome a
/// restart lost is never sent again.
#[tokio::test]
async fn a_scheduled_claude_reset_is_sent_once_across_restarts() {
    let mut scene = Scene::new().await;
    scene.poll().await;
    // Past the Provider window, with an observation still fresh enough.
    scene.restart(4 * MINUTE);

    let (auth, _) = account_caller_cases()
        .into_iter()
        .find(|(_, person)| *person)
        .unwrap();
    let client = AccountTestClient::new(accounts_routes().with_state(scene.state.clone()), auth);
    let path = format!("{ROOT}/{}/usage/reset/schedule", scene.account.as_str());
    let fire = now_ms() + 10 * MINUTE;
    allowed::ok(
        &client.await,
        "PUT",
        &path,
        json!({"confirm":"confirm","fire_at_ms":fire}),
    )
    .await;
    scene.look_for_resets().await;
    assert_eq!(scene.requests.lock().resets, 0, "not due yet");
    let store = scene.state.store.clone().unwrap();
    let row = store
        .account_reset_schedule("owner", scene.account.as_str())
        .await
        .unwrap()
        .unwrap();
    let due = now_ms() - 1;
    store
        .upsert_account_reset_schedule(
            "owner",
            scene.account.as_str(),
            due,
            &row.idempotency_key,
            &row.authority,
        )
        .await
        .unwrap();

    scene.requests.lock().silent = true;
    scene.look_for_resets().await;
    assert_eq!(scene.requests.lock().resets, 1);
    scene.requests.lock().silent = false;
    for _ in 0..3 {
        scene.restart(10 * MINUTE);
        scene.look_for_resets().await;
        scene.poll().await;
        assert_eq!(scene.requests.lock().resets, 1);
    }
}

/// A main Store restored from a backup taken before the reset was sent has the
/// schedule again. Without the withdrawal at the start, the timer sends it a
/// second time within an hour, under the same request ID, unless the account is
/// held. See "Scheduled resets after a restore" in chg-n24pzc-hub-sunset.
#[tokio::test]
async fn a_restored_main_store_does_not_repeat_a_spent_claude_reset() {
    let mut scene = Scene::new().await;
    scene.poll().await;
    scene.restart(4 * MINUTE);
    let auth = account_caller_cases()
        .into_iter()
        .find_map(|(auth, person)| person.then_some(auth));
    let routes = accounts_routes().with_state(scene.state.clone());
    let client = AccountTestClient::new(routes, auth.unwrap()).await;
    let path = format!("{ROOT}/{}/usage/reset/schedule", scene.account.as_str());
    let body = json!({"confirm":"confirm","fire_at_ms":now_ms() + 10 * MINUTE});
    // No start has checked this Store, so the owner reads that it will not run.
    let set = allowed::ok(&client, "PUT", &path, body).await;
    assert_eq!(set["reset_notice"]["kind"], "paused");
    let usage = format!("{ROOT}/{}/usage", scene.account.as_str());
    let read = async || allowed::ok(&client, "GET", &usage, Value::Null).await;
    assert_eq!(read().await["reset_notice"], set["reset_notice"]);
    let store = scene.state.store.clone().unwrap();
    let account = scene.account.as_str().to_owned();
    let backup = store.account_reset_schedule("owner", &account).await;
    let backup = backup.unwrap().unwrap();
    let (key, authority) = (&backup.idempotency_key, &backup.authority);
    let put_back = async |fire_at_ms: i64| {
        store
            .upsert_account_reset_schedule("owner", &account, fire_at_ms, key, authority)
            .await
            .unwrap();
    };

    put_back(now_ms() - 1).await;
    scene.look_for_resets().await;
    assert_eq!(scene.requests.lock().reset_ids, std::slice::from_ref(key));
    let left = store.account_reset_schedule("owner", &account).await;
    assert!(left.unwrap().is_none(), "claimed before it was sent");

    // The usage files are not part of the main Store: they stay as they are.
    scene.restart(10 * MINUTE);
    scene.poll().await;
    scene.restart(4 * MINUTE);
    scene.hold(AccountState::VerificationRequired).await;
    put_back(now_ms() - 59 * MINUTE).await;
    scene.look_for_resets().await;
    assert_eq!(scene.requests.lock().reset_ids, std::slice::from_ref(key));
    // The hold only stops it while it lasts.
    scene.hold(AccountState::Ok).await;
    put_back(now_ms() - 59 * MINUTE).await;
    scene.look_for_resets().await;
    assert_eq!(scene.requests.lock().reset_ids, [key.clone(), key.clone()]);

    // The same again, now with what a start does before the timer.
    scene.restart(10 * MINUTE);
    scene.poll().await;
    scene.restart(4 * MINUTE);
    put_back(now_ms() - 1).await;
    let main = crate::file_origin::DataFile::Main;
    store.origins().suppose(main, Some(1));
    let withdrawn = store.withdraw_resets_after_restore(now_ms()).await;
    assert_eq!(withdrawn, [format!("account-{account}")]);
    let shown = read().await;
    assert_eq!(shown["reset_notice"]["kind"], "withdrawn");
    assert!(shown["reset_schedule"].is_null());
    scene.look_for_resets().await;
    assert_eq!(scene.requests.lock().resets, 2);
}

const HELD: [AccountState; 2] = [AccountState::VerificationRequired, AccountState::Suspended];

/// Neither the poller nor a person's Refresh asks for a held account, the old
/// figures stay and say why, and the release brings one collection, not several.
#[tokio::test]
async fn a_held_claude_account_is_not_asked_for_its_usage() {
    for state in HELD {
        let mut scene = Scene::new().await;
        scene.poll().await;
        assert_eq!(scene.collections(), 1);
        let before = scene.read().await;
        assert!(before["reason"].is_null(), "{before}");
        scene.hold(state).await;
        for _ in 0..3 {
            assert_eq!(scene.next_poll().await, 1, "{state:?}");
            let read = scene.read().await;
            assert_eq!(read["reason"], "account_on_hold");
            assert!(read["message"].as_str().unwrap().contains("on hold"));
            assert_eq!(read["usage"]["refresh"]["stale"], true);
            let limits = "/usage/rate_limits";
            assert_eq!(read.pointer(limits), before.pointer(limits));
        }
        scene.hold(AccountState::Ok).await;
        scene.poll().await;
        scene.poll().await;
        assert_eq!(scene.collections(), 2, "{state:?}");
        assert!(scene.read().await["reason"].is_null());
        assert_eq!(scene.next_poll().await, 3, "{state:?}");
    }
}

/// Every other state is asked as often as an account without a record.
#[tokio::test]
async fn other_states_of_a_claude_account_are_collected_as_before() {
    let others = AccountState::ALL.into_iter().filter(|s| !HELD.contains(s));
    for state in std::iter::once(None).chain(others.map(Some)) {
        let mut scene = Scene::new().await;
        if let Some(state) = state {
            scene.hold(state).await;
        }
        scene.poll().await;
        assert_eq!(scene.collections(), 1, "{state:?}");
        scene.poll().await;
        assert_eq!(scene.collections(), 1, "{state:?}");
        assert_eq!(scene.next_poll().await, 2, "{state:?}");
        assert!(scene.read().await["reason"].is_null(), "{state:?}");
    }
}

/// Not knowing the hold counts as a hold, also at the last moment before the
/// request, where only the memory is asked.
#[tokio::test]
async fn an_unknown_or_a_new_hold_stops_a_collection() {
    use provider_accounts::controls;
    let mut scene = Scene::new().await;
    scene.poll().await;
    scene
        .sql("ALTER TABLE provider_account_controls RENAME TO gone")
        .await;
    assert_eq!(scene.next_poll().await, 1, "unreadable");
    scene
        .sql("ALTER TABLE gone RENAME TO provider_account_controls")
        .await;

    // Memory knows a hold that the store does not have.
    scene.restart(5 * MINUTE);
    let known = controls::of(&scene.state).unwrap();
    scene.hold(AccountState::Suspended).await;
    known.refresh().await.unwrap();
    scene.hold(AccountState::Ok).await;
    let held = controls::usage_held(&scene.state, "claude-code", &scene.account);
    assert_eq!(held.await, Ok(false));
    assert!(controls::usage_held_now(&scene.state, &scene.account));
    scene.poll().await;
    assert_eq!(scene.collections(), 1, "stopped when it is handed over");
    known.refresh().await.unwrap();
    assert_eq!(scene.next_poll().await, 2);

    // A refusal that is not stored yet.
    scene.restart(5 * MINUTE);
    let hub = &scene.state.hub;
    hub.create_local_session(
        "refused".into(),
        "claude-code".into(),
        "/tmp".into(),
        "Refused".into(),
        crate::core::SessionOrigin::Api,
        false,
    );
    let mut meta = hub.session_info("refused").unwrap().meta;
    meta.provider_account_id = scene.account.clone();
    controls::of(&scene.state).unwrap().begin_signal(&meta);
    scene.poll().await;
    assert_eq!(scene.collections(), 2, "a refusal is being recorded");
}

/// A due reset of a held account waits without a request. It is sent once if the
/// hold ends within its hour, and withdrawn with the reason if not.
#[tokio::test]
async fn a_due_reset_waits_for_every_refusal_but_a_rate_limit() {
    let waits_for = AccountState::ALL.into_iter();
    for state in waits_for.filter(|state| state.stops_scheduled_resets()) {
        let mut scene = Scene::new().await;
        scene.checked_for_a_restore().await;
        scene.poll().await;
        scene.restart(4 * MINUTE);
        scene.schedule_reset().await;
        scene.hold(state).await;
        for _ in 0..4 {
            scene.look_for_resets().await;
            scene.reset_due_since(MINUTE).await;
        }
        assert_eq!(scene.requests.lock().resets, 0, "{state:?}");
        assert_eq!(scene.collections(), 1, "{state:?}");
        let read = scene.read().await;
        assert!(read["reset_schedule"].is_object());
        assert_eq!(read["reset_notice"]["kind"], "paused");
        let notice = read["reset_notice"]["message"].as_str().unwrap();
        assert!(notice.contains("waits: the account"), "{state:?}: {notice}");

        scene.hold(AccountState::Ok).await;
        assert!(scene.read().await["reset_notice"].is_null());
        scene.look_for_resets().await;
        scene.look_for_resets().await;
        assert_eq!(scene.requests.lock().resets, 1, "{state:?}");

        // The usual cutoff, with the hold as the reason.
        scene.restart(10 * MINUTE);
        scene.poll().await;
        scene.restart(4 * MINUTE);
        scene.schedule_reset().await;
        scene.hold(state).await;
        scene.reset_due_since(61 * MINUTE).await;
        scene.look_for_resets().await;
        assert_eq!(scene.requests.lock().resets, 1, "{state:?}");
        assert!(scene.read().await["reset_schedule"].is_null());
        let store = scene.state.store.as_ref().unwrap();
        let logs = store.provider_action_logs(1).await.unwrap();
        assert!(format!("{logs:?}").contains("on hold"), "{logs:?}");
    }
}

/// The owner cancelled it while it waited: the release sends nothing.
#[tokio::test]
async fn a_waiting_reset_that_is_not_wanted_any_more_is_not_sent() {
    let mut scene = Scene::new().await;
    scene.poll().await;
    scene.restart(4 * MINUTE);
    scene.schedule_reset().await;
    scene.hold(AccountState::Blocked).await;
    scene.look_for_resets().await;
    let store = scene.state.store.as_ref().unwrap();
    let account = scene.account.as_str();
    let cancelled = store.delete_account_reset_schedule("owner", account).await;
    assert!(cancelled.unwrap().is_some(), "it still waited");
    scene.hold(AccountState::Ok).await;
    scene.look_for_resets().await;
    assert_eq!(scene.requests.lock().resets, 0);
}
