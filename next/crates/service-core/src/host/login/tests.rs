use super::super::{Guard, Joined, Time, settings};
use super::*;
use serde_json::{Value, json};
use std::{cell::RefCell, fs, path::Path, process::Command as Child};
const UUID: &str = "11111111-2222-3333-4444-555555555555";
const URL: &str = "https://auth.openai.com/codex/device";
#[path = "../../../../service/tests/join/native.rs"]
mod native;
#[path = "shared_tests.rs"]
mod shared_tests;
fn fixture(root: &Path) -> Result<(Route, Journal)> {
    provider_fixture(root, "codex")
}
fn provider_fixture(root: &Path, provider: &str) -> Result<(Route, Journal)> {
    let (version, digest) = if provider == "codex" {
        native::package(root)?
    } else {
        native::named(root, provider)?
    };
    let mut policy = settings::policy();
    policy.own_login_allowed = true;
    let signer = root.join("signer");
    if !matches!(provider, "codex" | "antigravity") && !signer.exists() {
        assert!(
            Child::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(&signer)
                .status()?
                .success()
        );
    }
    let mut a: Account = serde_json::from_value(
        json!({"policy":policy,"place":settings::place(),"plugin":{},
        "service_signer":signer,"provider_policy":root.join("grant"),"provider_directory":root,"auth_contract_fingerprint":"native",
        "admitted":true,"provider":provider,"provider_account_id":UUID,"provider_version":version,
        "provider_generation_digest":digest,"generation":"build","cwd":"/"}),
    )?;
    if provider == "claude-code" {
        a.fresh_subscription = true;
        a.admitted = false;
        a.service_signer = None;
        a.policy = serde_json::from_str(include_str!(
            "../../../../../host/accounts/claude-code.json"
        ))?;
        a.policy.places.insert(settings::place());
        protected::policy(&a.policy)?;
        policy = a.effective()?;
    }
    let path = root.join("ledger");
    let witness = root.join("witness");
    let db = if path.exists() {
        Journal::open(&path, &witness)?
    } else {
        Journal::create(&path, &witness)?
    };
    let enabled = root.join("allow-logout").exists();
    let mut native = Login::open(&a, db.clone(), "scope")?;
    native.allow_logout |= enabled;
    let login = Arc::new(native);
    let time = Time::new();
    let auth = Arc::new(Authority::new(
        Login::store(db.clone(), std::iter::once(login.as_ref())),
        time.clone(),
    ));
    auth.open("scope", policy, &[], None).unwrap();
    if provider != "claude-code" && auth.state("scope").unwrap().owner != ac::Owner::New {
        auth.handover(
            "scope",
            1,
            ac::Step::OwnLogin {
                approval: "allowed".into(),
            },
        )
        .unwrap();
    }
    auth.admission("scope", Some(a.admitted)).unwrap();
    login.inventory(&[serde_json::from_value(json!({"plugin_id":provider,"plugin_version":version,
        "plugin_kind":"agent_provider","generation_digest":digest,"contract_fingerprint":"contract",
        "state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"}))?]);
    a.native = Some(login);
    let (_, stop) = tokio::sync::watch::channel(false);
    Ok((
        Route {
            announced: Default::default(),
            machine: "node".into(),
            scope: "scope".into(),
            service: Joined::new(db.clone(), Arc::default(), "scope".into()),
            guard: Guard { stop },
            time,
            account: Some(Arc::new(a)),
            authority: auth,
            places: Arc::default(),
        },
        db,
    ))
}
fn image_plugin(login: &Login) -> PluginInventory {
    let b = &login.binding;
    serde_json::from_value(json!({"plugin_id":b.provider,"plugin_version":b.provider_version,
        "plugin_kind":"agent_provider","generation_digest":b.generation_digest,"contract_fingerprint":"contract",
        "state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"})).unwrap()
}
fn event(route: &Route, value: Value) -> Result<()> {
    let raw = json!({"type":"event","event":value}).to_string();
    let MachineFrame::Event { event } =
        machine_wire::decode(&raw).map_err(|_| anyhow::anyhow!("bad event"))?
    else {
        unreachable!()
    };
    route.login().unwrap().event(route, &event, &raw)
}
fn profile(route: &Route) -> Value {
    let a = route.account.as_ref().unwrap();
    json!({"provider_id":"codex","account_id":UUID,"generation":1,"request_id":"first",
        "provider_version":a.provider_version,"generation_digest":a.provider_generation_digest,
        "method":"chatgpt-subscription","auth_contract_fingerprint":"native",
        "identity":{"authority":"example","subject":"private-identity","tenant":null}})
}
fn begin() -> Value {
    json!({"tag":"begin_login","operation":"first"})
}
fn op(route: &Route, value: Value, send: &SendFrame) -> Result<LoginView> {
    route
        .login()
        .unwrap()
        .operate(
            route,
            serde_json::from_value(value)?,
            "person:owner",
            true,
            send,
        )?
        .context("missing record")
}
#[test]
fn lost_line_queries_once_per_reconnect_and_requires_bound_evidence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, db) = fixture(root.path())?;
    let frames = RefCell::new(Vec::new());
    let send = |f| {
        frames.borrow_mut().push(serde_json::to_value(f).unwrap());
        true
    };
    assert_eq!(op(&route, begin(), &send)?.state, "sent");
    op(&route, begin(), &send)?;
    assert!(
        op(
            &route,
            json!({"tag":"begin_login","operation":"new"}),
            &send
        )
        .is_err()
    );
    let login = route.login().unwrap();
    login.disconnected();
    login.reconnect(&send)?;
    let query = frames.borrow()[1]["request_id"].clone();
    event(
        &route,
        json!({"event":"native_profile_observed","request_id":query,"profile":null}),
    )?;
    assert!(login.current().is_none());
    login.disconnected();
    login.reconnect(&send)?;
    let next = frames.borrow()[2]["request_id"].clone();
    assert_ne!(query, next);
    assert!(
        event(
            &route,
            json!({"event":"native_profile_observed","request_id":query,"profile":profile(&route)})
        )
        .is_err()
    );
    let mut wrong = profile(&route);
    wrong["generation"] = json!(2);
    assert!(
        event(
            &route,
            json!({"event":"native_profile_observed","request_id":next,"profile":wrong})
        )
        .is_err()
    );
    assert!(login.current().is_none());
    event(
        &route,
        json!({"event":"native_profile_observed","request_id":next,"profile":profile(&route)}),
    )?;
    event(
        &route,
        json!({"event":"login_state","request_id":"first","provider":"codex","state":"pending"}),
    )?;
    assert_eq!(route.authority.state("scope").unwrap().admitted, Some(true));
    assert_eq!(login.current(), Some(1));
    assert_eq!(op(&route, begin(), &send)?.state, "completed");
    assert_eq!(
        frames
            .borrow()
            .iter()
            .map(|f| f["command"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "begin_native_login",
            "query_native_profile",
            "query_native_profile"
        ]
    );
    let a = route.account.as_ref().unwrap();
    let launch = a
        .binding(
            "scope",
            &machine_link::Request {
                action: machine_link::Action::Start,
                attempt: actor_contract::Attempt {
                    session: "s".into(),
                    attempt_id: "a".into(),
                    epoch: 1,
                    number: 1,
                },
            },
        )
        .launch;
    assert_eq!(launch.provider_account_id.as_str(), UUID);
    assert_eq!(launch.provider_auth_generation, Some(1));
    assert_eq!(
        launch.provider_generation_digest,
        a.provider_generation_digest
    );
    assert_eq!(launch.provider_version, a.provider_version);
    assert_eq!(launch.provider_credential_auth_generation, None);
    let machine = &a.place.machine;
    let mut plugins = [image_plugin(login)];
    assert!(!login.image_ready(machine, &launch, &plugins));
    assert_eq!(
        login.image_target(machine, &plugins),
        Err("unsupported_capability")
    );
    login.inventory(&plugins);
    assert!(login.image_ready(machine, &launch, &plugins));
    assert!(!login.image_ready("other", &launch, &plugins));
    assert!(!login.image_ready(machine, &launch, &[]));
    assert_eq!(
        login.image_target(machine, &plugins),
        Ok(launch.provider_generation_digest.as_str())
    );
    assert!(login.image_target("other", &plugins).is_err());
    assert!(login.image_target(machine, &[]).is_err());
    assert!(login.image_account(machine) && !login.image_account("other"));
    let signed_in = login.generation.swap(0, Ordering::AcqRel);
    assert!(login.image_account(machine));
    assert_eq!(
        login.image_target(machine, &plugins),
        Err("image_account_signed_out")
    );
    login.generation.store(signed_in, Ordering::Release);
    plugins[0].materialization_state = machine_wire::ProviderMaterializationState::Current;
    let mut wrong = launch.clone();
    wrong.provider_account_id = Default::default();
    assert!(!login.image_ready(machine, &wrong, &plugins));
    for generation in [None, Some(0), Some(2)] {
        wrong = launch.clone();
        wrong.provider_auth_generation = generation;
        assert!(!login.image_ready(machine, &wrong, &plugins));
    }
    plugins[0].state = machine_wire::PluginInstallationState::Failed;
    assert!(!login.image_ready(machine, &launch, &plugins));
    plugins[0] = image_plugin(login);
    plugins[0].generation_digest.push('0');
    assert!(!login.image_ready(machine, &launch, &plugins));
    plugins[0] = image_plugin(login);
    plugins[0].contract_fingerprint.push('0');
    assert!(!login.image_ready(machine, &launch, &plugins));
    login.live.lock().unwrap().installed = true;
    login.installed.store(true, Ordering::Release);
    let view = op(
        &route,
        json!({"tag":"begin_login","operation":"second"}),
        &send,
    )?;
    assert_eq!(view.generation, 2);
    drop((route, db));
    Ok(())
}
#[test]
fn challenge_is_private_expires_and_cancel_waits_for_answer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, db) = fixture(root.path())?;
    let login = route.login().unwrap();
    op(&route, begin(), &|_| true)?;
    let challenge = |end: u64| json!({"event":"login_challenge","request_id":"first","provider":"codex","verification_url":URL,"user_code":"FAKE-CODE","input_required":false,"secret_input":false,"expires_at_ms":end});
    event(&route, challenge(now() + 30000))?;
    let status = json!({"tag":"login_status"});
    assert_eq!(
        op(&route, status.clone(), &|_| true)?.user_code.as_deref(),
        Some("FAKE-CODE")
    );
    assert!(
        login
            .operate(
                &route,
                serde_json::from_value(status.clone())?,
                "other",
                true,
                &|_| true
            )
            .is_err()
    );
    let copies = tempfile::tempdir()?;
    let backup = db.backup(copies.path())?;
    event(&route, challenge(1))?;
    assert!(
        op(&route, status.clone(), &|_| true)?
            .verification_url
            .is_none()
    );
    let cancel = RefCell::new(String::new());
    let view = op(
        &route,
        json!({"tag":"cancel_login","request_id":"first"}),
        &|c| {
            let Out::CancelLoginRequest { request_id, .. } = c else {
                panic!()
            };
            cancel.replace(request_id);
            true
        },
    )?;
    assert_eq!(view.state, "sent");
    event(
        &route,
        json!({"event":"command_result","request_id":"another","accepted":true}),
    )?;
    assert_eq!(op(&route, status.clone(), &|_| true)?.state, "sent");
    event(
        &route,
        json!({"event":"command_result","request_id":cancel.into_inner(),"accepted":true}),
    )?;
    assert_eq!(op(&route, status, &|_| true)?.state, "cancelled");
    event(
        &route,
        json!({"event":"native_profile_completed","profile":profile(&route)}),
    )?;
    assert!(login.current().is_none());
    op(
        &route,
        json!({"tag":"begin_login","operation":"second"}),
        &|_| true,
    )?;
    event(
        &route,
        json!({"event":"login_state","request_id":"second","provider":"codex","state":"error","detail":"synthetic-token"}),
    )?;
    assert_eq!(
        op(&route, json!({"tag":"login_status"}), &|_| true)?.state,
        "failed"
    );
    for file in [
        backup,
        root.path().join("ledger/ledger.sqlite"),
        root.path().join("ledger/ledger.sqlite-wal"),
    ] {
        if !file.exists() {
            continue;
        }
        let data = fs::read(file)?;
        for text in [URL, "FAKE-CODE", "synthetic-token", "private-identity"] {
            assert!(!data.windows(text.len()).any(|w| w == text.as_bytes()));
        }
    }
    Ok(())
}

pub(super) fn cut(name: &str) {
    if std::env::var("LOGIN_TEST_CUT").as_deref() == Ok(name) {
        std::process::exit(81);
    }
}
#[test]
fn process_exit_at_each_login_commit() -> Result<()> {
    if let Some(root) = std::env::var_os("LOGIN_TEST_DIR") {
        let root = Path::new(&root);
        let (route, _db) = fixture(root)?;
        let target = std::env::var("LOGIN_TEST_CUT")?;
        op(&route, begin(), &|frame| {
            assert!(matches!(frame, Out::BeginNativeLogin { .. }));
            cut("sending");
            fs::write(root.join("write"), "one").unwrap();
            cut("written");
            true
        })?;
        cut("sent");
        event(
            &route,
            json!({"event":"login_challenge","request_id":"first","provider":"codex","verification_url":URL,
            "user_code":"FAKE-CODE","input_required":false,"secret_input":false,"expires_at_ms":now()+10000}),
        )?;
        if target == "failed" {
            event(
                &route,
                json!({"event":"command_result","request_id":"first","accepted":false,"detail":"synthetic-token"}),
            )?;
            cut("failed");
        } else if target == "cancelled" {
            let cancel = RefCell::new(String::new());
            op(
                &route,
                json!({"tag":"cancel_login","request_id":"first"}),
                &|cmd| {
                    let Out::CancelLoginRequest { request_id, .. } = cmd else {
                        panic!()
                    };
                    cancel.replace(request_id);
                    true
                },
            )?;
            event(
                &route,
                json!({"event":"command_result","request_id":cancel.into_inner(),"accepted":true}),
            )?;
            cut("cancelled");
        } else {
            event(
                &route,
                json!({"event":"native_profile_completed","profile":profile(&route)}),
            )?;
            cut("completed");
        }
        panic!("cut not reached")
    }
    for point in [
        "sending",
        "written",
        "sent",
        "during",
        "recorded",
        "completed",
        "cancelled",
        "failed",
    ] {
        let root = tempfile::tempdir()?;
        let child = Child::new(std::env::current_exe()?)
            .args([
                "--exact",
                "host::storage::login::tests::process_exit_at_each_login_commit",
                "--nocapture",
            ])
            .env("LOGIN_TEST_DIR", root.path())
            .env("LOGIN_TEST_CUT", point)
            .output()?;
        assert_eq!(child.status.code(), Some(81), "{point}");
        for data in [&child.stdout, &child.stderr] {
            for text in [URL, "FAKE-CODE", "synthetic-token", "private-identity"] {
                assert!(!data.windows(text.len()).any(|b| b == text.as_bytes()));
            }
        }
        let (route, db) = fixture(root.path())?;
        let login = route.login().unwrap();
        let expected = match point {
            "written" => "sending",
            "during" => "sent",
            "recorded" => "completed",
            other => other,
        };
        let view = op(&route, begin(), &|_| panic!("duplicate begin"))?;
        assert_eq!(view.state, expected);
        assert!(view.user_code.is_none());
        assert_eq!(login.current().is_some(), expected == "completed");
        assert_eq!(
            route
                .authority
                .state("scope")
                .unwrap()
                .logins
                .contains_key("node"),
            expected == "completed"
        );
        let sent = RefCell::new(Vec::new());
        login.reconnect(&|cmd| {
            sent.borrow_mut().push(cmd);
            true
        })?;
        assert_eq!(root.path().join("write").exists(), point != "sending");
        assert_eq!(
            sent.borrow().len(),
            usize::from(matches!(expected, "sent" | "sending"))
        );
        for cmd in sent.into_inner() {
            let Out::QueryNativeProfile {
                request_id,
                login_request_id,
                ..
            } = cmd
            else {
                panic!("unexpected write")
            };
            assert_eq!(login_request_id, "first");
            event(
                &route,
                json!({"event":"native_profile_observed","request_id":request_id,"profile":profile(&route)}),
            )?;
            assert_eq!(route.authority.state("scope").unwrap().admitted, Some(true));
            assert_eq!(login.current(), Some(1));
        }
        let copies = tempfile::tempdir()?;
        let bytes = fs::read(db.backup(copies.path())?)?;
        for text in [URL, "FAKE-CODE", "synthetic-token", "private-identity"] {
            assert!(!bytes.windows(text.len()).any(|b| b == text.as_bytes()));
        }
    }
    Ok(())
}

#[test]
fn adoption_needs_the_current_observation_even_after_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cmd = json!({"tag":"adopt","account_id":UUID,"request_id":"first","generation":1});
    let sent = RefCell::new(Vec::new());
    let send = |out| {
        sent.borrow_mut().push(serde_json::to_value(out).unwrap());
        true
    };
    {
        let (route, _db) = fixture(root.path())?;
        let mut wrong = cmd.clone();
        wrong["account_id"] = json!("default");
        assert!(op(&route, wrong, &send).is_err());
        op(&route, cmd.clone(), &send)?;
        event(
            &route,
            json!({"event":"native_profile_completed","profile":profile(&route)}),
        )?;
        assert_eq!(route.login().unwrap().current(), None);
        assert!(op(&route, begin(), &send).is_err());
    }
    let (route, _db) = fixture(root.path())?;
    let login = route.login().unwrap();
    login.reconnect(&send)?;
    let frames = sent.borrow();
    assert_eq!(frames.len(), 2);
    assert!(
        frames
            .iter()
            .all(|f| f["command"] == "query_native_profile")
    );
    let observe = |index: usize| {
        event(
            &route,
            json!({"event":"native_profile_observed","request_id":frames[index]["request_id"],"profile":profile(&route)}),
        )
    };
    assert!(observe(0).is_err());
    assert_eq!(login.current(), None);
    observe(1)?;
    assert_eq!(login.current(), Some(1));
    assert_eq!(op(&route, cmd, &send)?.state, "completed");
    Ok(())
}

const GOOGLE: &str = "https://accounts.google.com/o/oauth2/v2/auth?state=synthetic-state";
fn challenge(url: &str, expires: u64) -> Value {
    json!({"event":"login_challenge","request_id":"first","provider":"antigravity","verification_url":url,"input_required":true,"secret_input":false,"expires_at_ms":expires})
}
fn code() -> Value {
    json!({"tag":"submit_login_code","request_id":"first","code":"synthetic-answer"})
}

#[test]
fn google_code_once_and_only_profile_completes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, db) = provider_fixture(root.path(), "antigravity")?;
    let login = route.login().unwrap();
    let frames = RefCell::new(Vec::new());
    let send = |f| {
        frames.borrow_mut().push(f);
        true
    };
    assert!(
        login
            .operate(
                &route,
                serde_json::from_value(begin())?,
                "local",
                true,
                &send
            )
            .is_err()
    );
    op(&route, begin(), &send)?;
    op(&route, begin(), &send)?;
    assert!(op(&route, code(), &send).is_err());
    event(
        &route,
        challenge(
            "https://accounts.google.com.example.invalid/",
            now() + 30000,
        ),
    )?;
    assert!(op(&route, code(), &send).is_err());
    let valid = challenge(GOOGLE, now() + 30000);
    event(&route, valid.clone())?;
    let v = op(&route, begin(), &send)?;
    assert_eq!(v.input_required, Some(true));
    assert!(v.user_code.is_none() && v.verification_url.as_deref() == Some(GOOGLE));
    assert!(
        login
            .operate(
                &route,
                serde_json::from_value(code())?,
                "person:other",
                true,
                &send
            )
            .is_err()
    );
    let mut invalid = code();
    invalid["code"] = json!("one\ntwo");
    assert!(op(&route, invalid, &send).is_err());
    let view = op(&route, code(), &send)?;
    assert!(view.verification_url.is_none());
    event(&route, valid)?;
    assert!(op(&route, code(), &send).is_err());
    assert!(
        matches!(frames.borrow().as_slice(),[Out::BeginNativeLogin{request_id,provider,spec,..},Out::SubmitLoginCode{request_id:id,code}] if request_id=="first" && id==request_id && provider=="antigravity" && spec.method=="google-subscription" && code=="synthetic-answer")
    );
    event(
        &route,
        json!({"event":"command_result","request_id":"first","accepted":true}),
    )?;
    assert!(login.current().is_none());
    login.disconnected();
    login.reconnect(&send)?;
    assert!(
        matches!(frames.borrow().as_slice(),[_,_,Out::QueryNativeProfile{login_request_id,..}] if login_request_id=="first")
    );
    let mut proof = profile(&route);
    proof["provider_id"] = json!("antigravity");
    proof["method"] = json!("google-subscription");
    let query = serde_json::to_value(&frames.borrow()[2])?["request_id"].clone();
    event(
        &route,
        json!({"event":"native_profile_observed","request_id":query,"profile":proof}),
    )?;
    assert_eq!(login.current(), Some(1));
    let copies = tempfile::tempdir()?;
    for file in [
        db.backup(copies.path())?,
        root.path().join("ledger/ledger.sqlite"),
        root.path().join("ledger/ledger.sqlite-wal"),
    ] {
        if file.exists() {
            let bytes = fs::read(file)?;
            for text in ["synthetic-answer", "synthetic-state"] {
                assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
            }
        }
    }
    Ok(())
}
// One press asks the Machine for the profile and then for its reader, once.
#[test]
fn google_limits_need_the_proven_profile_and_never_repeat() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, db) = provider_fixture(root.path(), "antigravity")?;
    db.write_with(crate::join::quota::install)?;
    let login = route.login().unwrap();
    let frames = RefCell::new(Vec::new());
    let send = |f: Out| {
        frames.borrow_mut().push(serde_json::to_value(f).unwrap());
        true
    };
    // Every press is later than the interval of the one before.
    let clock = std::cell::Cell::new(now());
    let press = |send: &SendFrame| {
        clock.set(clock.get() + 400_000);
        let reserve = |at| crate::join::quota::reserve_limits(&db, "scope", at, false);
        login.read_limits(clock.get(), &reserve, send)
    };
    assert!(press(&|_| panic!("not signed in")).is_err());
    let mut proof = profile(&route);
    proof["provider_id"] = json!("antigravity");
    proof["method"] = json!("google-subscription");
    op(&route, begin(), &|_| true)?;
    assert!(press(&|_| panic!("pending")).is_err());
    event(
        &route,
        json!({"event":"native_profile_completed","profile":proof}),
    )?;
    assert_eq!(login.current(), Some(1));
    let feed = |value: Value| {
        let raw = json!({"type":"event","event":value}).to_string();
        let MachineFrame::Event { event } = machine_wire::decode(&raw).unwrap() else {
            panic!("no event")
        };
        login.receive(&route, &event, &raw, &send)
    };
    let last = || frames.borrow().last().cloned().unwrap();
    let observed = |p: &Value| {
        feed(
            json!({"event":"native_profile_observed","request_id":last()["request_id"],"profile":p}),
        )
    };

    // The interval belongs to a question that went out. Without it Google is not asked.
    assert!(
        login
            .read_limits(1, &|_| panic!("reserved without a Machine"), &|_| false)
            .is_err()
    );
    assert!(login.read_limits(1, &|_| Ok(false), &send)?.is_none());
    observed(&proof)?;
    assert_eq!(frames.borrow().len(), 1);

    // Another subscription, generation or sign-in is never read.
    for (field, value) in [
        ("generation", json!(2)),
        ("request_id", json!("second")),
        (
            "identity",
            json!({"authority":"example","subject":"someone-else","tenant":null}),
        ),
    ] {
        let mut answer = press(&send)?.unwrap();
        let mut wrong = proof.clone();
        wrong[field] = value;
        observed(&wrong)?;
        assert_eq!(answer.try_recv()?.err(), Some("sign_in_changed"));
        assert_eq!(last()["command"], "query_native_profile");
    }

    let mut answer = press(&send)?.unwrap();
    observed(&proof)?;
    let count = frames.borrow().len();
    let ask = last();
    assert_eq!(ask["command"], "collect_native_usage");
    assert_eq!(ask["profile"], proof);
    let reply = json!({"event":"plugin_host_response","request_id":ask["request_id"],"accepted":true,
        "started":true,"payload":{"status":"available","rate_limits":{"rateLimitsByLimitId":{
            "0000-gemini-models":{"limitName":"Gemini models","primary":{"usedPercent":12.5,"resetsAt":1798550000,"windowDurationMins":300}},
            "0001-gemini-models":{"limitName":"Gemini models","primary":{"usedPercent":0.0,"windowDurationMins":10080}}}}}});
    let mut other = reply.clone();
    other["request_id"] = json!("other");
    feed(other)?;
    assert!(answer.try_recv().is_err());
    feed(reply.clone())?;
    let quota = answer.try_recv()?.unwrap();
    assert_eq!(
        serde_json::to_value(&quota)?["limits"],
        json!([
            {"id":"0000-gemini-models","name":"Gemini models","used":12,"reset":1798550000,"minutes":300},
            {"id":"0001-gemini-models","name":"Gemini models","used":0,"minutes":10080}
        ])
    );
    feed(reply)?;
    assert_eq!(frames.borrow().len(), count);
    crate::join::quota::record_limits(&db, "scope", 1, &quota, None)?;
    let kept = |g| db.read_with(|tx| crate::join::quota::latest(tx, "scope", g));
    assert_eq!(kept(1)?.unwrap().limits.unwrap().len(), 2);
    assert!(kept(2)?.is_none());

    // A refusal shows a fixed word. The Machine's own text goes nowhere.
    for (detail, word) in [
        ("native_usage_throttled", "throttled"),
        ("private text", "no_reading"),
    ] {
        let mut answer = press(&send)?.unwrap();
        observed(&proof)?;
        feed(
            json!({"event":"plugin_host_response","request_id":last()["request_id"],
            "accepted":false,"detail":detail}),
        )?;
        assert_eq!(answer.try_recv()?.err(), Some(word));
    }
    // A figure nobody understands leaves everything unknown.
    let mut answer = press(&send)?.unwrap();
    observed(&proof)?;
    feed(
        json!({"event":"plugin_host_response","request_id":last()["request_id"],"accepted":true,
        "payload":{"status":"available","rate_limits":{"rateLimitsByLimitId":{"a":{"limitName":"A","primary":{"usedPercent":400}}}}}}),
    )?;
    assert_eq!(answer.try_recv()?.err(), Some("no_reading"));

    // A lost line or a person who left ends it. The new line asks nothing.
    let mut answer = press(&send)?.unwrap();
    let before = frames.borrow().len();
    login.disconnected();
    login.reconnect(&send)?;
    observed(&proof)?;
    assert!(answer.try_recv().is_err());
    login.inventory(&[serde_json::from_value(json!({"plugin_id":"antigravity",
        "plugin_version":route.account.as_ref().unwrap().provider_version,"plugin_kind":"agent_provider",
        "generation_digest":route.account.as_ref().unwrap().provider_generation_digest,
        "contract_fingerprint":"contract","state":"active","active_session_leases":0,
        "replica_state":"absent","materialization_state":"not_installed"}))?]);
    drop(press(&send)?.unwrap());
    observed(&proof)?;
    assert_eq!(frames.borrow().len(), before + 1);
    Ok(())
}

// The timer and two open pages share one question. A lost answer keeps the old
// figures, says so, and is asked again after the interval, also by a new start.
#[tokio::test]
async fn limits_are_read_at_start_and_again_after_a_lost_answer() -> Result<()> {
    use super::super::dashboard::quotas::{Answer as Read, Quotas};
    use crate::account_contract::Quota;
    use std::sync::Mutex;
    let root = tempfile::tempdir()?;
    let (route, db) = provider_fixture(root.path(), "antigravity")?;
    db.write_with(crate::join::quota::install)?;
    let mut proof = profile(&route);
    proof["provider_id"] = json!("antigravity");
    proof["method"] = json!("google-subscription");
    op(&route, begin(), &|_| true)?;
    event(
        &route,
        json!({"event":"native_profile_completed","profile":proof}),
    )?;
    let routes = std::collections::BTreeMap::from([("scope".to_owned(), route)]);
    let open = Arc::new(Mutex::new(Vec::new()));
    let start = || {
        let open = open.clone();
        Quotas::with(
            &routes,
            db.clone(),
            Box::new(move |_, at, reserve| {
                if !reserve(at)? {
                    return Ok(None);
                }
                let (answer, result) = tokio::sync::oneshot::channel();
                open.lock().unwrap().push(answer);
                Ok(Some(result))
            }),
            Box::new(|_, _, _| panic!("no Codex account")),
        )
    };
    let asked = || async {
        for _ in 0..500 {
            if let Some(answer) = open.lock().unwrap().pop() {
                return answer;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("nobody asked")
    };
    let quota: Quota = serde_json::from_value(
        json!({"read_ms":5,"limits":[{"id":"a","name":"Gemini Models","used":37,"minutes":10080}]}),
    )?;
    crate::join::quota::record_limits(&db, "scope", 1, &quota, None)?;

    let quotas = start();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let timer = tokio::spawn(quotas.clone().run(stopped));
    let answer = asked().await;
    assert!(quotas.state("scope")?.unwrap().busy);
    // Two pages press while the question of the timer is open.
    let (one, two) = tokio::join!(quotas.refresh("scope"), quotas.refresh("scope"));
    assert_eq!((one, two), (Read::NotDue, Read::NotDue));
    assert!(open.lock().unwrap().is_empty());
    drop(answer);
    for _ in 0..500 {
        if !quotas.state("scope")?.unwrap().busy {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let state = quotas.state("scope")?.unwrap();
    assert_eq!(state.failed.as_deref(), Some("no_reading"));
    assert_eq!(state.next_ms, state.last_ms + 300_000);
    let kept = db.read_with(|tx| crate::join::quota::latest(tx, "scope", 1))?;
    assert_eq!(kept.unwrap().read_ms, 5);
    stop.send(true)?;
    timer.await?;

    // A new start keeps the interval and then asks once.
    let quotas = start();
    assert_eq!(quotas.refresh("scope").await, Read::NotDue);
    db.write_with(|tx| {
        tx.execute("UPDATE settings_quota SET attempted=attempted-300000", [])?;
        Ok(())
    })?;
    let press = tokio::spawn({
        let quotas = quotas.clone();
        async move { quotas.refresh("scope").await }
    });
    let mut fresh = quota;
    fresh.read_ms = now();
    asked().await.send(Ok(fresh)).unwrap();
    assert_eq!(press.await?, Read::Read);
    assert_eq!(quotas.state("scope")?.unwrap().failed, None);
    let kept = db.read_with(|tx| crate::join::quota::latest(tx, "scope", 1))?;
    assert!(kept.unwrap().read_ms > 5);
    assert_eq!(quotas.refresh("scope").await, Read::NotDue);
    Ok(())
}

// The profile may take its time. A hold that arrives meanwhile still counts,
// and the interval runs from the question to Google, not from the press.
#[test]
fn google_is_not_asked_once_the_account_is_held() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, db) = provider_fixture(root.path(), "antigravity")?;
    db.write_with(crate::join::quota::install)?;
    let login = route.login().unwrap();
    let mut proof = profile(&route);
    proof["provider_id"] = json!("antigravity");
    proof["method"] = json!("google-subscription");
    op(&route, begin(), &|_| true)?;
    event(
        &route,
        json!({"event":"native_profile_completed","profile":proof}),
    )?;
    let frames = RefCell::new(Vec::new());
    let send = |f: Out| {
        frames.borrow_mut().push(serde_json::to_value(f).unwrap());
        true
    };
    let reserve = |at| crate::join::quota::reserve_limits(&db, "scope", at, false);
    let collected = || {
        let frames = frames.borrow();
        let ours = |f: &&Value| f["command"] == "collect_native_usage";
        frames.iter().filter(ours).count()
    };
    let observed = || {
        let id = frames.borrow().last().unwrap()["request_id"].clone();
        let raw = json!({"type":"event","event":{"event":"native_profile_observed","request_id":id,"profile":proof}}).to_string();
        let MachineFrame::Event { event } = machine_wire::decode(&raw).unwrap() else {
            panic!("no event")
        };
        login.receive(&route, &event, &raw, &send)
    };
    let pressed = now() - 700_000;
    let mut answer = login.read_limits(pressed, &reserve, &send)?.unwrap();
    let signal = ac::Signal {
        name: "rate_limited".into(),
        group: Some("gemini".into()),
        login: None,
        for_ms: None,
    };
    route.authority.signal("scope", signal).unwrap();
    observed()?;
    assert_eq!(collected(), 0);
    assert_eq!(answer.try_recv()?.err(), Some("on_hold"));

    for hold in route.authority.state("scope").unwrap().holds {
        route
            .authority
            .release("scope", hold.id, ac::By::Person)
            .unwrap();
    }
    let pressed = pressed + 400_000;
    let _answer = login.read_limits(pressed, &reserve, &send)?.unwrap();
    observed()?;
    assert_eq!(collected(), 1);
    // More than the interval after the press, less than one after the question.
    assert!(!reserve(pressed + 300_500)?);
    assert!(reserve(now() + 301_000)?);
    Ok(())
}

// The same look once more, where the frame goes on the line.
#[test]
fn a_held_account_puts_no_question_for_limits_on_the_line() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, _db) = provider_fixture(root.path(), "antigravity")?;
    let (link, peer, conn) = google_line(true);
    let question = || Out::CollectNativeUsage {
        request_id: "read".into(),
        profile: Box::new(google_profile("antigravity", "google-subscription")),
    };
    let before = peer.sent().len();
    route.authority.hold("scope", "test").unwrap();
    assert!(!route.send_login(&link, conn, question()));
    // The common way for sign-in commands does not take it at all.
    assert!(link.login(conn, question()).is_err());
    assert_eq!(peer.sent().len(), before);
    for hold in route.authority.state("scope").unwrap().holds {
        route
            .authority
            .release("scope", hold.id, ac::By::Person)
            .unwrap();
    }
    // A line that takes nothing now gets nothing later, with or without a hold.
    peer.stall_after(0);
    assert!(!route.send_login(&link, conn, question()));
    peer.resume();
    assert_eq!(peer.sent().len(), before);
    assert!(route.send_login(&link, conn, question()));
    assert_eq!(peer.sent().len(), before + 1);
    Ok(())
}

// Closing the line recovers its accounts, which takes the lock of the look.
#[test]
fn a_failed_question_for_limits_does_not_block_recovery() {
    use machine_link::Ledger as _;
    let store = machine_fake::Store::default();
    let (link, peer, conn) = line_of(&store, true, "first");
    let link = std::sync::Arc::new(link);
    let account = store.accounts("node").unwrap().remove(0);
    peer.cut_next();
    let (told, ended) = std::sync::mpsc::channel();
    let (failing, accounts) = (link.clone(), store.authority());
    std::thread::spawn(move || {
        let profile = Box::new(google_profile("antigravity", "google-subscription"));
        let result = failing.read_limits(conn, "read".into(), profile, |send| {
            accounts.unheld(&account, send).unwrap()
        });
        told.send(result).unwrap();
    });
    let result = ended.recv_timeout(std::time::Duration::from_secs(10));
    assert_eq!(
        result.expect("recovery hangs"),
        Err(machine_link::Error::Closed)
    );
    let (peer, conn) = join_line(&link, &store, true, "second");
    let before = peer.sent().len();
    let profile = Box::new(google_profile("antigravity", "google-subscription"));
    link.read_limits(conn, "again".into(), profile, |send| Some(send()))
        .unwrap();
    assert_eq!(peer.sent().len(), before + 1);
}

#[test]
fn the_page_draws_context_from_the_package_of_its_own_provider() {
    let mut package = json!({"payload":{"contract":{"package_schema":2,"contract_fingerprint":"f","manifest":{
        "id":"antigravity","version":"1","publisher":"p","sdk_version":"2","display":{"name":"Antigravity"},
        "ui":{"assets":[],"schema_version":1},"compatibility":{},
        "host":{"conversation_compaction":{"aliases":["compact"],"fallback_command":"compact"}}}}}});
    let read = |id: &str, package: &Value| super::shown(id, "1", "p", "digest", package);
    let display = read("antigravity", &package).unwrap();
    assert_eq!(display["display"]["name"], "Antigravity");
    assert_eq!(display["package_digest"], "digest");
    assert!(read("codex", &package).is_none());
    package["payload"]["contract"]["manifest"]["host"] = json!({});
    assert!(read("antigravity", &package).is_none());
}

#[test]
fn only_a_google_profile_reaches_the_reader_on_the_link() {
    // The second line has no proof of the network path to Google.
    for (google, provider, method, sent) in [
        (true, "antigravity", "google-subscription", true),
        (false, "antigravity", "google-subscription", false),
        (true, "claude-code", "claude-subscription", false),
        (true, "codex", "chatgpt-subscription", false),
    ] {
        let deliver = delivery(google);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            deliver(Out::CollectNativeUsage {
                request_id: "read".into(),
                profile: Box::new(google_profile(provider, method)),
            })
        }));
        assert_eq!(result.is_ok(), sent, "{provider}");
        if let Ok(frame) = result {
            assert_eq!(frame["command"], "collect_native_usage");
        }
    }
}

#[test]
fn google_input_ends_with_the_line_or_challenge() -> Result<()> {
    for edge in ["expired", "cancel", "disconnect", "uncertain", "refused"] {
        let root = tempfile::tempdir()?;
        let (route, _) = provider_fixture(root.path(), "antigravity")?;
        op(&route, begin(), &|_| true)?;
        let frame = challenge(GOOGLE, if edge == "expired" { 1 } else { now() + 30000 });
        event(&route, frame.clone())?;
        match edge {
            "disconnect" => route.login().unwrap().disconnected(),
            "cancel" => {
                op(
                    &route,
                    json!({"tag":"cancel_login","request_id":"first"}),
                    &|_| true,
                )?;
            }
            "refused" => {
                op(&route, code(), &|_| true)?;
                event(
                    &route,
                    json!({"event":"command_result","request_id":"first","accepted":false,"detail":"login request is not accepting a code"}),
                )?;
                assert_eq!(
                    op(&route, begin(), &|_| panic!("repeated begin"))?.state,
                    "sent"
                );
            }
            "uncertain" => assert!(op(&route, code(), &|_| false).is_err()),
            _ => {}
        }
        event(&route, frame)?;
        assert!(op(&route, code(), &|_| panic!("unexpected code on {edge}")).is_err());
    }
    Ok(())
}

#[test]
fn google_challenge_is_local_to_one_machine_and_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, db) = provider_fixture(root.path(), "antigravity")?;
    let send = |_| true;
    op(&route, begin(), &send)?;
    event(&route, challenge(GOOGLE, now() + 30000))?;
    let mut other = route.account.as_deref().unwrap().clone();
    other.provider_account_id =
        serde_json::from_value(json!("22222222-3333-4444-5555-666666666666"))?;
    let same = Login::open(&other, db.clone(), "other")?;
    assert!(same.records.read(Some("first"))?.is_none());
    assert!(
        same.records
            .reserve("first", "person:owner", &same.binding, 0, None)
            .is_err()
    );
    other.place.machine = "second".into();
    let second = Login::open(&other, db.clone(), "second")?;
    second
        .records
        .reserve("first", "person:owner", &second.binding, 0, None)?;
    assert_eq!(
        second.records.read(Some("first"))?.unwrap().binding.machine,
        "second"
    );
    for other in [same, second] {
        assert!(
            other
                .operate(
                    &route,
                    serde_json::from_value(code())?,
                    "person:owner",
                    true,
                    &|_| panic!("wrong target")
                )
                .is_err()
        );
    }
    let n = std::cell::Cell::new(0);
    op(&route, code(), &|_| {
        n.set(n.get() + 1);
        true
    })?;
    assert_eq!(n.get(), 1);
    Ok(())
}

#[test]
fn placed_checks_the_registered_vendor_and_shares_the_relay() -> Result<()> {
    use crate::join::ProviderKind;
    use machine_link::Ledger;
    let root = tempfile::tempdir()?;
    let (mut route, db) = fixture(root.path())?;
    Joined::install_events(&db)?;
    db.write_with(|tx|{
 for (session,digest) in [("n-a","google"),("n-b","codex")] {
 let reg=json!({"scope":"scope","owner":{"Agent":"creator"},"provider":"codex","digest":digest,"creation":"setup"});
 tx.execute("INSERT INTO service_sessions VALUES(?,?)",(session,serde_json::to_vec(&reg)?))?;
 }
 Ok(())
 })?;
    route.service = route
        .service
        .with_provider_kinds([
            ("google".into(), ProviderKind::Antigravity),
            ("codex".into(), ProviderKind::Codex),
        ])
        .with_execution(crate::execution::Target {
            service: "service".into(),
            worker: "node".into(),
            code: "code".into(),
            workspace: "project".into(),
            source_path: "/project".into(),
            executor_digest: format!("sha256:{}", "a".repeat(64)),
            worker_service: None,
        })?;
    let adapter = super::super::Adapter {
        shared: Vec::new(),
        original: "scope".into(),
        machine: "node".into(),
        db,
        auth: route.authority.clone(),
        execution: route.service.execution.clone(),
        routes: [("scope".into(), route)].into(),
    };
    assert_eq!(
        adapter.plugin_vendor("n-a").unwrap(),
        Some(machine_link::Vendor::Google)
    );
    assert!(adapter.execution().unwrap().code_only("code"));
    let mut launch = machine_wire::StartSession {
        session_id: "n-b".into(),
        provider: "codex".into(),
        ..Default::default()
    };
    // Offline code Machine must not fall back to an unbound local launch.
    assert!(adapter.place("node", &mut launch).is_err());
    Ok(())
}

#[test]
fn cancel_adoption_allows_corrected_generation_with_same_id() -> Result<()> {
    for restart in [false, true] {
        let root = tempfile::tempdir()?;
        let (mut route, mut db) = fixture(root.path())?;
        let sent = RefCell::new(Vec::new());
        let send = |out| {
            sent.borrow_mut().push(serde_json::to_value(out).unwrap());
            true
        };
        let adopt = |generation| json!({"tag":"adopt","account_id":UUID,"request_id":"first","generation":generation});
        op(&route, adopt(9), &send)?;
        let old = sent.borrow()[0]["request_id"].clone();
        event(
            &route,
            json!({"event":"native_profile_observed","request_id":old,"profile":null}),
        )?;
        assert!(op(&route, adopt(7), &send).is_err());
        if restart {
            drop((route, db));
            (route, db) = fixture(root.path())?;
        }
        let cancel = json!({"tag":"cancel_login","request_id":"first"});
        let login = route.login().unwrap();
        assert!(
            login
                .operate(
                    &route,
                    serde_json::from_value(cancel.clone())?,
                    "other",
                    true,
                    &send
                )
                .is_err()
        );
        assert_eq!(op(&route, cancel.clone(), &send)?.state, "cancelled");
        assert_eq!(sent.borrow().len(), 1);
        if restart {
            drop((route, db));
            route = fixture(root.path())?.0;
        }
        route.login().unwrap().reconnect(&send)?;
        assert_eq!(sent.borrow().len(), 1);
        op(&route, adopt(7), &send)?;
        let mut proof = profile(&route);
        proof["generation"] = json!(7);
        let observed = |id: Value| {
            event(
                &route,
                json!({"event":"native_profile_observed","request_id":id,"profile":proof}),
            )
        };
        assert!(observed(old).is_err());
        assert_eq!(route.login().unwrap().current(), None);
        observed(sent.borrow()[1]["request_id"].clone())?;
        assert_eq!(op(&route, cancel, &send)?.state, "completed");
        assert_eq!(route.login().unwrap().current(), Some(7));
        assert_eq!(sent.borrow().len(), 2);
    }
    Ok(())
}

#[test]
fn cancel_adoption_offline_allows_new_login_after_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    {
        let (route, _db) = fixture(root.path())?;
        op(
            &route,
            json!({"tag":"adopt","account_id":UUID,"request_id":"mistyped","generation":9}),
            &|_| true,
        )?;
        let login = route.login().unwrap();
        login.disconnected();
        let cancel = serde_json::from_value(json!({"tag":"cancel_login","request_id":"mistyped"}))?;
        let view = login.operate(&route, cancel, "person:owner", false, &|_| {
            panic!("unexpected Machine command")
        })?;
        assert_eq!(view.unwrap().state, "cancelled");
    }
    let (route, _db) = fixture(root.path())?;
    let view = op(&route, begin(), &|out| {
        matches!(out, Out::BeginNativeLogin { .. })
    })?;
    assert_eq!(view.state, "sent");
    assert_eq!(view.generation, 1);
    Ok(())
}

#[test]
fn unsupported_google_address_explains_the_refusal_through_status_polls() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, _) = provider_fixture(root.path(), "antigravity")?;
    op(&route, begin(), &|_| true)?;
    event(
        &route,
        challenge(
            "https://accounts.google.com/other?state=private",
            now() + 30000,
        ),
    )?;
    let query = RefCell::new(String::new());
    for _ in 0..2 {
        let status = op(&route, json!({"tag":"login_status"}), &|frame| {
            let Out::QueryNativeProfile { request_id, .. } = frame else {
                panic!("expected only a query")
            };
            query.replace(request_id);
            true
        })?;
        assert!(status.verification_url.is_none() && status.input_required.is_none());
        assert_eq!(
            status.detail.as_deref(),
            Some("Unrecognized Google sign-in address. Cancel this sign-in.")
        );
        assert!(op(&route, code(), &|_| panic!("unexpected code")).is_err());
        event(
            &route,
            json!({"event":"native_profile_observed","request_id":query.borrow().clone(),"profile":null}),
        )?;
    }
    Ok(())
}

#[test]
fn local_google_adoption_can_be_checked_and_cancelled_only_by_its_requester() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, _db) = provider_fixture(root.path(), "antigravity")?;
    let login = route.login().unwrap();
    let local = |cmd: Value| {
        login.operate(
            &route,
            serde_json::from_value(cmd)?,
            "local",
            false,
            &|_| panic!("offline"),
        )
    };
    let status = json!({"tag":"login_status","request_id":"first"});
    let cancel = json!({"tag":"cancel_login","request_id":"first"});
    let adopt = json!({"tag":"adopt","account_id":UUID,"request_id":"first","generation":1});
    login.operate(
        &route,
        serde_json::from_value(adopt)?,
        "local",
        true,
        &|_| true,
    )?;
    assert!(op(&route, status.clone(), &|_| true).is_err());
    assert!(op(&route, cancel.clone(), &|_| true).is_err());
    assert!(local(code()).is_err());
    assert!(local(status)?.is_some());
    assert_eq!(local(cancel)?.unwrap().state, "cancelled");
    assert!(local(begin()).is_err());
    Ok(())
}

#[test]
fn relay_worker_also_accepts_antigravity() -> Result<()> {
    use machine_link::Ledger;
    let root = tempfile::tempdir()?;
    let (mut route, db) = provider_fixture(root.path(), "antigravity")?;
    Joined::install_events(&db)?;
    db.write_with(|tx|{
        let reg=json!({"scope":"scope","owner":{"Agent":"creator"},"provider":"antigravity","digest":"google","creation":"setup"});
        tx.execute("INSERT INTO service_sessions VALUES('n-google',?)",[serde_json::to_vec(&reg)?])?;
        Ok(())
    })?;
    let target = crate::execution::Target {
        service: "service".into(),
        worker: "node".into(),
        code: "code".into(),
        workspace: "project".into(),
        source_path: "/project".into(),
        executor_digest: format!("sha256:{}", "a".repeat(64)),
        worker_service: None,
    };
    let mut shared = None;
    let _codex = Joined::new(db.clone(), Arc::default(), "codex".into()).attach_execution(
        &target,
        "node",
        "codex",
        &mut shared,
    )?;
    route.service = route
        .service
        .with_provider_kinds([("google".into(), crate::join::ProviderKind::Antigravity)])
        .attach_execution(&target, "node", "antigravity", &mut shared)?;
    let adapter = super::super::Adapter {
        shared: Vec::new(),
        original: "scope".into(),
        machine: "node".into(),
        db,
        auth: route.authority.clone(),
        execution: shared,
        routes: [("scope".into(), route)].into(),
    };
    let mut launch = machine_wire::StartSession {
        session_id: "n-google".into(),
        provider: "antigravity".into(),
        provider_account_id: serde_json::from_value(json!(UUID))?,
        ..Default::default()
    };
    assert!(adapter.place("node", &mut launch).is_ok());
    assert!(launch.execution_binding.is_none());
    let session = machine_link::Session {
        account: "scope".into(),
        epoch: 1,
        worker: None,
        launch,
    };
    assert!(adapter.execution().is_some());
    assert!(adapter.session_execution(&session).unwrap().is_none());
    assert_eq!(
        adapter.plugin_vendor("n-google").unwrap(),
        Some(machine_link::Vendor::Google)
    );
    Ok(())
}

#[test]
fn settings_logout_once_and_only_matching_cleanup_confirms() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("allow-logout"), "")?;
    let (route, db) = fixture(root.path())?;
    op(&route, begin(), &|_| true)?;
    event(
        &route,
        json!({"event":"native_profile_completed","profile":profile(&route)}),
    )?;
    let logout =
        |generation| json!({"tag":"logout","operation":"logout-test","generation":generation});
    assert!(op(&route, logout(2), &|_| panic!()).is_err());
    let sent = RefCell::new(None);
    let login = route.login().unwrap();
    login.operate(
        &route,
        serde_json::from_value(logout(1))?,
        "person:owner",
        true,
        &|f| {
            sent.replace(Some(serde_json::to_value(f).unwrap()));
            true
        },
    )?;
    assert!(login.current().is_none());
    let frame = sent.into_inner().unwrap();
    drop(route);
    drop(db);
    let (route, _) = fixture(root.path())?;
    assert!(route.login().unwrap().current().is_none());
    assert!(op(&route, logout(1), &|_| panic!()).is_err());
    assert!(
        op(
            &route,
            json!({"tag":"begin_login","operation":"second"}),
            &|_| panic!()
        )
        .is_err()
    );
    let mut answer = json!({"event":"native_logout_observed","request_id":"logout-test","observation":{"request":frame["logout"],"succeeded":true,"profile_cleaned":true,"process_trees_exited":false}});
    event(&route, answer.clone())?;
    assert!(route.login().unwrap().status()?.2);
    answer["observation"]["process_trees_exited"] = json!(true);
    event(&route, answer)?;
    assert!(!route.login().unwrap().status()?.2);
    Ok(())
}

#[test]
fn gateway_launch_pins_the_worker_cache_policy() -> Result<()> {
    let request = machine_link::Request {
        attempt: actor_contract::Attempt {
            session: "n-test".into(),
            epoch: 1,
            attempt_id: "start".into(),
            number: 1,
        },
        action: machine_link::Action::Start,
    };
    for (provider, expected) in [
        ("codex-deepseek", Some(false)),
        ("deepseek-harness", Some(false)),
        ("matrix-pi-deepseek", Some(false)),
        ("grok", None),
        ("codex", None),
    ] {
        let root = tempfile::tempdir()?;
        let (route, _db) = provider_fixture(root.path(), provider)?;
        let binding = route.account.unwrap().binding("scope", &request);
        assert_eq!(binding.launch.cache_protection, expected, "{provider}");
    }
    Ok(())
}

// Observe the command after the Machine link has checked and encoded it.
// A sender that only serializes the enum misses provider admission failures.
fn login_delivery() -> impl Fn(Out) -> Value {
    delivery(false)
}
fn google_profile(provider: &str, method: &str) -> machine_wire::NativeProfileReceipt {
    serde_json::from_value(
        json!({"provider_id":provider,"account_id":UUID,"generation":1,
        "request_id":"first","provider_version":"1","generation_digest":"a","method":method,
        "auth_contract_fingerprint":"native",
        "identity":{"authority":"example","subject":"someone","tenant":null}}),
    )
    .unwrap()
}
fn google_line(
    google: bool,
) -> (
    machine_link::Link<machine_fake::Store>,
    machine_fake::Machine,
    machine_link::Connection,
) {
    line_of(&machine_fake::Store::default(), google, "test")
}
fn line_of(
    store: &machine_fake::Store,
    google: bool,
    id: &str,
) -> (
    machine_link::Link<machine_fake::Store>,
    machine_fake::Machine,
    machine_link::Connection,
) {
    let link = store.link();
    link.enroll(machine_wire::MachineEnrollRequest {
        token: "ticket".into(),
        public_key: "public".into(),
        encryption_public_key: "box".into(),
    })
    .unwrap();
    let (peer, conn) = join_line(&link, store, google, id);
    (link, peer, conn)
}
fn join_line(
    link: &machine_link::Link<machine_fake::Store>,
    store: &machine_fake::Store,
    google: bool,
    id: &str,
) -> (machine_fake::Machine, machine_link::Connection) {
    let peer = machine_fake::Machine::new(store, None);
    if google {
        peer.allow_google();
    }
    let challenge = machine_link::Challenge {
        id: id.into(),
        nonce: id.into(),
        expires_at_ms: 100,
    };
    let conn = link.connect(peer.clone(), challenge, 0).unwrap();
    let hello = json!({"type":"hello","hello":{
        "machine_id":"node","display_name":"test","platform":"linux","arch":"fixture",
        "connection_mode":"outbound_tls","min_protocol":1,"max_protocol":81,
        "components":[],"plugins":[],"workspace_identities":[],"workspaces":[],
        "capacity":{"max_sessions":2,"draining":false},
        "min_runtime_protocol":1,"max_runtime_protocol":13,"host_build":"0.1.0",
        "challenge_id":id,"challenge_signature":format!("fake-{id}"),"encryption_public_key":"box"
    }});
    let inventory = json!({"type":"runtime","frame":{
        "type":"welcome","protocol":13,"controller_epoch":1,"workers":[]
    }});
    peer.deliver(link, conn, &hello.to_string(), 1).unwrap();
    peer.deliver(link, conn, &inventory.to_string(), 2).unwrap();
    (peer, conn)
}
fn delivery(google: bool) -> impl Fn(Out) -> Value {
    let (link, peer, conn) = google_line(google);
    move |command| {
        let before = peer.sent().len();
        match command {
            Out::CollectNativeUsage {
                request_id,
                profile,
            } => link.read_limits(conn, request_id, profile, |send| Some(send())),
            command => link.login(conn, command),
        }
        .unwrap();
        let sent = peer.sent();
        assert_eq!(sent.len(), before + 1);
        assert_eq!(sent[before]["type"], "command");
        sent[before]["command"].clone()
    }
}

#[test]
fn portable_key_requires_one_current_receipt() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    for provider in [
        "matrix-pi-anthropic",
        "matrix-pi-openai",
        "codex-deepseek",
        "deepseek-harness",
        "matrix-pi-deepseek",
    ] {
        let root = tempfile::tempdir()?;
        let (route, _db) = provider_fixture(root.path(), provider)?;
        let login = route.login().unwrap();
        assert!(route.service.person_only_account(provider));
        assert!(op(&route, begin(), &|_| panic!()).is_err());
        login.recipient(Some(&STANDARD.encode([7; 32])));
        if provider == "matrix-pi-anthropic" {
            // No new login, even with a recipient, in either build.
            for command in [begin(), code()] {
                let result = op(&route, command, &|_| panic!("unexpected write"));
                assert_eq!(result.err().unwrap().to_string(), "only the existing login");
            }
            assert_eq!(login.current(), None);
            continue;
        }
        assert_eq!(
            op(&route, begin(), &|_| panic!())?.input_required,
            Some(true)
        );
        let frames = RefCell::new(Vec::new());
        let deliver = login_delivery();
        let send = |f| {
            let frame = match provider {
                "codex-deepseek" | "deepseek-harness" | "matrix-pi-deepseek" => deliver(f),
                _ => serde_json::to_value(f).unwrap(),
            };
            frames.borrow_mut().push(frame);
            true
        };
        let v = op(&route, code(), &send)?;
        assert!(v.input_required.is_none());
        assert!(op(&route, code(), &send).is_err());
        assert_eq!(frames.borrow().len(), 1);
        let frame = &frames.borrow()[0];
        assert_eq!(frame["command"], "apply_provider_auth");
        assert!(!frame.to_string().contains("synthetic-answer"));
        let mut receipt = json!({"event":"provider_auth_receipt","request_id":frame["request_id"],"provider_id":provider,"account_id":UUID,"auth_generation":2,"replica_state":"current","materialization_state":"current"});
        assert!(event(&route, receipt.clone()).is_err());
        assert_eq!(login.current(), None);
        receipt["auth_generation"] = json!(1);
        event(&route, receipt)?;
        assert_eq!(login.current(), Some(1));
        for entry in fs::read_dir(root.path())? {
            let path = entry?.path();
            if path.is_file() {
                let data = fs::read(path)?;
                for s in [
                    "synthetic-answer".to_string(),
                    STANDARD.encode("synthetic-answer"),
                ] {
                    assert!(!data.windows(s.len()).any(|w| w == s.as_bytes()));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn device_login_requires_person_matching_code_cleanup_and_application() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let root = tempfile::tempdir()?;
    let (route, _db) = provider_fixture(root.path(), "grok")?;
    let login = route.login().unwrap();
    login.recipient(Some(&STANDARD.encode([7; 32])));
    let frames = RefCell::new(Vec::new());
    let deliver = login_delivery();
    let send = |f| {
        frames.borrow_mut().push(deliver(f));
        true
    };
    assert!(
        login
            .operate(
                &route,
                serde_json::from_value(begin())?,
                "local",
                true,
                &send
            )
            .is_err()
    );
    op(&route, begin(), &send)?;
    let receive = |value: Value| -> Result<()> {
        let raw = json!({"type":"event","event":value}).to_string();
        let MachineFrame::Event { event } =
            machine_wire::decode(&raw).map_err(|_| anyhow::anyhow!("decode"))?
        else {
            unreachable!()
        };
        login.receive(&route, &event, &raw, &send)
    };
    assert_eq!(frames.borrow()[0]["auth_method"], "xai-subscription");
    let challenge = |code: &str| json!({"event":"login_challenge","request_id":"first","provider":"grok","verification_url":format!("https://accounts.x.ai/oauth2/device?user_code={code}"),"user_code":"FAKE","input_required":false,"secret_input":false,"expires_at_ms":now()+30000});
    assert!(receive(challenge("other")).is_err());
    receive(challenge("FAKE"))?;
    assert_eq!(
        op(&route, json!({"tag":"login_status"}), &send)?
            .user_code
            .as_deref(),
        Some("FAKE")
    );
    let b = &login.binding;
    let candidate = json!({"event":"service_auth_candidate","request_id":"first","provider_id":"grok","account_id":UUID,"auth_method":"xai-subscription","provider_version":b.provider_version,"generation_digest":b.generation_digest,"auth_contract_fingerprint":"native","portable_schema":"grok-auth-v1","bundle":{"auth_json":STANDARD.encode("fixture")}});
    assert!(receive(candidate.clone()).is_err());
    let mut candidate = candidate;
    candidate["native_identity"] = json!({"authority":"x-ai","subject":"user","tenant":"team"});
    receive(candidate.clone())?;
    receive(candidate)?;
    assert_eq!(frames.borrow().len(), 2);
    assert_eq!(
        frames.borrow()[1]["command"],
        "finalize_provider_auth_candidate"
    );
    assert_eq!(frames.borrow()[1]["auth_method"], "xai-subscription");
    let id = frames.borrow()[1]["request_id"].clone();
    receive(json!({"event":"command_result","accepted":true,"request_id":id}))?;
    assert_eq!(frames.borrow()[2]["command"], "apply_provider_auth");
    let program: Value =
        serde_json::from_str(include_str!("../../../../../plugins/grok/program.json"))?;
    assert_eq!(
        frames.borrow()[2]["envelope"]["auth_contract_fingerprint"],
        program["portable_fingerprint"]
    );
    assert_eq!(login.current(), None);
    let id = frames.borrow()[2]["request_id"].clone();
    receive(
        json!({"event":"provider_auth_receipt","request_id":id,"provider_id":"grok","account_id":UUID,"auth_generation":1,"replica_state":"current","materialization_state":"current"}),
    )?;
    assert_eq!(login.current(), Some(1));
    assert!(login.records.check_identity("different").is_err());
    Ok(())
}

#[test]
fn automation_requires_both_codex_and_subscription() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (route, _) = fixture(root.path())?;
    let login = route.login().unwrap();
    assert!(login.automation_subscription());
    let mut binding = login.binding.clone();
    for provider in [
        "codex",
        "claude-code",
        "matrix-pi-openai",
        "codex-deepseek",
        "unknown",
    ] {
        for method in ["chatgpt-subscription", "api-key", ""] {
            binding.provider = provider.into();
            binding.method = method.into();
            assert_eq!(
                binding.automation_subscription(),
                provider == "codex" && method == "chatgpt-subscription"
            );
        }
    }
    Ok(())
}

/// The whole way of an account that moves, without a Machine. In an ordinary
/// build it ends at its first step.
#[test]
fn a_moved_account_opens_only_after_the_record_and_by_a_person() -> Result<()> {
    use super::super::protected;
    use axum::http::StatusCode as Code;
    use machine_link::Action;
    let root = tempfile::tempdir()?;
    let (version, digest) = native::named(root.path(), "claude-code")?;
    let mut policy: ac::Policy = serde_json::from_str(include_str!(
        "../../../../../host/accounts/claude-code.json"
    ))?;
    policy.places.insert(settings::place());
    let mut a: Account = serde_json::from_value(json!({
        "policy":policy,"place":settings::place(),
        "plugin":serde_json::from_str::<Value>(include_str!("../../../../../plugins/claude-code/account.json"))?,
        "provider_policy":root.path().join("grant"),"provider_directory":root.path(),
        "auth_contract_fingerprint":"native","admitted":true,"claude_handover":1,"provider":"claude-code",
        "provider_account_id":UUID,"provider_version":version,"provider_generation_digest":digest,
        "generation":"build","cwd":"/"}))?;
    protected::policy(&a.policy)?;
    a.policy = a.effective()?;
    let db = Journal::create(&root.path().join("ledger"), &root.path().join("witness"))?;
    let login = Login::open(&a, db.clone(), "scope");
    if !cfg!(feature = "claude-open") {
        assert!(login.is_err());
        return Ok(());
    }
    let login = Arc::new(login?);
    Joined::install_events(&db)?;
    let registration = json!({"owner":{"Person":"owner"},"provider":"claude-code","digest":"digest","creation":"one"});
    db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_sessions VALUES('n-a',?)",
            [serde_json::to_vec(&registration)?],
        )?;
        Ok(())
    })?;
    let time = Time::new();
    let auth = Arc::new(Authority::new(
        Login::store(db.clone(), std::iter::once(login.as_ref())),
        time.clone(),
    ));
    let policy = a.policy.clone();
    auth.open("scope", policy.clone(), &[], None).unwrap();
    auth.admission("scope", Some(true)).unwrap();
    login.inventory(&[serde_json::from_value(json!({"plugin_id":"claude-code","plugin_version":a.provider_version,
        "plugin_kind":"agent_provider","generation_digest":a.provider_generation_digest,"contract_fingerprint":"contract",
        "state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"}))?]);
    a.native = Some(login.clone());
    let (_keep, stop) = tokio::sync::watch::channel(false);
    let route = RefCell::new(Route {
        announced: Default::default(),
        machine: "node".into(),
        scope: "scope".into(),
        service: Joined::new(db.clone(), Arc::default(), "scope".into()),
        guard: Guard { stop },
        time: time.clone(),
        account: Some(Arc::new(a)),
        authority: auth,
        places: Arc::default(),
    });
    let frames = RefCell::new(Vec::new());
    let send = |f| {
        frames.borrow_mut().push(serde_json::to_value(f).unwrap());
        true
    };
    let stopped = std::cell::Cell::new(false);
    let tell = |who: &str, cmd: Value| {
        let route = route.borrow();
        route.operate(
            who,
            serde_json::from_value(cmd).unwrap(),
            stopped.get(),
            |cmd| {
                let login = route.login().unwrap();
                login.operate(&route, cmd, who, true, &send)
            },
        )
    };
    let number = std::cell::Cell::new(1);
    let generation = std::cell::Cell::new(4);
    // As the import tool does while the service is stopped.
    let import = |machine: &str, version: &str| {
        use ac::Store;
        let taken = db.take("scope").unwrap();
        let mut state = ac::State::read(&taken.state.unwrap()).unwrap();
        state.import_gate = Some(ac::ImportGate::Prepared);
        state.imported = Some(ac::Import {
            evidence: "a".repeat(64),
            number: number.get(),
            provider: "claude-code".into(),
            account: UUID.into(),
            machine: machine.into(),
            generation: generation.get(),
            request: if generation.get() == 4 {
                "old"
            } else {
                "later"
            }
            .into(),
            version: version.into(),
            package: "earlier".into(),
            identity: format!(
                "{:x}",
                Sha256::digest(br#"{"authority":"example","subject":"synthetic","tenant":null}"#)
            ),
        });
        db.save("scope", taken.owner, &state.write().unwrap())
            .unwrap();
        let auth = Arc::new(Authority::new(
            Login::store(db.clone(), std::iter::once(login.as_ref())),
            time.clone(),
        ));
        auth.open("scope", policy.clone(), &[], None).unwrap();
        auth.admission("scope", Some(true)).unwrap();
        route.borrow_mut().authority = auth;
    };
    let person = "person:owner";
    let hand = |step: Value| {
        tell(
            "local",
            json!({"tag":"handover","number":number.get(),"step":step.to_string()}),
        )
        .map(|_| ())
    };
    let open = || {
        use {crate::join::MachineRoute, machine_link::Request};
        route
            .borrow()
            .guard(&Request {
                attempt: actor_contract::Attempt {
                    session: "n-a".into(),
                    epoch: 1,
                    attempt_id: "one".into(),
                    number: 1,
                },
                action: Action::Start,
            })
            .is_ok()
    };
    let adopt = json!({"tag":"adopt","account_id":UUID,"generation":4,"request_id":"old"});
    assert!(!open());
    let own = json!({"tag":"open","number":1,"approval":"yes"});
    assert_eq!(tell(person, own.clone()).err(), Some(Code::FORBIDDEN));
    assert_eq!(tell(person, adopt.clone()).err(), Some(Code::CONFLICT));
    assert_eq!(
        hand(json!({"step":"disabled","proof":"done"})),
        Err(Code::BAD_REQUEST)
    );
    // No later step stands without the ones before it.
    assert_eq!(hand(json!({"step":"enabled"})), Err(Code::BAD_REQUEST));
    let proof = format!("cutover:{}", "a".repeat(64));
    hand(json!({"step":"disabled","proof":proof})).unwrap();
    hand(json!({"step":"turns_ended","proof":"reviewed"})).unwrap();
    let items = json!([{"session":"s","id":"flight:turn-one"}]);
    hand(json!({"step":"uncertain","items":items})).unwrap();
    assert_eq!(
        hand(json!({"step":"recorded","carried":{"holds":[]}})),
        Err(Code::BAD_REQUEST)
    );
    assert_eq!(tell(person, adopt.clone()).err(), Some(Code::CONFLICT));
    // The word alone, or the import of another Machine, records nothing.
    let recorded = json!({"step":"recorded","carried":{}});
    assert_eq!(hand(recorded.clone()), Err(Code::BAD_REQUEST));
    import("elsewhere", "0");
    assert_eq!(hand(recorded.clone()), Err(Code::BAD_REQUEST));
    import(&settings::place().machine, "0");
    hand(recorded).unwrap();
    assert!(!open());
    hand(json!({"step":"enabled"})).unwrap();
    assert!(!open(), "every restriction still holds");
    for cmd in [
        begin(),
        json!({"tag":"submit_login_code","request_id":"old","code":"x"}),
    ] {
        assert_eq!(tell(person, cmd).err(), Some(Code::CONFLICT));
    }
    for (generation, request) in [(3, "old"), (4, "another")] {
        let other =
            json!({"tag":"adopt","account_id":UUID,"generation":generation,"request_id":request});
        assert_eq!(tell(person, other).err(), Some(Code::CONFLICT));
    }
    assert!(frames.borrow().is_empty());
    tell(person, adopt).unwrap();
    let query = frames.borrow()[0].clone();
    assert_eq!(query["command"], "query_native_profile");
    let a = route.borrow().account.clone().unwrap();
    let observed = |method: &str, version: &str, digest: &str, subject: &str| {
        json!({"event":"native_profile_observed","request_id":query["request_id"],"profile":{
            "provider_id":"claude-code","account_id":UUID,"generation":4,"request_id":"old",
            "provider_version":version,"generation_digest":digest,
            "method":method,"auth_contract_fingerprint":"native",
            "identity":{"authority":"example","subject":subject,"tenant":null}}})
    };
    // The receipt names the package of that sign-in, not of this release.
    let (now, digest) = (&a.provider_version, &a.provider_generation_digest);
    for other in [
        observed("api-key", "0", "earlier", "synthetic"),
        observed("claude-subscription", now, digest, "synthetic"),
        observed("claude-subscription", "0", "earlier", "somebody"),
    ] {
        assert!(event(&route.borrow(), other).is_err());
        assert!(!open());
    }
    event(
        &route.borrow(),
        observed("claude-subscription", "0", "earlier", "synthetic"),
    )?;
    let view = tell("local", json!({"tag":"status"})).unwrap();
    assert!(view.login_confirmed && !view.holds.is_empty());
    assert!(!open());
    let (earlier, holds): (Vec<_>, Vec<_>) = view
        .holds
        .into_iter()
        .partition(|hold| hold.id.starts_with("earlier-"));
    for hold in holds {
        let release = json!({"tag":"release","id":hold.id,"reason":hold.reason});
        assert_eq!(
            tell("local", release.clone()).err(),
            Some(Code::FORBIDDEN),
            "only a signed-in person"
        );
        tell(person, release).unwrap();
    }
    assert!(open());
    // Any refusal closes it again, and only a person opens it.
    route
        .borrow()
        .authority
        .signal(
            "scope",
            ac::Signal {
                name: "never seen".into(),
                group: None,
                login: None,
                for_ms: None,
            },
        )
        .unwrap();
    assert!(!open());
    // Back only from a closed account, a stopped Machine and proven ends.
    let back = json!({"step":"given_back"});
    let run = |sql: &str| db.write_with(|tx| Ok(tx.execute_batch(sql)?));
    let admitted = |value: bool| {
        let mut route = route.borrow_mut();
        Arc::make_mut(route.account.as_mut().unwrap()).admitted = value;
    };
    // Each rule alone. First, nobody looked at what the first service left open.
    stopped.set(true);
    admitted(false);
    assert_eq!(hand(back.clone()), Err(Code::CONFLICT), "unsettled import");
    let [open] = &earlier[..] else {
        panic!("one earlier prompt")
    };
    assert!(open.releasable && open.reason.contains("flight:turn-one"));
    let settle = json!({"tag":"release","id":open.id,"reason":open.reason});
    assert_eq!(
        tell("local", settle.clone()).err(),
        Some(Code::FORBIDDEN),
        "only a signed-in person"
    );
    assert_eq!(hand(back.clone()), Err(Code::CONFLICT));
    let view = tell(person, settle.clone()).unwrap();
    assert!(!view.holds.iter().any(|hold| hold.id == open.id));
    assert_eq!(tell(person, settle).err(), Some(Code::CONFLICT), "once");
    admitted(true);
    assert_eq!(hand(back.clone()), Err(Code::CONFLICT), "still open");
    admitted(false);
    route
        .borrow()
        .authority
        .admission("scope", Some(false))
        .unwrap();
    let sealed = tell("local", json!({"tag":"status"})).unwrap();
    assert_eq!(sealed.import_gate.as_deref(), Some("sealed"));
    assert_eq!(sealed.handover, Some(number.get()));
    let page = tell(person, json!({"tag":"status"})).unwrap();
    assert!(page.handover.is_none() && page.import_gate.is_none());
    stopped.set(false);
    assert_eq!(hand(back.clone()), Err(Code::CONFLICT), "Machine runs");
    stopped.set(true);
    run("INSERT INTO service_runs(session,revision,epoch,worker) VALUES('n-a',1,1,'w')")?;
    assert_eq!(hand(back.clone()), Err(Code::CONFLICT), "no proven exit");
    run("UPDATE service_runs SET exited=1")?;
    hand(back).unwrap();
    let state = route.borrow().authority.state("scope").unwrap();
    assert_eq!(state.imported, None);
    // The way back takes the login with it.
    let view = tell("local", json!({"tag":"status"})).unwrap();
    assert!(view.owner == "old" && !view.login_confirmed);
    assert_eq!(frames.borrow().len(), 1, "one read, no login");

    // Later handovers. The same sign-in counts again only when each step is
    // complete, and only when the Machine confirms it anew.
    let adopt = |request: &str| json!({"tag":"adopt","account_id":UUID,"generation":generation.get(),"request_id":request});
    let hash = "a".repeat(64);
    let confirmed = || {
        tell("local", json!({"tag":"status"}))
            .unwrap()
            .login_confirmed
    };
    let answer = |request: &str, subject: &str| {
        let asked = frames.borrow().last().unwrap()["request_id"].clone();
        let seen = json!({"event":"native_profile_observed","request_id":asked,"profile":{
            "provider_id":"claude-code","account_id":UUID,"generation":generation.get(),"request_id":request,
            "provider_version":"0","generation_digest":"earlier","method":"claude-subscription",
            "auth_contract_fingerprint":"native",
            "identity":{"authority":"example","subject":subject,"tenant":null}}});
        event(&route.borrow(), seen)
    };
    for (turn, wanted, request) in [(2, 4, "old"), (3, 4, "old"), (4, 5, "later")] {
        let asked = frames.borrow().len();
        assert_eq!(tell("local", adopt("old")).err(), Some(Code::CONFLICT));
        number.set(turn);
        Arc::make_mut(route.borrow_mut().account.as_mut().unwrap()).claude_handover = Some(turn);
        generation.set(wanted);
        for step in [
            json!({"step":"disabled","proof":format!("cutover:{hash}")}),
            json!({"step":"turns_ended","proof":"reviewed"}),
            json!({"step":"uncertain","items":[]}),
        ] {
            hand(step).unwrap();
            assert_eq!(tell("local", adopt(request)).err(), Some(Code::CONFLICT));
        }
        import(&settings::place().machine, "0");
        hand(json!({"step":"recorded","carried":{}})).unwrap();
        assert_eq!(tell("local", adopt(request)).err(), Some(Code::CONFLICT));
        hand(json!({"step":"enabled"})).unwrap();
        assert_eq!(frames.borrow().len(), asked, "nothing asked before");
        assert!(!confirmed());
        let view = tell("local", adopt(request)).unwrap();
        assert_eq!(view.login.unwrap().state, "sending");
        assert!(!confirmed(), "a receipt of before is no proof");
        assert!(answer(request, "somebody").is_err());
        assert!(!confirmed());
        if turn == 2 {
            // Taken back and asked again. It stays the same sign-in.
            let cancel = json!({"tag":"cancel_login","request_id":request});
            tell("local", cancel).unwrap();
            assert!(!confirmed());
            tell("local", adopt(request)).unwrap();
        }
        answer(request, "synthetic")?;
        assert!(confirmed());
        let view = tell("local", adopt(request)).unwrap();
        assert_eq!(view.login.unwrap().state, "completed");
        for query in &frames.borrow()[asked..] {
            assert_eq!(query["command"], "query_native_profile", "no login");
        }
        hand(json!({"step":"given_back"})).unwrap();
        assert!(!confirmed());
    }
    Ok(())
}

#[test]
fn sidebar_disconnect_clears_reports_and_announces_each_row_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (route, db) = fixture(dir.path())?;
    Joined::install_events(&db)?;
    route.service.check_sidebar_disconnect(route.journal());
    Ok(())
}

#[cfg(feature = "claude-open")]
#[test]
fn fresh_subscription_requires_own_login_and_bound_browser_evidence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut route, _) = provider_fixture(root.path(), "claude-code")?;
    let frames = RefCell::new(Vec::new());
    let send = |frame| {
        frames
            .borrow_mut()
            .push(serde_json::to_value(frame).unwrap());
        true
    };
    assert!(op(&route, begin(), &send).is_err());
    let account = route.account.as_ref().unwrap();
    let (_keep, stop) = tokio::sync::watch::channel(false);
    route.guard = Guard { stop };
    let open = |who: &str, approval: &str| {
        route.operate(
            who,
            serde_json::from_value(json!({"tag":"open","number":1,"approval":approval})).unwrap(),
            false,
            |_| unreachable!(),
        )
    };
    assert!(open("local", "unrelated").is_err());
    assert!(open("person:owner", &protected::approval(account)).is_err());
    open("local", &protected::approval(account)).unwrap();
    assert!(
        op(
            &route,
            json!({"tag":"adopt","account_id":UUID,"generation":1,"request_id":"old"}),
            &send
        )
        .is_err()
    );
    let reset = route.login().unwrap().resetting()?;
    assert!(op(&route, begin(), &send).is_err());
    drop(reset);
    assert!(op(&route, begin(), &send).is_err());
    let login = route.login().unwrap();
    let _retry = login.resetting()?;
    login.reset_confirmed()?;
    drop(_retry);
    assert_eq!(op(&route, begin(), &send)?.state, "sent");
    assert!(route.login().unwrap().resetting().is_err());
    assert_eq!(frames.borrow()[0]["command"], "begin_native_login");
    let challenge = |url: &str| json!({"event":"login_challenge","request_id":"first","provider":"claude-code","verification_url":url,"input_required":true,"secret_input":false,"expires_at_ms":now()+30000});
    let code = json!({"tag":"submit_login_code","request_id":"first","code":"synthetic"});
    event(
        &route,
        challenge("https://claude.ai.invalid/oauth/authorize?state=x"),
    )?;
    assert!(op(&route, code.clone(), &send).is_err());
    event(
        &route,
        challenge("https://claude.ai/oauth/authorize?state=x"),
    )?;
    op(&route, code.clone(), &send)?;
    assert!(op(&route, code, &send).is_err());
    let mut evidence = profile(&route);
    evidence["provider_id"] = json!("claude-code");
    evidence["method"] = json!("claude-subscription");
    event(
        &route,
        json!({"event":"native_profile_completed","profile":evidence}),
    )?;
    assert_eq!(route.login().unwrap().current(), Some(1));
    let state = route.authority.state("scope").unwrap();
    assert!(protected::moved(route.account.as_ref().unwrap(), &state));
    let account = Arc::make_mut(route.account.as_mut().unwrap());
    let machine = account.place.machine.clone();
    account.place.machine.push_str("-other");
    assert!(!protected::independent(account, &state));
    account.place.machine = machine;
    account.claude_handover = Some(1);
    assert!(!protected::moved(account, &state));
    Ok(())
}

#[cfg(feature = "claude-open")]
#[test]
fn fresh_subscriptions_cannot_claim_the_same_identity() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut route, db) = provider_fixture(root.path(), "claude-code")?;
    let (_keep, stop) = tokio::sync::watch::channel(false);
    route.guard = Guard { stop };
    let account = route.account.as_ref().unwrap();
    route
        .operate(
            "local",
            serde_json::from_value(
                json!({"tag":"open","number":1,"approval":protected::approval(account)}),
            )?,
            false,
            |_| unreachable!(),
        )
        .unwrap();
    op(&route, begin(), &|_| true)?;
    let mut evidence = profile(&route);
    evidence["provider_id"] = json!("claude-code");
    evidence["method"] = json!("claude-subscription");
    let login = route.login().unwrap();
    let reply = json!({"event":"native_profile_completed","profile":evidence});
    let raw = json!({"type":"event","event":reply}).to_string();
    let proof = login
        .native(&login.records.read(None)?.unwrap())?
        .track(route.machine.clone(), "native".into())
        .map_err(anyhow::Error::msg)?;
    let identity = proof
        .evidence(&route.machine, raw.as_bytes(), None)
        .map_err(anyhow::Error::msg)?;
    let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&identity)?));
    db.write_with(|tx| {
        tx.execute("INSERT INTO native_logins SELECT 'other','other-request',1,binding,who,created,'completed',? FROM native_logins WHERE scope='scope'",[hash])?;
        Ok(())
    })?;
    event(&route, reply)?;
    assert_eq!(login.current(), None);
    assert!(route.authority.state("scope").unwrap().logins.is_empty());
    let status = op(&route, json!({"tag":"login_status"}), &|_| false)?;
    assert_eq!(status.state, "failed");
    assert!(status.detail.unwrap().contains("identity conflicts"));
    drop(login.resetting()?);
    login.reset_confirmed()?;
    assert_eq!(
        op(
            &route,
            json!({"tag":"begin_login","operation":"second"}),
            &|_| true
        )?
        .generation,
        2
    );
    Ok(())
}
