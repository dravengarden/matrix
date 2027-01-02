//! The rules of the named accounts of the first Matrix, with two Machines on
//! one account. Every credential here is synthetic.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

const PIN: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// A package that this service knows and does not name for new work.
const OLDER: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NEAR: usize = 0;
const FAR: usize = 1;
const THIRD: usize = 2;
const TWO: [&str; 2] = ["node", "far"];

/// The subscription package with the right and the pin that open the vault.
fn package(root: &Path, provider: &str) -> Result<(Value, String)> {
    let made = native::named(root, provider)?;
    let read =
        |name: &str| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(root.join(name))?)?) };
    let write = |name: &str, value: &Value| -> Result<String> {
        let text = serde_json::to_vec(value)?;
        fs::write(root.join(name), &text)?;
        Ok(format!("sha256:{:x}", Sha256::digest(&text)))
    };
    let mut manifest = read("manifest.json")?;
    manifest["requested_rights"] = json!(["start_worker", "login", "service_login"]);
    let mut program = read("program.json")?;
    let pin = fs::read_to_string(root.join("pin")).unwrap_or(PIN.into());
    program["portable_fingerprint"] = json!(pin);
    let mut grant = read("grant")?;
    grant["manifest_sha256"] = json!(write("manifest.json", &manifest)?);
    grant["program_sha256"] = json!(write("program.json", &program)?);
    write("grant", &grant)?;
    Ok(made)
}

struct World {
    routes: Vec<Route>,
    sent: Vec<RefCell<Vec<Value>>>,
    vault: Arc<account_vault::Account>,
}

impl World {
    /// Both Machines connected. The same directory again is a restart.
    fn open(root: &Path) -> Result<Self> {
        Self::with(root, &TWO)
    }
    fn with(root: &Path, machines: &[&str]) -> Result<Self> {
        Self::placed(root, "codex", machines)
    }
    fn provider(root: &Path, provider: &str) -> Result<Self> {
        Self::placed(root, provider, &TWO)
    }
    fn placed(root: &Path, provider: &str, machines: &[&str]) -> Result<Self> {
        Self::contract(
            root,
            provider,
            machines,
            if matches!(provider, "codex" | "grok" | "antigravity") {
                "native"
            } else {
                PIN
            },
        )
    }
    fn contract(root: &Path, provider: &str, machines: &[&str], fingerprint: &str) -> Result<Self> {
        let (version, digest) = if matches!(provider, "codex" | "antigravity") {
            package(root, provider)?
        } else {
            native::named(root, provider)?
        };
        let signer = root.join("signer");
        if !signer.exists() {
            assert!(
                Child::new("ssh-keygen")
                    .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                    .arg(&signer)
                    .status()?
                    .success()
            );
        }
        let (path, witness) = (root.join("ledger"), root.join("witness"));
        let db = if path.exists() {
            Journal::open(&path, &witness)?
        } else {
            Journal::create(&path, &witness)?
        };
        let vaults = account_vault::Vault::open(root)?;
        let mut policy = settings::policy();
        policy.own_login_allowed = true;
        let places: Vec<_> = machines
            .iter()
            .map(|machine| {
                let mut place = settings::place();
                place.machine = (*machine).into();
                place
            })
            .collect();
        policy.places = places.iter().cloned().collect();
        let mut accounts = Vec::new();
        for place in places {
            accounts.push(serde_json::from_value::<Account>(json!({
                "policy":policy,"place":place,"plugin":{},"one_sign_in":"scope",
                "service_signer":signer,"provider_policy":root.join("grant"),"provider_directory":root,
                "auth_contract_fingerprint":fingerprint,"admitted":true,"provider":provider,
                "provider_account_id":UUID,"provider_version":version,
                "provider_generation_digest":digest,"generation":"build","cwd":"/"}))?);
        }
        let scopes: Vec<String> = machines
            .iter()
            .map(|machine| match *machine {
                "node" => "scope".into(),
                other => format!("scope-{other}"),
            })
            .collect();
        let near = Login::open(&accounts[NEAR], db.clone(), "scope")?;
        let shared = Arc::new(Shared::open(
            &near,
            &accounts[NEAR],
            db.clone(),
            "scope",
            Some(&vaults),
            machines.iter().map(|m| (*m).to_owned()).collect(),
            [digest.clone(), OLDER.to_owned()].into(),
        )?);
        drop(near);
        let mut logins = Vec::new();
        for (a, scope) in accounts.iter().zip(&scopes) {
            let mut login = Login::open(a, db.clone(), scope)?;
            if scope != "scope" {
                db.share(scope, "scope")?;
            }
            login.join(shared.clone(), db.clone(), scope)?;
            logins.push(login);
        }
        let time = Time::new();
        let auth = Arc::new(Authority::new(
            Login::store(db.clone(), logins.iter()),
            time.clone(),
        ));
        auth.open("scope", policy, &[], None).unwrap();
        if auth.state("scope").unwrap().owner != ac::Owner::New {
            let approval = "allowed".into();
            auth.handover("scope", 1, ac::Step::OwnLogin { approval })
                .unwrap();
        }
        auth.admission("scope", Some(true)).unwrap();
        for scope in scopes.iter().filter(|scope| *scope != "scope") {
            auth.share(scope, "scope").unwrap();
        }
        let mut routes = Vec::new();
        for ((mut a, login), scope) in accounts.into_iter().zip(logins).zip(scopes) {
            a.native = Some(Arc::new(login));
            let (_, stop) = tokio::sync::watch::channel(false);
            routes.push(Route {
                announced: Default::default(),
                machine: a.place.machine.clone(),
                service: Joined::new(db.clone(), Arc::default(), scope.clone()),
                scope,
                guard: Guard { stop },
                time: time.clone(),
                account: Some(Arc::new(a)),
                authority: auth.clone(),
                places: Arc::default(),
            });
        }
        let world = Self {
            routes,
            sent: machines.iter().map(|_| RefCell::default()).collect(),
            vault: vaults.account(&UUID.to_owned().try_into().unwrap())?,
        };
        for at in 0..machines.len() {
            world.connect(at)?;
        }
        Ok(world)
    }
    fn login(&self, at: usize) -> &Login {
        self.routes[at].login().unwrap()
    }
    fn connect(&self, at: usize) -> Result<()> {
        let login = self.login(at);
        let b = &login.binding;
        login.inventory(&[serde_json::from_value(json!({"plugin_id":b.provider,
            "plugin_version":b.provider_version,"plugin_kind":"agent_provider",
            "generation_digest":b.generation_digest,"contract_fingerprint":"contract",
            "state":"active","active_session_leases":0,"replica_state":"absent",
            "materialization_state":"not_installed"}))?]);
        login.recipient(Some(&STANDARD.encode([b.machine.as_bytes()[0]; 32])));
        login.reconnect(&|_| panic!("nothing to ask"))
    }
    fn send(&self, at: usize) -> impl Fn(Out) -> bool {
        move |frame| {
            self.sent[at]
                .borrow_mut()
                .push(serde_json::to_value(frame).unwrap());
            true
        }
    }
    fn receive(&self, at: usize, value: Value) -> Result<()> {
        let raw = json!({"type":"event","event":value}).to_string();
        let MachineFrame::Event { event } =
            machine_wire::decode(&raw).map_err(|_| anyhow::anyhow!("bad event"))?
        else {
            unreachable!()
        };
        self.login(at)
            .receive(&self.routes[at], &event, &raw, &self.send(at))
    }
    fn op(&self, value: Value) -> Result<LoginView> {
        op(&self.routes[NEAR], value, &self.send(NEAR))
    }
    /// The delivery that this Machine gets now, if it is to get one.
    fn deliver(&self, at: usize) -> Result<Option<Value>> {
        let before = self.sent[at].borrow().len();
        self.login(at).deliver(&self.routes[at], &self.send(at))?;
        let sent = self.sent[at].borrow();
        assert!(sent.len() <= before + 1);
        Ok(sent
            .get(before)
            .inspect(|f| assert_eq!(f["command"], "apply_provider_auth"))
            .cloned())
    }
    fn answer(&self, at: usize, frame: &Value, state: &str) -> Result<()> {
        self.receive(
            at,
            json!({"event":"provider_auth_receipt","request_id":frame["request_id"],
            "provider_id":self.login(at).binding.provider,"account_id":UUID,
            "auth_generation":frame["envelope"]["auth_generation"],
            "replica_state":"current","materialization_state":state}),
        )
    }
    /// Deliver and confirm. The answer is the generation it was.
    fn settle(&self, at: usize) -> Result<Option<u64>> {
        let Some(frame) = self.deliver(at)? else {
            return Ok(None);
        };
        self.answer(at, &frame, "current")?;
        Ok(frame["envelope"]["auth_generation"].as_u64())
    }
    fn candidate(&self, id: &str, token: &str, subject: &str) -> Value {
        let b = &self.login(NEAR).binding;
        json!({"event":"service_auth_candidate","request_id":id,"provider_id":"codex",
            "account_id":UUID,"auth_method":"chatgpt-subscription",
            "provider_version":b.provider_version,"generation_digest":b.generation_digest,
            "auth_contract_fingerprint":b.fingerprint,"portable_schema":"codex-auth-v1",
            "native_identity":{"authority":"chatgpt","subject":subject,"tenant":"team"},
            "bundle":{"auth_json":STANDARD.encode(json!({"token":token}).to_string())}})
    }
    fn sign_in(&self, id: &str, token: &str) -> Result<()> {
        self.op(json!({"tag":"begin_login","operation":id}))?;
        self.receive(NEAR, self.candidate(id, token, "someone"))?;
        let last = self.sent[NEAR].borrow().last().unwrap().clone();
        assert_eq!(last["command"], "finalize_provider_auth_candidate");
        // Not before the program that signed in is gone.
        assert!(self.deliver(NEAR)?.is_none());
        self.receive(
            NEAR,
            json!({"event":"command_result","accepted":true,"request_id":last["request_id"]}),
        )
    }
    fn refresh(&self, at: usize, from: u64, token: &str) -> Result<()> {
        let mut value = self.candidate("offer", token, "someone");
        let map = value.as_object_mut().unwrap();
        map.insert("event".into(), json!("provider_auth_refresh_candidate"));
        map.insert("auth_method".into(), json!("chatgpt"));
        map.insert("expected_generation".into(), json!(from));
        self.receive(at, value)
    }
    fn generation(&self) -> u64 {
        self.vault
            .status(&self.login(NEAR).binding.provider)
            .unwrap()
            .generation
    }
    fn holds(&self) -> usize {
        self.routes[NEAR]
            .authority
            .state("scope")
            .unwrap()
            .holds
            .len()
    }
    fn state(&self) -> String {
        self.op(json!({"tag":"login_status"})).unwrap().state
    }
}

#[test]
fn one_sign_in_opens_every_machine_and_leaves_no_trace_outside_the_vault() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    assert_eq!(world.login(NEAR).current(), None);
    let begin = json!({"tag":"begin_login","operation":"first"});
    world.op(begin)?;
    assert_eq!(world.sent[NEAR].borrow()[0]["command"], "begin_login");
    world.receive(
        NEAR,
        json!({"event":"login_challenge","request_id":"first","provider":"codex",
        "verification_url":URL,"user_code":"FAKE-CODE","input_required":false,"secret_input":false,
        "expires_at_ms":now()+30000}),
    )?;
    let view = world.op(json!({"tag":"login_status"}))?;
    assert_eq!(view.user_code.as_deref(), Some("FAKE-CODE"));
    world.sign_in("first", "synthetic-one")?;
    assert_eq!(world.state(), "completed");
    for at in [NEAR, FAR] {
        assert_eq!(world.routes[at].first_login(), None);
        assert_eq!(world.settle(at)?, Some(1));
        assert_eq!(world.settle(at)?, None);
        assert_eq!(world.login(at).current(), Some(1));
        assert_eq!(world.routes[at].first_login(), Some(1));
    }
    let sent = world.sent.iter().map(|s| json!(*s.borrow()).to_string());
    for text in sent {
        assert!(!text.contains("synthetic-one"));
        assert!(!text.contains(&STANDARD.encode(r#"{"token":"synthetic-one"}"#)));
    }
    for name in ["ledger.sqlite", "ledger.sqlite-wal"] {
        let Ok(data) = fs::read(root.path().join("ledger").join(name)) else {
            continue;
        };
        let coded = STANDARD.encode(r#"{"token":"synthetic-one"}"#);
        for text in ["synthetic-one", "someone", "FAKE-CODE", coded.as_str()] {
            assert!(!data.windows(text.len()).any(|w| w == text.as_bytes()));
        }
    }
    // The same after a restart, without another delivery.
    drop(world);
    let world = World::open(root.path())?;
    for at in [NEAR, FAR] {
        assert_eq!(world.settle(at)?, None);
        assert_eq!(world.routes[at].first_login(), Some(1));
    }
    op(
        &world.routes[FAR],
        json!({"tag":"begin_login","operation":"further"}),
        &world.send(FAR),
    )?;
    assert_eq!(
        world.sent[FAR].borrow().last().unwrap()["command"],
        "begin_login"
    );
    Ok(())
}

#[test]
fn image_needs_the_current_shared_delivery_on_the_bound_machine() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    let login = world.login(NEAR);
    let b = &login.binding;
    let launch = machine_wire::StartSession {
        provider: b.provider.clone(),
        provider_account_id: b.account_id.clone(),
        provider_version: b.provider_version.clone(),
        provider_generation_digest: b.generation_digest.clone(),
        provider_auth_generation: Some(1),
        ..Default::default()
    };
    let ready = || login.image_ready(&b.machine, &launch, &[image_plugin(login)]);
    let plugins = [image_plugin(login)];
    let target = || login.image_target(&b.machine, &plugins).is_ok();
    world.settle(FAR)?;
    assert!(!ready() && !target());
    world.settle(NEAR)?;
    assert!(ready() && target());
    world.refresh(FAR, 1, "two")?;
    assert!(!ready() && !target());
    world.settle(NEAR)?;
    assert!(ready());
    Ok(())
}

#[test]
fn the_first_refresh_wins_and_the_other_machine_gets_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    world.refresh(FAR, 1, "two")?;
    assert_eq!(world.generation(), 2);
    // This Machine was in the middle of its own refresh.
    world.refresh(NEAR, 1, "three")?;
    assert_eq!(world.generation(), 2);
    assert_eq!(world.vault.refused("codex", "node").refreshes, 1);
    assert_eq!(world.settle(NEAR)?, Some(2));
    assert_eq!(world.settle(FAR)?, Some(2));
    // The same late offer again counts once, and only repeats the delivery.
    world.refresh(NEAR, 1, "three")?;
    assert_eq!(world.vault.refused("codex", "node").refreshes, 1);
    assert_eq!(world.settle(NEAR)?, Some(2));
    // Sessions stay pinned to the first credential of their Machine.
    for at in [NEAR, FAR] {
        assert_eq!(world.login(at).current(), Some(1));
        assert_eq!(world.routes[at].first_login(), Some(1));
    }
    assert_eq!(world.holds(), 0);
    Ok(())
}

#[test]
fn a_machine_that_is_away_gets_the_newest_one_and_its_late_refresh_loses() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    world.login(FAR).disconnected();
    world.refresh(NEAR, 1, "two")?;
    world.refresh(NEAR, 2, "three")?;
    assert_eq!(world.settle(FAR)?, None);
    world.connect(FAR)?;
    // The Machine offers what it could not send, after or before it hears.
    let frame = world.deliver(FAR)?.unwrap();
    world.refresh(FAR, 1, "late")?;
    assert_eq!(world.generation(), 3);
    world.answer(FAR, &frame, "current")?;
    assert_eq!(world.vault.refused("codex", "far").refreshes, 1);
    assert!(world.vault.delivery("codex", "far").is_some());
    assert_eq!(world.holds(), 0);
    Ok(())
}

#[test]
fn a_line_lost_in_the_middle_of_a_delivery_only_repeats_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    let lost = world.deliver(FAR)?.unwrap();
    assert!(world.deliver(FAR)?.is_none(), "one at a time");
    world.login(FAR).disconnected();
    world.connect(FAR)?;
    // An answer of the old line proves nothing on the new one.
    world.answer(FAR, &lost, "current")?;
    assert_eq!(world.login(FAR).current(), None);
    assert_eq!(world.settle(FAR)?, Some(1));
    assert_eq!(world.login(FAR).current(), Some(1));
    Ok(())
}

#[test]
fn a_failed_delivery_concerns_one_machine_and_waits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    let frame = world.deliver(FAR)?.unwrap();
    world.answer(FAR, &frame, "failed")?;
    assert_eq!(world.settle(FAR)?, None);
    assert_eq!(world.login(FAR).current(), None);
    assert_eq!(world.settle(NEAR)?, Some(1));
    assert!(world.routes[NEAR].first_login().is_some());
    assert_eq!(world.holds(), 0);
    // A newer credential and a new line are both tried at once.
    world.refresh(NEAR, 1, "two")?;
    let frame = world.deliver(FAR)?.unwrap();
    world.answer(FAR, &frame, "failed")?;
    assert_eq!(world.settle(FAR)?, None);
    world.login(FAR).disconnected();
    world.connect(FAR)?;
    assert_eq!(world.settle(FAR)?, Some(2));
    assert_eq!(world.login(FAR).current(), Some(2));
    Ok(())
}

#[test]
fn a_native_sign_in_goes_on_and_only_a_new_start_uses_the_vault() -> Result<()> {
    let root = tempfile::tempdir()?;
    {
        // The account as it was, with a sign-in that lives on one Machine.
        let world = World::open(root.path())?;
        let login = world.login(NEAR);
        let row = login
            .records
            .reserve("old", "person:owner", &login.binding, 4, None)?;
        assert_eq!(row.generation, 5);
        let identity: machine_wire::NativeIdentity = serde_json::from_value(
            json!({"authority":"chatgpt","subject":"someone","tenant":"team"}),
        )?;
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&identity)?));
        login.records.finish(&row, &hash)?;
        let machine = "node".into();
        world.routes[NEAR]
            .authority
            .logged_in(
                "scope",
                ac::Login {
                    machine,
                    generation: 5,
                },
            )
            .unwrap();
    }
    let world = World::open(root.path())?;
    assert_eq!(world.login(NEAR).current(), Some(5));
    assert_eq!(world.routes[NEAR].first_login(), Some(5));
    assert_eq!(world.routes[FAR].first_login(), None);
    world.sign_in("first", "one")?;
    assert_eq!(
        world.generation(),
        6,
        "never the number of a native sign-in"
    );
    world.settle(NEAR)?;
    world.settle(FAR)?;
    // What runs keeps its login. A new session gets the credential of the vault.
    assert_eq!(world.routes[NEAR].first_login(), Some(5));
    assert_eq!(world.login(NEAR).current(), Some(6));
    assert_eq!(world.routes[FAR].first_login(), Some(6));
    let logins = world.routes[NEAR].authority.state("scope").unwrap().logins;
    assert!(logins["node"].usable && logins["node"].generation == 5);
    Ok(())
}

#[test]
fn a_further_sign_in_ends_nothing_and_another_person_is_refused() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    world.op(json!({"tag":"begin_login","operation":"wrong"}))?;
    world.receive(NEAR, world.candidate("wrong", "other", "somebody else"))?;
    let view = world.op(json!({"tag":"login_status"}))?;
    assert_eq!(view.state, "failed");
    assert!(view.detail.unwrap().contains("Another ChatGPT account"));
    assert_eq!(world.generation(), 1);
    let last = world.sent[NEAR].borrow().last().unwrap().clone();
    assert_eq!(last["command"], "finalize_provider_auth_candidate");
    let id = &last["request_id"];
    world.receive(
        NEAR,
        json!({"event":"command_result","accepted":true,"request_id":id}),
    )?;
    // A refresh of somebody else is refused as well.
    let mut other = world.candidate("offer", "other", "somebody else");
    let map = other.as_object_mut().unwrap();
    map.insert("event".into(), json!("provider_auth_refresh_candidate"));
    map.insert("auth_method".into(), json!("chatgpt"));
    map.insert("expected_generation".into(), json!(1));
    let refused = world.receive(FAR, other).unwrap_err();
    assert_eq!(refused.to_string(), "another identity");
    assert_eq!(world.generation(), 1);

    world.sign_in("second", "fresh")?;
    let new = world.generation();
    assert!(new > 1);
    for at in [NEAR, FAR] {
        assert_eq!(world.settle(at)?, Some(new));
        assert_eq!(world.routes[at].first_login(), Some(1));
        assert_eq!(world.login(at).current(), Some(new));
    }
    assert_eq!(world.holds(), 0);
    Ok(())
}

#[test]
fn a_sign_in_without_its_line_can_be_cancelled_and_completes_never() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.op(json!({"tag":"begin_login","operation":"first"}))?;
    world.login(NEAR).disconnected();
    world.connect(NEAR)?;
    world.receive(NEAR, world.candidate("first", "one", "someone"))?;
    assert!(world.vault.status("codex").is_none());
    let view = world.op(json!({"tag":"cancel_login","request_id":"first"}))?;
    assert_eq!(view.state, "cancelled");
    world.sign_in("second", "two")?;
    assert_eq!(world.state(), "completed");
    Ok(())
}

#[test]
fn a_machine_enrolled_anew_gets_it_again_and_a_sign_out_reaches_one_that_was_away() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    world.login(FAR).disconnected();
    world.connect(FAR)?;
    world.login(FAR).recipient(Some(&STANDARD.encode([42; 32])));
    assert_eq!(world.settle(FAR)?, Some(1));

    world.login(FAR).disconnected();
    let wipe = world.vault.sign_out("codex")?.generation;
    let frame = world.deliver(NEAR)?.unwrap();
    assert_eq!(frame["envelope"]["action"], "wipe");
    assert!(world.deliver(FAR)?.is_none());
    // Nobody refreshes a credential that is gone.
    let _ = world.refresh(FAR, 1, "late");
    assert_eq!(world.generation(), wipe);
    world.connect(FAR)?;
    assert_eq!(world.deliver(FAR)?.unwrap()["envelope"]["action"], "wipe");
    Ok(())
}

#[test]
fn a_refused_credential_of_one_session_is_only_counted() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(FAR)?;
    crate::join::MachineRoute::credential_refused(&world.routes[FAR]);
    assert_eq!(world.vault.refused("codex", "far").sessions, 1);
    assert_eq!(world.holds(), 0);
    Ok(())
}

#[test]
fn a_shared_place_does_not_inherit_a_different_provider_on_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = World::open(dir.path())?;
    w.sign_in("first", "one")?;
    assert_eq!(w.settle(NEAR)?, Some(1));
    drop(w);
    let same = World::open(dir.path())?;
    assert_eq!(same.login(NEAR).current(), Some(1));
    drop(same);
    let other = World::provider(dir.path(), "grok")?;
    assert_eq!(other.login(NEAR).current(), None);
    Ok(())
}

#[test]
fn grok_shares_only_the_verified_subscription() -> Result<()> {
    grok_return(false)?;
    grok_return(true)
}
fn grok_sign_in(w: &World) -> Result<Value> {
    w.op(begin())?;
    assert_eq!(w.sent[NEAR].borrow()[0]["auth_method"], "xai-subscription");
    let mut v = w.candidate("first", "fake", "person");
    v["provider_id"] = json!("grok");
    v["auth_method"] = json!("xai-subscription");
    v["portable_schema"] = json!("grok-auth-v1");
    v["native_identity"]["authority"] = json!("x-ai");
    w.receive(NEAR, v.clone())?;
    let done = w.sent[NEAR].borrow().last().unwrap().clone();
    assert_eq!(done["auth_method"], "xai-subscription");
    w.receive(
        NEAR,
        json!({"event":"command_result","accepted":true,"request_id":done["request_id"]}),
    )?;
    assert!(w.settle(NEAR)?.is_some());
    assert!(w.settle(FAR)?.is_some());
    Ok(v)
}
fn grok_return(wipe: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = World::provider(dir.path(), "grok")?;
    let mut v = grok_sign_in(&w)?;
    let first = w.generation();
    v["event"] = json!("provider_auth_refresh_candidate");
    v["expected_generation"] = json!(first);
    v["auth_method"] = json!("xai-account");
    v["bundle"]["auth_json"] = json!(STANDARD.encode("renewed"));
    v["native_identity"]["authority"] = json!("chatgpt");
    assert!(w.receive(FAR, v.clone()).is_err());
    assert_eq!(w.generation(), first);
    v["native_identity"]["authority"] = json!("x-ai");
    let mut wrong = v.clone();
    wrong["generation_digest"] = json!(OLDER);
    assert!(w.receive(FAR, wrong).is_err(), "retained Codex package");
    assert_eq!(w.generation(), first);
    for n in 1..=5 {
        v["expected_generation"] = json!(w.generation());
        v["bundle"]["auth_json"] = json!(STANDARD.encode(format!("renewed-{n}")));
        w.receive(FAR, v.clone())?;
        assert_eq!(w.generation(), first + n);
        for at in [NEAR, FAR] {
            assert_eq!(w.settle(at)?, Some(w.generation()));
        }
    }
    let shared = w.login(NEAR).shared().unwrap();
    assert!(!shared.matches_account("codex", &shared.account));
    assert!(shared.matches_account("grok", &shared.account));
    assert!(w.sign_out("person:owner", w.generation()).is_err());
    assert_eq!(w.login(NEAR).current(), Some(first));
    let mut last = w.generation();
    if wipe {
        w.sign_out("person:owner", first)?;
        for at in [NEAR, FAR] {
            let frame = w.deliver(at)?.unwrap();
            assert_eq!(frame["envelope"]["action"], "wipe");
            assert_eq!(frame["envelope"]["provider_id"], "grok");
            last = frame["envelope"]["auth_generation"].as_u64().unwrap();
            w.answer(at, &frame, "not_installed")?;
        }
        assert_eq!(w.waiting(), Some(Vec::new()));
    }
    for route in &w.routes {
        let native = Login::open(
            route.account.as_ref().unwrap(),
            route.service.journal().clone(),
            &route.scope,
        )?;
        let status = |who| {
            native.operate(
                route,
                serde_json::from_value(json!({"tag":"login_status"}))?,
                who,
                false,
                &|_| panic!("offline list"),
            )
        };
        assert_eq!(status("person:owner")?.unwrap().generation, last);
        assert!(status("person:other").is_err());
    }
    // The previous native Login::begin only knows its own records and the authority.
    for at in [NEAR, FAR] {
        let login = w.login(at);
        let state = w.routes[at].authority.state(&w.routes[at].scope).unwrap();
        let floor = state.lost.max(
            state
                .logins
                .get(&login.binding.machine)
                .map_or(0, |l| l.generation),
        );
        let row = login
            .records
            .reserve("back", "person:owner", &login.binding, floor, None)?;
        assert!(
            row.generation > last,
            "previous release chose {} after {last}",
            row.generation
        );
    }
    Ok(())
}

fn check_shared_key(provider: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = World::provider(dir.path(), provider)?;
    let request = |who: &str, cmd: Value| {
        w.login(NEAR).operate(
            &w.routes[NEAR],
            serde_json::from_value(cmd)?,
            who,
            true,
            &w.send(NEAR),
        )
    };
    assert!(request("agent:fake", begin()).is_err());
    assert!(request("local", json!({"tag":"login_status"})).is_ok());
    assert!(w.op(code()).is_err());
    assert_eq!(w.op(begin())?.input_required, Some(true));
    assert!(
        w.op(json!({"tag":"submit_login_code","request_id":"first","code":"bad key"}))
            .is_err()
    );
    assert!(w.sent[NEAR].borrow().is_empty());
    assert!(request("local", code()).is_err());
    w.op(code())?;
    assert!(w.op(code()).is_err());
    let generation = w.generation();
    let account = w.routes[NEAR].account.as_ref().unwrap();
    let mut launch = machine_wire::StartSession {
        session_id: "n-paid".into(),
        provider: provider.into(),
        provider_account_id: account.provider_account_id.clone(),
        provider_version: account.provider_version.clone(),
        provider_generation_digest: account.provider_generation_digest.clone(),
        provider_auth_generation: Some(generation),
        ..Default::default()
    };
    assert!(!account.gateway_launch(&account.place.machine, &launch, || false));
    assert!(w.sent[NEAR].borrow().is_empty());
    for at in [NEAR, FAR] {
        assert!(w.login(at).current().is_none());
        assert_eq!(w.settle(at)?, Some(generation));
        assert_eq!(w.login(at).current(), Some(generation));
        let text = serde_json::to_string(&*w.sent[at].borrow())?;
        assert!(
            !text.contains("synthetic-answer")
                && !text.contains(&STANDARD.encode("synthetic-answer"))
        );
    }
    assert_eq!(
        account.gateway_launch(&account.place.machine, &launch, || false),
        provider == "claude-deepseek"
    );
    if provider == "claude-deepseek" {
        let route = &w.routes[NEAR];
        assert!(account.paid_ready());
        assert!(protected::moved(
            account,
            &route.authority.state("scope").unwrap()
        ));
        route
            .service
            .clone()
            .with_gateway_account(account.gateway_account())
            .check_gateway_prompt(&account.provider_generation_digest, OLDER)?;
    }
    assert!(!account.gateway_launch("different-machine", &launch, || false));
    launch.provider = "claude-code".into();
    assert!(!account.gateway_launch(&account.place.machine, &launch, || false));
    launch.provider = provider.into();
    launch.provider_generation_digest = "wrong".into();
    assert!(!account.gateway_launch(&account.place.machine, &launch, || false));
    assert!(
        w.receive(NEAR, w.candidate("first", "other", "user"))
            .is_ok()
    );
    assert_eq!(w.generation(), generation);
    assert!(w.sign_out("local", generation).is_err());
    w.sign_out("person:owner", generation)?;
    for at in [NEAR, FAR] {
        let frame = w.deliver(at)?.unwrap();
        assert_eq!(frame["envelope"]["action"], "wipe");
        assert_eq!(frame["envelope"]["provider_id"], provider);
        w.answer(at, &frame, "not_installed")?;
    }
    assert_eq!(w.waiting(), Some(Vec::new()));
    Ok(())
}
/// The page can close at any point between the two steps of a key entry.
fn check_unfinished_key(provider: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = World::provider(dir.path(), provider)?;
    let begin = |w: &World, id: &str| w.op(json!({"tag":"begin_login","operation":id}));
    let status = |w: &World, id: &str| w.op(json!({"tag":"login_status","request_id":id}));
    let enter = |w: &World, id: &str| {
        w.op(json!({"tag":"submit_login_code","request_id":id,"code":"synthetic-answer"}))
    };
    let pending = |w: &World| -> Result<bool> { Ok(w.login(NEAR).status()?.1) };
    let local = |w: &World, cmd: Value| {
        let (route, send) = (&w.routes[NEAR], w.send(NEAR));
        let cmd = serde_json::from_value(cmd)?;
        w.login(NEAR).operate(route, cmd, "local", false, &send)
    };

    // A later entry replaces the one that was left, and only that one counts.
    begin(&w, "left")?;
    assert!(pending(&w)?);
    assert_eq!(begin(&w, "later")?.input_required, Some(true));
    assert_eq!(status(&w, "left")?.state, "cancelled");
    assert!(enter(&w, "left").is_err());
    assert_eq!(enter(&w, "later")?.state, "completed");
    let saved = w.generation();
    for at in [NEAR, FAR] {
        assert_eq!(w.settle(at)?, Some(saved));
    }

    // It ends by itself, and is not shown as open from then on.
    begin(&w, "old")?;
    w.routes[NEAR].service.journal().write_with(|tx| {
        tx.execute(
            "UPDATE native_logins SET created=created-900001 WHERE state='sent'",
            [],
        )?;
        Ok(())
    })?;
    assert!(!pending(&w)?);
    assert!(enter(&w, "old").is_err());
    assert_eq!(status(&w, "old")?.state, "cancelled");

    // The operator finds it and ends it. A Machine never heard of it.
    begin(&w, "stuck")?;
    let sent = w.sent[NEAR].borrow().len();
    let found = local(&w, json!({"tag":"login_status"}))?.unwrap();
    assert_eq!(
        (&*found.request_id, &*found.state),
        ("stuck", "sent"),
        "{provider}"
    );
    let ended = local(&w, json!({"tag":"cancel_login","request_id":"stuck"}))?.unwrap();
    assert_eq!(ended.state, "cancelled");
    assert_eq!(w.sent[NEAR].borrow().len(), sent);
    assert!(!pending(&w)? && enter(&w, "stuck").is_err());

    // A restart forgets the field of the page, so nothing can follow.
    begin(&w, "cut")?;
    drop(w);
    let w = World::provider(dir.path(), provider)?;
    assert!(!pending(&w)?);
    assert_eq!(status(&w, "cut")?.state, "cancelled");

    // A sign-out never waits for an entry, and that entry saves nothing after.
    begin(&w, "open")?;
    assert!(w.login(NEAR).shared().unwrap().can_sign_out()?);
    w.sign_out("person:owner", saved)?;
    assert!(enter(&w, "open").is_err());
    assert_eq!(w.waiting().unwrap(), ["far", "node"]);
    Ok(())
}

#[test]
fn a_key_entry_that_was_left_blocks_nothing() -> Result<()> {
    for provider in [
        "matrix-pi-openai",
        "matrix-pi-deepseek",
        "codex-deepseek",
        "deepseek-harness",
    ] {
        check_unfinished_key(provider)?;
    }
    Ok(())
}

#[test]
fn pi_openai_uses_only_a_persons_key() -> Result<()> {
    check_shared_key("matrix-pi-openai")
}

#[test]
fn codex_deepseek_uses_only_a_persons_key() -> Result<()> {
    check_shared_key("codex-deepseek")
}

#[test]
fn pi_deepseek_uses_only_a_persons_key() -> Result<()> {
    check_shared_key("matrix-pi-deepseek")
}

#[test]
fn deepseek_harness_uses_only_a_persons_key() -> Result<()> {
    check_shared_key("deepseek-harness")
}

#[test]
fn claude_deepseek_uses_only_a_persons_key() -> Result<()> {
    check_shared_key("claude-deepseek")?;
    for provider in ["claude-code", "matrix-pi-anthropic"] {
        let root = tempfile::tempdir()?;
        assert!(World::provider(root.path(), provider).is_err());
    }
    Ok(())
}

impl World {
    fn sign_out(&self, who: &str, generation: u64) -> Result<()> {
        let cmd = json!({"tag":"logout","operation":"out","generation":generation});
        let (route, send) = (&self.routes[NEAR], self.send(NEAR));
        let cmd = serde_json::from_value(cmd)?;
        self.login(NEAR).operate(route, cmd, who, false, &send)?;
        Ok(())
    }
    fn waiting(&self) -> Option<Vec<String>> {
        self.login(NEAR).shared().unwrap().waiting()
    }
}

#[test]
fn a_person_signs_out_everywhere_and_a_machine_is_named_until_it_confirms() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    let shared = || world.login(NEAR).shared().unwrap().clone();
    assert!(!shared().can_sign_out()?);
    world.sign_in("first", "one")?;
    let near = world.settle(NEAR)?.unwrap();
    world.settle(FAR)?;
    for (who, seen) in [
        ("agent:one", near),
        ("local", near),
        ("person:", near),
        ("person:owner", near + 1),
    ] {
        assert!(world.sign_out(who, seen).is_err(), "{who} {seen}");
    }
    assert!(world.waiting().is_none() && shared().can_sign_out()?);
    // Not in the middle of another sign-in.
    world.op(json!({"tag":"begin_login","operation":"second"}))?;
    assert!(world.sign_out("person:owner", near).is_err());
    world.receive(
        NEAR,
        json!({"event":"command_result","request_id":"second","accepted":false}),
    )?;

    // The far Machine is away, and one never confirmed what it was sent.
    world.login(FAR).disconnected();
    world.vault.offered("codex", ("gone", "earlier"))?;
    let before = world.generation();
    world.sign_out("person:owner", near)?;
    world.sign_out("person:owner", near)?;
    assert_eq!(world.generation(), before + 1);
    assert_eq!(world.waiting().unwrap(), ["far", "gone", "node"]);
    assert!(!shared().can_sign_out()?);
    let state = world.routes[NEAR].authority.state("scope").unwrap();
    assert!(state.logins.values().all(|l| !l.usable) && state.holds.is_empty());
    assert!(world.login(NEAR).current().is_none() && world.login(FAR).current().is_none());
    assert!(
        world.op(json!({"tag":"login_status"})).is_err(),
        "no sign-in"
    );
    let file = fs::read_to_string(
        root.path()
            .join("account-vault/accounts")
            .join(UUID)
            .join("providers/codex.json"),
    )?;
    let stored: Value = serde_json::from_str(&file)?;
    assert_eq!(
        STANDARD
            .decode(stored["ciphertext"].as_str().unwrap())?
            .len(),
        16
    );

    let wipe = world.deliver(NEAR)?.unwrap();
    assert_eq!(wipe["envelope"]["action"], "wipe");
    // A failed wipe keeps the Machine on the list.
    world.answer(NEAR, &wipe, "failed")?;
    assert_eq!(world.waiting().unwrap(), ["far", "gone", "node"]);
    drop(world);

    let world = World::open(root.path())?;
    assert_eq!(world.waiting().unwrap(), ["far", "gone", "node"]);
    let wipe = world.deliver(NEAR)?.unwrap();
    world.answer(NEAR, &wipe, "not_installed")?;
    assert_eq!(world.waiting().unwrap(), ["far", "gone"]);
    let wipe = world.deliver(FAR)?.unwrap();
    assert_eq!(wipe["envelope"]["action"], "wipe");
    world.answer(FAR, &wipe, "not_installed")?;
    assert_eq!(world.waiting().unwrap(), ["gone"]);

    // The next sign-in opens every place again. A Machine without one is still
    // to confirm, and stays named.
    world.sign_in("third", "two")?;
    assert_eq!(world.waiting().unwrap(), ["gone"]);
    assert_eq!(world.settle(NEAR)?, Some(world.generation()));
    assert_eq!(world.settle(FAR)?, Some(world.generation()));
    assert_eq!(world.holds(), 0);
    assert!(world.login(FAR).current().is_some());
    Ok(())
}

#[test]
fn a_machine_without_a_place_gets_the_wipe_and_never_the_credential() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    let shared = world.login(NEAR).shared().unwrap().clone();
    let key = STANDARD.encode([9; 32]);
    let sent = RefCell::new(Vec::new());
    let send = |frame| {
        sent.borrow_mut().push(serde_json::to_value(frame).unwrap());
        true
    };
    let answer = |id: &Value, generation: u64, files: &str| -> Result<()> {
        let event = json!({"event":"provider_auth_receipt","request_id":id,"provider_id":"codex",
            "account_id":UUID,"auth_generation":generation,"replica_state":"current",
            "materialization_state":files});
        shared.wiped("gone", &serde_json::from_value(event)?)
    };
    world.sign_in("first", "one")?;
    let near = world.settle(NEAR)?.unwrap();
    world.vault.offered("codex", ("gone", "earlier"))?;
    shared.wipe("node", &[], Some(&key), &send)?;
    assert!(sent.borrow().is_empty(), "it has a place");
    world.sign_out("person:owner", near)?;
    shared.wipe("never", &[], Some(&key), &send)?;
    assert!(shared.wipe("gone", &[], None, &send).is_err() && sent.borrow().is_empty());
    shared.wipe("gone", &[], Some(&key), &send)?;
    shared.wipe("gone", &[], Some(&key), &send)?;
    assert_eq!(sent.borrow().len(), 1, "one at a time");
    assert_eq!(sent.borrow()[0]["envelope"]["action"], "wipe");
    // A cut line, then a refusal, then the confirmation.
    shared.reconnected("gone");
    shared.wipe("gone", &[], Some(&key), &send)?;
    let wipe = world.generation();
    let last = || sent.borrow().last().unwrap()["request_id"].clone();
    answer(&json!("another"), wipe, "not_installed")?;
    for (provider, account) in [
        ("grok", UUID),
        ("codex", "11111111-2222-3333-4444-666666666666"),
    ] {
        let other = json!({"event":"provider_auth_receipt","request_id":last(),
            "provider_id":provider,"account_id":account,"auth_generation":wipe,
            "replica_state":"current","materialization_state":"not_installed"});
        shared.wiped("gone", &serde_json::from_value(other)?)?;
        assert!(world.waiting().unwrap().contains(&"gone".to_owned()));
    }
    answer(&last(), wipe, "failed")?;
    shared.wipe("gone", &[], Some(&key), &send)?;
    assert_eq!(sent.borrow().len(), 2, "it waits before the next try");
    shared.deliver_again("gone");
    shared.wipe("gone", &[], Some(&key), &send)?;
    assert!(world.waiting().unwrap().contains(&"gone".to_owned()));
    answer(&last(), wipe, "not_installed")?;
    assert!(!world.waiting().unwrap().contains(&"gone".to_owned()));
    shared.wipe("gone", &[], Some(&key), &send)?;
    assert_eq!(sent.borrow().len(), 3);
    Ok(())
}

/// One frame of a Machine without a place, and its answer.
fn wipe(world: &World, machine: &str, files: Option<&str>) -> Result<Option<u64>> {
    let shared = world.login(NEAR).shared().unwrap();
    let sent = RefCell::new(None);
    shared.wipe(machine, &[], Some(&STANDARD.encode([8; 32])), &|frame| {
        *sent.borrow_mut() = Some(serde_json::to_value(frame).unwrap());
        true
    })?;
    let Some(frame) = sent.take() else {
        return Ok(None);
    };
    assert_eq!(frame["envelope"]["action"], "wipe");
    let number = frame["envelope"]["auth_generation"].as_u64();
    if let Some(files) = files {
        let event = json!({"event":"provider_auth_receipt","request_id":frame["request_id"],
            "provider_id":"codex","account_id":UUID,"auth_generation":number,
            "replica_state":"current","materialization_state":files});
        shared.wiped(machine, &serde_json::from_value(event)?)?;
    }
    Ok(number)
}

#[test]
fn a_place_taken_away_is_wiped_while_the_others_go_on_and_can_come_back() -> Result<()> {
    let root = tempfile::tempdir()?;
    let all = ["node", "far", "third"];
    let world = World::with(root.path(), &all)?;
    world.sign_in("first", "one")?;
    for at in [NEAR, FAR, THIRD] {
        assert_eq!(world.settle(at)?, Some(1));
    }
    assert!(world.waiting().is_none());
    drop(world);

    let world = World::with(root.path(), &["node", "third"])?;
    assert_eq!(world.waiting().unwrap(), ["far"]);
    assert_eq!(wipe(&world, "third", None)?, None);
    // Refused once, then the line is cut. It stays named.
    let first = wipe(&world, "far", Some("failed"))?.unwrap();
    assert!(first > 1, "its Machine takes only a higher number");
    assert_eq!(wipe(&world, "far", None)?, None, "it waits");
    world.login(NEAR).shared().unwrap().reconnected("far");
    assert!(wipe(&world, "far", None)?.unwrap() > first);
    assert_eq!(world.waiting().unwrap(), ["far"]);
    // The others notice nothing, and what one refreshed meanwhile is taken.
    for at in [NEAR, 1] {
        assert_eq!(world.settle(at)?, None);
        assert_eq!(world.login(at).current(), Some(1));
    }
    world.refresh(NEAR, 1, "two")?;
    let two = world.generation();
    assert!(two > first);
    assert_eq!(
        (world.settle(NEAR)?, world.settle(1)?),
        (Some(two), Some(two))
    );
    world.login(NEAR).shared().unwrap().reconnected("far");
    let last = wipe(&world, "far", Some("not_installed"))?.unwrap();
    assert!(last > two && world.waiting().is_none());
    assert_eq!(wipe(&world, "far", None)?, None);
    drop(world);

    // With its place again it gets the same credential with a higher number.
    let world = World::with(root.path(), &all)?;
    assert_eq!(world.login(FAR).current(), None, "nothing is there yet");
    assert!(world.routes[FAR].first_login().is_none_or(|n| n > last));
    let again = world.settle(FAR)?.unwrap();
    assert!(again > last);
    assert_eq!(world.login(FAR).current(), Some(again));
    assert_eq!(world.routes[FAR].first_login(), Some(again));
    for at in [NEAR, THIRD] {
        assert_eq!(world.settle(at)?, None, "not touched");
        assert_eq!(world.routes[at].first_login(), Some(1));
    }
    // One that refreshed what it already had is still the first one.
    world.refresh(THIRD, two, "three")?;
    assert_eq!(world.vault.refused("codex", "third").refreshes, 0);
    for at in [NEAR, FAR, THIRD] {
        assert_eq!(world.settle(at)?, Some(world.generation()));
    }
    assert_eq!(world.holds(), 0);
    Ok(())
}

#[test]
fn a_refresh_counts_while_its_machine_runs_another_codex_package() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.op(json!({"tag":"begin_login","operation":"other"}))?;
    let with = |event: &str, digest: &str, fingerprint: &str| {
        let mut value = world.candidate("other", "two", "someone");
        let map = value.as_object_mut().unwrap();
        map.insert("provider_version".into(), json!("0.0.1"));
        map.insert("generation_digest".into(), json!(digest));
        map.insert("auth_contract_fingerprint".into(), json!(fingerprint));
        if event == "refresh" {
            map.insert("event".into(), json!("provider_auth_refresh_candidate"));
            map.insert("auth_method".into(), json!("chatgpt"));
            map.insert("expected_generation".into(), json!(1));
        }
        value
    };
    // A sign-in only with the package that the service names.
    world.receive(NEAR, with("sign-in", OLDER, "native"))?;
    assert_eq!(world.state(), "failed");
    let last = world.sent[NEAR].borrow().last().unwrap().clone();
    world.receive(
        NEAR,
        json!({"event":"command_result","accepted":true,"request_id":last["request_id"]}),
    )?;
    world.sign_in("first", "one")?;
    let one = world.generation();
    let offer = |digest: &str, fingerprint: &str| {
        let mut value = with("refresh", digest, fingerprint);
        value["expected_generation"] = json!(one);
        world.receive(FAR, value)
    };
    let unknown = format!("sha256:{}", "c".repeat(64));
    assert!(offer(&unknown, "native").is_err());
    assert!(offer(OLDER, "another").is_err());
    assert_eq!(world.generation(), one);
    offer(OLDER, "native")?;
    assert_eq!(world.generation(), one + 1);
    Ok(())
}

#[test]
fn after_the_vault_is_lost_a_sign_in_is_above_all_that_a_machine_ever_had() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    for from in 1..5 {
        world.refresh(NEAR, from, &format!("token-{from}"))?;
        assert_eq!(world.settle(FAR)?, Some(from + 1));
    }
    drop(world);
    fs::remove_dir_all(root.path().join("account-vault"))?;
    let world = World::open(root.path())?;
    world.sign_in("second", "fresh")?;
    assert!(world.generation() > 5);
    for at in [NEAR, FAR] {
        assert_eq!(world.settle(at)?, Some(world.generation()));
    }
    // Nothing was wiped, so the sessions of before go on.
    assert_eq!(world.routes[FAR].first_login(), Some(2));
    Ok(())
}

#[test]
fn a_further_sign_in_after_a_lost_login_ends_no_session_and_a_sign_out_does() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    let login = || world.routes[FAR].authority.state("scope").unwrap().logins["far"];
    world.routes[FAR]
        .authority
        .logged_out("scope", "far")
        .unwrap();
    assert_eq!(world.routes[FAR].first_login(), None);
    world.sign_in("second", "two")?;
    let new = world.generation();
    assert_eq!(world.settle(FAR)?, Some(new));
    assert!(login().usable && login().generation == new);
    assert_eq!(world.routes[FAR].first_login(), Some(1));
    world.settle(NEAR)?;

    world.sign_out("person:owner", world.login(NEAR).current().unwrap())?;
    for at in [NEAR, FAR] {
        let frame = world.deliver(at)?.unwrap();
        world.answer(at, &frame, "not_installed")?;
    }
    world.sign_in("third", "three")?;
    for at in [NEAR, FAR] {
        assert_eq!(world.settle(at)?, Some(world.generation()));
        assert_eq!(world.routes[at].first_login(), Some(world.generation()));
    }
    Ok(())
}

/// A Codex that outlived the wipe wrote into its home again. Its Machine takes
/// no credential over that, however often it is sent.
#[test]
fn a_machine_that_refuses_the_first_credential_after_a_wipe_is_wiped_again() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    let shared = world.login(NEAR).shared().unwrap();
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    world.sign_out("person:owner", 1)?;
    for at in [NEAR, FAR] {
        let frame = world.deliver(at)?.unwrap();
        world.answer(at, &frame, "not_installed")?;
    }
    world.sign_in("second", "two")?;
    let near = world.settle(NEAR)?.unwrap();
    let refused = |frame: &Value| {
        let id = &frame["request_id"];
        world.receive(
            FAR,
            json!({"event":"command_result","request_id":id,"accepted":false}),
        )
    };
    let frame = world.deliver(FAR)?.unwrap();
    assert_eq!(frame["envelope"]["action"], "apply");
    let mut last = frame["envelope"]["auth_generation"].as_u64();
    refused(&frame)?;
    for wait in [5, 15] {
        assert!(world.deliver(FAR)?.is_none(), "it waits {wait} s");
        shared.hurry("far");
        let wipe = world.deliver(FAR)?.unwrap();
        assert_eq!(wipe["envelope"]["action"], "wipe");
        assert!(wipe["envelope"]["auth_generation"].as_u64() > last);
        world.answer(FAR, &wipe, "not_installed")?;
        assert_eq!(world.login(FAR).current(), None);
        // The credential follows at once, above that wipe.
        let frame = world.deliver(FAR)?.unwrap();
        assert_eq!(frame["envelope"]["action"], "apply");
        last = frame["envelope"]["auth_generation"].as_u64();
        assert!(last > wipe["envelope"]["auth_generation"].as_u64());
        if wait == 5 {
            refused(&frame)?;
        } else {
            world.answer(FAR, &frame, "current")?;
        }
    }
    assert_eq!(world.login(FAR).current(), last);
    assert_eq!(world.settle(FAR)?, None);
    // The other Machine keeps what it has.
    assert_eq!(world.settle(NEAR)?, None);
    assert_eq!(world.login(NEAR).current(), Some(near));
    assert!(world.waiting().is_none());
    Ok(())
}

#[test]
fn a_changed_codex_fingerprint_keeps_the_confirmed_place() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = World::open(dir.path())?;
    w.sign_in("first", "one")?;
    assert_eq!(w.settle(NEAR)?, Some(1));
    drop(w);
    for _ in 0..2 {
        let w = World::contract(dir.path(), "codex", &TWO, "changed")?;
        assert_eq!(w.login(NEAR).binding.fingerprint, "changed");
        let login = w.login(NEAR).current();
        let mut sends = 0;
        for _ in 0..5 {
            sends += usize::from(w.settle(NEAR)?.is_some());
        }
        assert_eq!((login, sends), (Some(1), 0));
    }
    Ok(())
}

#[test]
fn a_confirmed_gateway_passes_start_and_first_prompt_and_keeps_the_bound_launch() -> Result<()> {
    use crate::join::{MachineRoute, ProviderKind};
    use machine_link::{Action, Prompt, Request, View};
    let dir = tempfile::tempdir()?;
    let w = World::provider(dir.path(), "claude-deepseek")?;
    w.op(begin())?;
    w.op(code())?;
    w.settle(NEAR)?;
    let mut route = w.routes[NEAR].clone();
    let a = route.account.as_ref().unwrap();
    route.service = route
        .service
        .with_gateway_account(a.gateway_account())
        .with_provider_kinds([(OLDER.into(), ProviderKind::DeepSeek)]);
    let db = route.service.journal();
    Joined::install_events(db)?;
    let mut request = Request {
        attempt: actor_contract::Attempt {
            attempt_id: "first".into(),
            session: "n-paid".into(),
            epoch: 1,
            number: 1,
        },
        action: Action::Start,
    };
    let mut binding = a.binding("scope", &request);
    binding.launch.provider_version = "previous".into();
    binding.launch.provider_generation_digest = OLDER.into();
    let view = View::new(binding.clone()).unwrap();
    db.write_with(|tx|{
        let reg=json!({"scope":"scope","owner":{"Person":"owner"},"provider":"claude-deepseek","digest":OLDER,"creation":"first"});
        tx.execute("INSERT INTO service_sessions VALUES(?,?)",("n-paid",serde_json::to_vec(&reg)?))?;
        tx.execute("INSERT INTO link_views VALUES(?,?)",("n-paid",serde_json::to_vec(&view)?))?;
        Ok(())
    })?;
    assert!(route.guard(&request).is_ok());
    let admitted = |launch: &machine_wire::StartSession| {
        a.gateway_launch(&route.machine, launch, || {
            route.service.retained_gateway(launch)
        })
    };
    assert!(admitted(&binding.launch));
    binding.launch.provider_version = "unconfirmed".into();
    assert!(!admitted(&binding.launch));
    request.action = Action::Prompt(Prompt::new("first".into(), vec![]));
    request.attempt.number = 2;
    request.attempt.attempt_id = "prompt".into();
    // A worker can still report exit for one second after key delivery.
    if matches!(route.guard(&request), Err(machine_link::Error::Busy)) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !w.login(NEAR).released() {
            assert!(std::time::Instant::now() < end, "prompt never released");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    assert!(route.guard(&request).is_ok());
    route.authority.hold("scope", "pause").unwrap();
    assert!(route.guard(&request).is_err());
    Ok(())
}

#[test]
fn wipe_of_removed_key_place_also_advances_the_native_number() -> Result<()> {
    let root = tempfile::tempdir()?;
    let w = World::provider(root.path(), "codex-deepseek")?;
    w.op(begin())?;
    w.op(code())?;
    w.settle(NEAR)?;
    w.settle(FAR)?;
    w.routes[FAR].service.journal().write_with(|tx| {
        tx.execute_batch(crate::host::storage::ROUTES_SCHEMA)?;
        tx.execute(
            "INSERT INTO service_routes VALUES('scope-far','codex-deepseek',?,'far')",
            [format!("{UUID}@far")],
        )?;
        Ok(())
    })?;
    drop(w);
    let w = World::placed(root.path(), "codex-deepseek", &["node"])?;
    let wipe = wipe(&w, "far", None)?.unwrap();
    drop(w);
    let w = World::provider(root.path(), "codex-deepseek")?;
    let login = w.login(FAR);
    assert!(
        login
            .records
            .reserve("back", "person:owner", &login.binding, 0, None)?
            .generation
            > wipe
    );
    Ok(())
}

/// A late refresh leaves the Machine with the winner on its way, but its
/// sessions still work. One failure of that delivery is no reason to wipe it.
#[test]
fn a_failed_delivery_after_a_late_refresh_never_wipes_a_machine_that_works() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    let shared = world.login(NEAR).shared().unwrap();
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    world.sign_out("person:owner", 1)?;
    for at in [NEAR, FAR] {
        let frame = world.deliver(at)?.unwrap();
        world.answer(at, &frame, "not_installed")?;
    }
    world.sign_in("second", "two")?;
    world.settle(NEAR)?;
    let had = world.settle(FAR)?.unwrap();
    world.refresh(NEAR, had, "three")?;
    world.refresh(FAR, had, "late")?;
    let frame = world.deliver(FAR)?.unwrap();
    assert_eq!(frame["envelope"]["action"], "apply");
    world.receive(
        FAR,
        json!({"event":"command_result","request_id":frame["request_id"],"accepted":false}),
    )?;
    shared.hurry("far");
    let frame = world.deliver(FAR)?.unwrap();
    assert_eq!(frame["envelope"]["action"], "apply");
    assert_eq!(world.login(FAR).current(), Some(had));
    world.answer(FAR, &frame, "current")?;
    // A refresh is no new sign-in: the sessions of before go on.
    assert_eq!(world.login(FAR).current(), Some(had));
    assert_eq!(world.settle(FAR)?, None);
    Ok(())
}

/// A Codex package with another portable contract. Nobody can use the sign-in
/// of before, and one new sign-in serves all Machines. Each of them drops the
/// old files first: with those it refuses the new credential.
#[test]
fn another_portable_contract_needs_one_new_sign_in_for_every_machine() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    // Signed out once: from here on a Machine can have a wipe behind it.
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    world.sign_out("person:owner", 1)?;
    for at in [NEAR, FAR] {
        let frame = world.deliver(at)?.unwrap();
        world.answer(at, &frame, "not_installed")?;
    }
    world.sign_in("second", "two")?;
    world.settle(NEAR)?;
    let had = world.settle(FAR)?.unwrap();
    drop(world);

    fs::write(
        root.path().join("pin"),
        format!("sha256:{}", "c".repeat(64)),
    )?;
    let world = World::contract(root.path(), "codex", &TWO, "changed")?;
    for at in [NEAR, FAR] {
        assert_eq!(world.login(at).current(), None);
        assert!(world.deliver(at)?.is_none());
    }
    // The package of before finds everything as it was.
    drop(world);
    fs::remove_file(root.path().join("pin"))?;
    let world = World::open(root.path())?;
    assert_eq!(world.login(FAR).current(), Some(had));
    assert_eq!(world.routes[FAR].first_login(), Some(had));
    drop(world);

    fs::write(
        root.path().join("pin"),
        format!("sha256:{}", "c".repeat(64)),
    )?;
    let world = World::contract(root.path(), "codex", &TWO, "changed")?;
    world.sign_in("third", "three")?;
    let new = world.generation();
    let contract = json!(fs::read_to_string(root.path().join("pin"))?);
    for at in [NEAR, FAR] {
        assert_eq!(world.login(at).current(), None);
        let frame = world.deliver(at)?.unwrap();
        assert_eq!(frame["envelope"]["action"], "wipe");
        assert_eq!(frame["envelope"]["auth_contract_fingerprint"], contract);
        world.answer(at, &frame, "not_installed")?;
        assert_eq!(world.login(at).current(), None);
        let frame = world.deliver(at)?.unwrap();
        assert_eq!(frame["envelope"]["action"], "apply");
        world.answer(at, &frame, "current")?;
        let current = world.login(at).current();
        assert!(current >= Some(new));
        assert_eq!(world.routes[at].first_login(), current);
    }
    world.settle(NEAR)?;
    assert_eq!(world.settle(NEAR)?, None);
    assert_eq!(world.settle(FAR)?, None);
    Ok(())
}

/// A Machine lost its place, and then the package changed its contract. It
/// refuses a wipe for any other contract than that of the package it has.
#[test]
fn a_wipe_without_a_place_names_the_contract_that_its_machine_has() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    drop(world);
    let changed = format!("sha256:{}", "c".repeat(64));
    fs::write(root.path().join("pin"), &changed)?;
    let named = |world: &World, digest: &str| -> Result<Value> {
        let plugins = [serde_json::from_value(
            json!({"plugin_id":"codex","plugin_version":"1",
            "generation_digest":digest,"contract_fingerprint":"whole","state":"active","plugin_kind":"agent_provider",
            "active_session_leases":0,"replica_state":"current","materialization_state":"current"}),
        )?];
        let sent = RefCell::new(Value::Null);
        let shared = world.login(NEAR).shared().unwrap();
        shared.reconnected("far");
        shared.wipe("far", &plugins, Some(&STANDARD.encode([9; 32])), &|frame| {
            sent.replace(serde_json::to_value(frame).unwrap());
            true
        })?;
        let envelope = sent.take()["envelope"].take();
        assert_eq!(envelope["action"], "wipe");
        Ok(envelope["auth_contract_fingerprint"].clone())
    };
    for signed_in_anew in [false, true, true] {
        let world = World::contract(root.path(), "codex", &["node"], "changed")?;
        if signed_in_anew {
            world.sign_in(&format!("next-{}", world.generation()), "two")?;
        }
        let now = world.login(NEAR).binding.generation_digest.clone();
        assert_eq!(named(&world, OLDER)?, PIN);
        assert_eq!(named(&world, &now)?, json!(changed));
        assert_eq!(world.waiting().unwrap(), ["far"]);
    }
    Ok(())
}

/// Signed out after such a package and before the new sign-in: the wipe names
/// the contract of the package that runs, or its Machine refuses it.
#[test]
fn a_sign_out_after_another_contract_reaches_every_machine() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    world.settle(FAR)?;
    drop(world);
    let pin = format!("sha256:{}", "c".repeat(64));
    fs::write(root.path().join("pin"), &pin)?;
    let world = World::contract(root.path(), "codex", &TWO, "changed")?;
    world.sign_out("person:owner", 0)?;
    for at in [NEAR, FAR] {
        let frame = world.deliver(at)?.unwrap();
        assert_eq!(frame["envelope"]["action"], "wipe");
        assert_eq!(frame["envelope"]["auth_contract_fingerprint"], json!(pin));
        world.answer(at, &frame, "not_installed")?;
        assert!(world.deliver(at)?.is_none());
    }
    assert_eq!(world.waiting(), Some(vec![]));
    Ok(())
}

#[test]
fn grok_keeps_its_confirmed_place_after_a_package_change() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = World::provider(dir.path(), "grok")?;
    grok_sign_in(&w)?;
    drop(w);
    for _ in 0..2 {
        let w = World::contract(dir.path(), "grok", &TWO, "changed")?;
        for at in [NEAR, FAR] {
            let current = w.login(at).current();
            let mut sent = 0;
            for _ in 0..5 {
                sent += usize::from(w.settle(at)?.is_some());
            }
            assert_eq!((current, sent), (Some(1), 0));
        }
    }
    let w = World::contract(dir.path(), "grok", &TWO, "changed")?;
    w.login(FAR).recipient(Some(&STANDARD.encode([42; 32])));
    assert_eq!(w.settle(FAR)?, Some(1));
    let confirmed = Records::install(
        w.routes[FAR].service.journal().clone(),
        "at:scope-far",
        "far",
    )?;
    assert_eq!(
        confirmed.read(None)?.unwrap().binding.fingerprint,
        "changed"
    );
    assert_eq!(w.settle(FAR)?, None);
    Ok(())
}
#[test]
fn an_unfinished_native_login_cannot_block_or_replace_shared_delivery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = World::provider(dir.path(), "grok")?;
    let native = w.login(NEAR);
    let old = native
        .records
        .reserve("unfinished", "person:owner", &native.binding, 0, None)?;
    native.records.mark(&old, "sent")?;
    grok_sign_in(&w)?;
    assert!(native.current().unwrap() > old.generation);
    assert_eq!(
        native.records.read(Some("unfinished"))?.unwrap().state,
        "cancelled"
    );
    assert_eq!(native.records.active(&native.binding)?, 0);
    Ok(())
}

#[tokio::test]
async fn shared_google_on_two_authorized_machines() -> Result<()> {
    let root = tempfile::tempdir()?;
    let w = World::provider(root.path(), "antigravity")?;
    assert!(w.op(begin()).is_err());
    let proof = Arc::new(std::sync::atomic::AtomicBool::new(true));
    for route in &w.routes {
        let present = proof.clone();
        assert!(
            route
                .service
                .floor
                .set(Arc::new(move |v| {
                    if v == machine_link::Vendor::Google && present.load(Ordering::Acquire) {
                        Ok(())
                    } else {
                        Err("wrong vendor".into())
                    }
                }))
                .is_ok()
        );
    }
    w.op(begin())?;
    w.receive(NEAR, challenge("https://invalid.example/", now() + 60000))?;
    assert!(w.op(code()).is_err());
    w.receive(NEAR, challenge(GOOGLE, now() + 60000))?;
    w.op(code())?;
    assert!(w.op(code()).is_err());
    let mut candidate = w.candidate("first", "unused", UUID);
    candidate["provider_id"] = json!("antigravity");
    candidate["auth_method"] = json!("google-subscription");
    candidate["portable_schema"] = json!("antigravity-auth-v1");
    candidate["native_identity"] = json!({"authority":"google","subject":UUID,"tenant":null});
    candidate["bundle"] = json!({"oauth_token":STANDARD.encode("synthetic")});
    w.receive(NEAR, candidate.clone())?;
    let finish = w.sent[NEAR].borrow().last().unwrap().clone();
    assert_eq!(finish["command"], "finalize_provider_auth_candidate");
    w.receive(
        NEAR,
        json!({"event":"command_result","accepted":true,"request_id":finish["request_id"]}),
    )?;
    let first = w.generation();
    w.routes[NEAR]
        .authority
        .admission("scope", Some(false))
        .unwrap();
    for _ in 0..3 {
        assert!(w.deliver(FAR)?.is_none(), "sealed without admission");
    }
    w.routes[NEAR]
        .authority
        .admission("scope", Some(true))
        .unwrap();
    proof.store(false, Ordering::Release);
    for _ in 0..3 {
        assert!(w.deliver(FAR)?.is_none(), "sealed without Google proof");
    }
    proof.store(true, Ordering::Release);
    for at in [NEAR, FAR] {
        assert_eq!(w.settle(at)?, Some(first));
    }
    let read = || w.login(FAR).read_limits(now(), &|_| Ok(true), &w.send(FAR));
    let mut answer = read()?.unwrap();
    let ask = w.sent[FAR].borrow().last().unwrap().clone();
    assert_eq!(ask["command"], "collect_portable_usage");
    assert_eq!(ask["request"]["account_id"], UUID);
    assert_eq!(ask["request"]["auth_generation"], first);
    assert_eq!(ask["request"]["payload"]["token_refresh"], false);
    let reply = json!({"event":"plugin_host_response","request_id":ask["request_id"],"accepted":true,
        "started":true,"payload":{"status":"available","rate_limits":{"rateLimitsByLimitId":{
            "models":{"limitName":"Gemini models","primary":{"usedPercent":12.5}}}}}});
    w.receive(FAR, reply.clone())?;
    assert_eq!(
        serde_json::to_value(answer.try_recv()?.unwrap())?["limits"][0]["used"],
        12
    );
    shared_google_pacing(&w, first).await?;
    let mut late = read()?.unwrap();
    let mut old_reply = reply;
    old_reply["request_id"] = w.sent[FAR].borrow().last().unwrap()["request_id"].clone();
    candidate["event"] = json!("provider_auth_refresh_candidate");
    candidate["auth_method"] = json!("google-account");
    candidate["expected_generation"] = json!(first);
    candidate["bundle"] = json!({"oauth_token":STANDARD.encode("replacement")});
    let mut wrong = candidate.clone();
    wrong["native_identity"]["subject"] = json!("different");
    assert!(w.receive(FAR, wrong).is_err());
    assert_eq!(w.generation(), first);
    w.routes[NEAR]
        .authority
        .admission("scope", Some(false))
        .unwrap();
    assert!(w.receive(FAR, candidate.clone()).is_err());
    w.routes[NEAR]
        .authority
        .admission("scope", Some(true))
        .unwrap();
    w.receive(FAR, candidate.clone())?;
    let second = w.generation();
    assert!(second > first);
    w.receive(FAR, old_reply)?;
    assert_eq!(late.try_recv()?.unwrap_err(), "sign_in_changed");
    assert!(read().is_err(), "old replica read");
    candidate["bundle"] = json!({"oauth_token":STANDARD.encode("late")});
    w.receive(NEAR, candidate)?;
    assert_eq!(w.generation(), second);
    assert_eq!(w.settle(NEAR)?, Some(second));
    w.login(FAR).disconnected();
    assert_eq!(w.login(NEAR).current(), Some(first));
    w.sign_out("person:owner", first)?;
    drop(w);
    let w = World::provider(root.path(), "antigravity")?;
    assert_eq!(w.waiting().unwrap(), ["far", "node"]);
    for at in [NEAR, FAR] {
        assert!(w.login(at).current().is_none());
        let frame = w.deliver(at)?.unwrap();
        assert_eq!(frame["envelope"]["action"], "wipe");
        assert!(frame["envelope"]["auth_generation"].as_u64().unwrap() > second);
        w.answer(at, &frame, "not_installed")?;
        assert!(w.deliver(at)?.is_none());
    }
    assert!(w.waiting().unwrap().is_empty());
    Ok(())
}

/// Google at each place that `proven` names. The others have no proof.
fn google(root: &Path, machines: &[&str], proven: &[&str]) -> Result<World> {
    let w = World::placed(root, "antigravity", machines)?;
    for route in &w.routes {
        let ok = proven.contains(&route.machine.as_str());
        let check: machine_link::FloorCheck = Arc::new(move |v| {
            if ok && v == machine_link::Vendor::Google {
                Ok(())
            } else {
                Err("no proof".into())
            }
        });
        assert!(route.service.floor.set(check).is_ok());
    }
    Ok(w)
}

fn google_offer(w: &World, event: &str, method: &str, token: &str) -> Value {
    let mut offer = w.candidate("first", "unused", UUID);
    offer["event"] = json!(event);
    offer["provider_id"] = json!("antigravity");
    offer["auth_method"] = json!(method);
    offer["portable_schema"] = json!("antigravity-auth-v1");
    offer["native_identity"] = json!({"authority":"google","subject":UUID,"tenant":null});
    offer["bundle"] = json!({"oauth_token":STANDARD.encode(token)});
    offer
}

fn google_renewal(w: &World, from: u64, token: &str) -> Value {
    let mut offer = google_offer(
        w,
        "provider_auth_refresh_candidate",
        "google-account",
        token,
    );
    offer["expected_generation"] = json!(from);
    offer
}

fn google_sign_in(w: &World) -> Result<u64> {
    w.op(begin())?;
    w.receive(NEAR, challenge(GOOGLE, now() + 60000))?;
    w.op(code())?;
    let offer = google_offer(w, "service_auth_candidate", "google-subscription", "one");
    w.receive(NEAR, offer)?;
    let finish = w.sent[NEAR].borrow().last().unwrap().clone();
    let done = json!({"event":"command_result","accepted":true,"request_id":finish["request_id"]});
    w.receive(NEAR, done)?;
    Ok(w.generation())
}

#[test]
fn google_reaches_a_machine_added_later_without_another_sign_in() -> Result<()> {
    let root = tempfile::tempdir()?;
    let w = google(root.path(), &TWO, &TWO)?;
    let first = google_sign_in(&w)?;
    for at in [NEAR, FAR] {
        assert_eq!(w.settle(at)?, Some(first));
    }
    drop(w);

    // Listed, and its exit is not proven yet.
    let all = ["node", "far", "third"];
    let w = google(root.path(), &all, &TWO)?;
    assert!(w.deliver(THIRD)?.is_none(), "sealed without Google proof");
    assert_eq!(w.login(THIRD).current(), None);
    // One that is on no list gets nothing, signed in or not.
    assert_eq!(wipe(&w, "other", None)?, None);
    drop(w);

    let w = google(root.path(), &all, &all)?;
    assert_eq!(w.state(), "completed");
    assert_eq!(w.settle(THIRD)?, Some(first));
    for at in [NEAR, FAR, THIRD] {
        assert_eq!(w.settle(at)?, None);
        assert_eq!(w.login(at).current(), Some(first));
        for frame in w.sent[at].borrow().iter() {
            assert_ne!(frame["command"], "begin_login");
        }
    }

    // All three renew from the same credential. One wins, no one loses it.
    w.receive(THIRD, google_renewal(&w, first, "two"))?;
    let second = w.generation();
    assert!(second > first);
    for at in [NEAR, FAR] {
        w.receive(at, google_renewal(&w, first, "late"))?;
        assert_eq!(w.generation(), second);
    }
    // FAR is away from here on.
    for at in [NEAR, THIRD] {
        assert_eq!(w.settle(at)?, Some(second));
    }
    assert_eq!(w.holds(), 0);

    w.sign_out("person:owner", first)?;
    for at in [NEAR, THIRD] {
        let frame = w.deliver(at)?.unwrap();
        assert_eq!(frame["envelope"]["action"], "wipe");
        w.answer(at, &frame, "not_installed")?;
    }
    assert_eq!(w.waiting().unwrap(), ["far"]);
    drop(w);

    // It comes back after a restart, and its exit is not proven any more.
    let w = google(root.path(), &all, &["node", "third"])?;
    assert_eq!(w.waiting().unwrap(), ["far"]);
    let frame = w.deliver(FAR)?.unwrap();
    assert_eq!(frame["envelope"]["action"], "wipe");
    w.answer(FAR, &frame, "not_installed")?;
    assert!(w.waiting().unwrap().is_empty());
    for at in [NEAR, FAR, THIRD] {
        assert!(w.login(at).current().is_none());
        assert!(w.deliver(at)?.is_none());
    }
    assert_eq!(wipe(&w, "other", None)?, None);
    Ok(())
}

#[test]
fn a_replacement_key_requires_confirmation_on_each_machine() -> Result<()> {
    let changed = format!("sha256:{}", "b".repeat(64));
    for provider in [
        "matrix-pi-openai",
        "codex-deepseek",
        "claude-deepseek",
        "deepseek-harness",
        "matrix-pi-deepseek",
    ] {
        let dir = tempfile::tempdir()?;
        let w = World::provider(dir.path(), provider)?;
        w.op(begin())?;
        w.op(code())?;
        let first = w.generation();
        assert_eq!(w.settle(NEAR)?, Some(first));
        // The second Machine missed the old key. A package change must
        // neither keep the first Machine ready nor deliver to the second.
        drop(w);
        let w = World::contract(dir.path(), provider, &TWO, &changed)?;
        for at in [NEAR, FAR] {
            assert_eq!(w.login(at).current(), None, "{provider}");
            assert!(w.deliver(at)?.is_none(), "{provider}");
        }
        let mut next = begin();
        next["operation"] = json!("again");
        assert_eq!(w.op(next)?.input_required, Some(true));
        let mut answer = code();
        answer["request_id"] = json!("again");
        answer["code"] = json!("synthetic-replacement");
        w.op(answer)?;
        let new = w.generation();
        assert!(new > first);
        for at in [NEAR, FAR] {
            assert_eq!(w.login(at).current(), None);
            // The files of the other contract go first.
            if at == NEAR {
                let frame = w.deliver(at)?.unwrap();
                assert_eq!(frame["envelope"]["action"], "wipe", "{provider}");
                w.answer(at, &frame, "not_installed")?;
                assert_eq!(w.login(at).current(), None);
            }
            let got = w.settle(at)?;
            assert!(got >= Some(new), "{provider}");
            assert_eq!(w.login(at).current(), got);
        }
        let new = w.generation();
        drop(w);
        let w = World::contract(dir.path(), provider, &TWO, &changed)?;
        for at in [NEAR, FAR] {
            assert_eq!(w.login(at).current(), Some(new), "{provider}");
            assert!(w.deliver(at)?.is_none());
        }
    }
    Ok(())
}

async fn shared_google_pacing(w: &World, generation: u64) -> Result<()> {
    use super::super::super::dashboard::quotas::{Answer, Quotas};
    use crate::join::quota;
    let db = w.routes[NEAR].service.journal().clone();
    db.write_with(quota::install)?;
    let routes = w
        .routes
        .iter()
        .map(|r| (r.scope.clone(), r.clone()))
        .collect();
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let frames = calls.clone();
    let q = Quotas::with(
        &routes,
        db.clone(),
        Box::new(move |place, at, reserve| {
            frames.lock().unwrap().push(place.machine.clone());
            if place.machine == "node" {
                anyhow::bail!("away")
            }
            assert!(reserve(at)?);
            let (send, rx) = tokio::sync::oneshot::channel();
            let quota = serde_json::from_value(
                json!({"read_ms":at,"limits":[{"id":"a","name":"Gemini Models","used":37,"minutes":10080}]}),
            )?;
            send.send(Ok(quota)).ok().unwrap();
            Ok(Some(rx))
        }),
        Box::new(|_, _, _| panic!("unexpected Codex worker")),
    );
    assert_eq!(q.refresh("scope-far").await, Answer::Read);
    assert_eq!(q.refresh("scope").await, Answer::NotDue);
    assert_eq!(*calls.lock().unwrap(), ["node", "far"]);
    let answer = db
        .read_with(|tx| quota::latest(tx, "scope", generation))?
        .unwrap();
    assert_eq!(serde_json::to_value(answer)?["limits"][0]["used"], 37);
    Ok(())
}

#[test]
fn release_only_waits_for_an_exchange() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    let login = world.login(NEAR);
    assert!(!login.exchanging());
    world.sign_in("first", "one")?;
    let frame = world.deliver(NEAR)?.unwrap();
    assert!(login.exchanging());
    world.answer(NEAR, &frame, "current")?;
    assert!(login.exchanging());
    login.taken();
    assert!(!login.exchanging());
    let live = login.live.lock().unwrap();
    assert!(login.exchanging());
    drop(live);
    assert!(!login.exchanging());
    Ok(())
}

#[test]
fn picker_checks_the_machine_even_with_a_matching_request_number() -> Result<()> {
    let root = tempfile::tempdir()?;
    let w = World::open(root.path())?;
    let start = json!({"tag":"begin_login","operation":"there"});
    op(&w.routes[FAR], start.clone(), &|frame| {
        w.login(NEAR).shared().unwrap().assert_gate_held();
        w.send(FAR)(frame)
    })?;
    assert!(w.op(start).is_err());
    assert!(
        w.op(json!({"tag":"cancel_login","request_id":"there"}))
            .is_err()
    );
    // Isolate the binding check from the independent live request check.
    w.login(NEAR).live.lock().unwrap().device = Some("there".into());
    w.receive(NEAR, w.candidate("there", "foreign", "someone"))?;
    assert!(w.vault.status("codex").is_none());
    assert!(w.sent[NEAR].borrow().is_empty());
    let raw = json!({"type":"event","event":w.candidate("there","right","someone")}).to_string();
    let MachineFrame::Event { event } = machine_wire::decode(&raw).unwrap() else {
        unreachable!()
    };
    w.login(FAR)
        .receive(&w.routes[FAR], &event, &raw, &|frame| {
            w.login(NEAR).shared().unwrap().assert_gate_held();
            w.send(FAR)(frame)
        })?;
    assert_eq!(w.generation(), 1);
    Ok(())
}

#[test]
fn picker_removal_survives_return_and_ignores_late_candidates() -> Result<()> {
    let root = tempfile::tempdir()?;
    let w = World::open(root.path())?;
    op(
        &w.routes[FAR],
        json!({"tag":"begin_login","operation":"lost"}),
        &w.send(FAR),
    )?;
    let late = w.candidate("lost", "late", "someone");
    drop(w);
    let single = World::with(root.path(), &TWO[..1])?;
    assert_eq!(single.state(), "cancelled");
    drop(single);
    let w = World::open(root.path())?;
    w.receive(FAR, late.clone())?;
    assert!(w.vault.status("codex").is_none());
    w.sign_in("next", "one")?;
    let next = w.generation();
    w.receive(FAR, late)?;
    assert_eq!(w.generation(), next);
    Ok(())
}

#[test]
fn picker_confirmation_never_credits_a_different_sign_in() -> Result<()> {
    let root = tempfile::tempdir()?;
    let w = World::open(root.path())?;
    w.sign_in("first", "one")?;
    w.settle(NEAR)?;
    w.settle(FAR)?;
    w.op(json!({"tag":"begin_login","operation":"next"}))?;
    w.refresh(FAR, 1, "two")?;
    w.settle(NEAR)?;
    w.settle(FAR)?;
    assert!(!w.login(FAR).confirmed(2));
    w.sign_in("next", "three")?;
    assert_eq!(w.generation(), 3);
    w.settle(FAR)?;
    assert!(!w.login(FAR).confirmed(1));
    assert!(w.login(FAR).confirmed(2));
    assert!(!w.login(FAR).confirmed(4));
    assert!(!w.login(NEAR).confirmed(2));
    drop(w);
    let single = World::with(root.path(), &TWO[..1])?;
    assert_eq!(single.state(), "completed");
    Ok(())
}

#[test]
fn picker_never_confirms_a_receipt_ahead_of_the_vault() -> Result<()> {
    let root = tempfile::tempdir()?;
    let w = World::open(root.path())?;
    w.sign_in("first", "one")?;
    w.settle(NEAR)?;
    w.op(json!({"tag":"begin_login","operation":"next"}))?;
    // Simulate a stop between sign_ins.finish and the vault commit.
    w.routes[NEAR].service.journal().write_with(|tx| {
        assert_eq!(
            tx.execute(
                "UPDATE native_logins SET state='completed',identity_hash=(
                SELECT identity_hash FROM native_logins WHERE scope='one:scope' AND generation=1)
             WHERE scope='one:scope' AND generation=2",
                []
            )?,
            1
        );
        Ok(())
    })?;
    assert!(!w.login(NEAR).confirmed(2));
    Ok(())
}

#[test]
fn claim_never_waits_for_delivery_while_holding_the_link() -> Result<()> {
    let root = tempfile::tempdir()?;
    let world = World::open(root.path())?;
    world.sign_in("first", "one")?;
    world.settle(NEAR)?;
    let login = world.login(NEAR);
    assert!(login.confirmed_credential().is_some());
    std::thread::scope(|scope| {
        let guard = login.live.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = tx.send(login.confirmed_credential());
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(2));
        drop(guard);
        assert_eq!(result, Ok(None));
    });
    assert!(login.confirmed_credential().is_some());
    Ok(())
}

/// The Machine's reader of the shared Codex sign-in, as the service sees it.
/// Every question is a frame with the Machine that got it.
#[derive(Default)]
struct CodexReader {
    away: std::sync::Mutex<Vec<String>>,
    asked: std::sync::Mutex<Vec<(String, Value)>>,
    answer: std::sync::Mutex<Value>,
}
type CodexQuotas = Arc<super::super::super::dashboard::quotas::Quotas>;
impl CodexReader {
    fn week(&self, used: u64) {
        *self.answer.lock().unwrap() = json!({"accepted":true,"payload":{"provider":"openai",
            "status":"available","rate_limits":{"rateLimits":{
                "primary":{"usedPercent":4,"windowDurationMins":300,"resetsAt":1900000000},
                "secondary":{"usedPercent":used,"windowDurationMins":10080,"resetsAt":1900500000}}}}});
    }
    fn refuse(&self, code: &str) {
        *self.answer.lock().unwrap() = json!({"accepted":false,"detail":code});
    }
    fn places(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        asked.iter().map(|(machine, _)| machine.clone()).collect()
    }
    fn read(
        &self,
        place: &Route,
        at: u64,
        reserve: &dyn Fn(u64) -> Result<bool>,
    ) -> Result<Option<tokio::sync::oneshot::Receiver<limits::Answer>>> {
        if self.away.lock().unwrap().contains(&place.machine) {
            anyhow::bail!("Machine offline")
        }
        let login = place.login().unwrap();
        let answer = login.read_limits(at, reserve, &|frame| {
            let frame = serde_json::to_value(frame).unwrap();
            self.asked
                .lock()
                .unwrap()
                .push((place.machine.clone(), frame));
            true
        })?;
        if answer.is_some() {
            let mut event = self.answer.lock().unwrap().clone();
            event["event"] = json!("plugin_host_response");
            event["started"] = json!(true);
            event["request_id"] =
                self.asked.lock().unwrap().last().unwrap().1["request_id"].clone();
            let raw = json!({"type":"event","event":event}).to_string();
            let Ok(MachineFrame::Event { event }) = machine_wire::decode(&raw) else {
                panic!("bad event")
            };
            login.receive(place, &event, &raw, &|_| panic!("a second question"))?;
        }
        Ok(answer)
    }
    fn quotas(self: &Arc<Self>, w: &World) -> Result<CodexQuotas> {
        use super::super::super::dashboard::quotas::Quotas;
        let db = w.routes[NEAR].service.journal().clone();
        db.write_with(crate::join::quota::install)?;
        let routes = w.routes.iter().map(|r| (r.scope.clone(), r.clone()));
        let reader = self.clone();
        Ok(Quotas::with(
            &routes.collect(),
            db,
            Box::new(move |place, at, reserve| reader.read(place, at, reserve)),
            // No worker runs on either Machine.
            Box::new(|_, _, _| Ok(false)),
        ))
    }
    /// The same accounts, and a provider that spends a reset as told.
    fn spender(self: &Arc<Self>, w: &World, said: &Arc<std::sync::Mutex<Value>>) -> CodexQuotas {
        use super::super::super::dashboard::quotas::Quotas;
        let routes = w.routes.iter().map(|r| (r.scope.clone(), r.clone()));
        let (reader, reset, said) = (self.clone(), self.clone(), said.clone());
        Joined::install_events(w.routes[NEAR].service.journal()).unwrap();
        Quotas::build(
            &routes.collect(),
            w.routes[NEAR].service.journal().clone(),
            Box::new(move |place, at, reserve| reader.read(place, at, reserve)),
            Box::new(|_, _, _| Ok(false)),
            Box::new(|_| 0),
            Box::new(move |place, order| {
                anyhow::ensure!(!reset.away.lock().unwrap().contains(&place.machine), "away");
                let login = place.login().unwrap();
                let seen = std::cell::RefCell::new(Value::Null);
                let answer = login.spend_reset(order, &|frame| {
                    *seen.borrow_mut() = serde_json::to_value(frame).unwrap();
                    true
                })?;
                let frame = seen.into_inner();
                let mut event = said.lock().unwrap().clone();
                event["event"] = json!("plugin_host_response");
                event["request_id"] = frame["request_id"].clone();
                let mut asked = reset.asked.lock().unwrap();
                asked.push((place.machine.clone(), frame));
                drop(asked);
                if event["silent"] == true {
                    // The line ends and its answer never comes.
                    login.drop_reset();
                    return Ok(answer);
                }
                let raw = json!({"type":"event","event":event}).to_string();
                let Ok(MachineFrame::Event { event }) = machine_wire::decode(&raw) else {
                    panic!("bad event")
                };
                login.receive(place, &event, &raw, &|_| panic!("a second question"))?;
                Ok(answer)
            }),
        )
    }
    fn spare(&self) {
        let mut answer = self.answer.lock().unwrap();
        answer["payload"]["rate_limits"]["rateLimitResetCredits"] = json!({"availableCount":2,
            "nearestCreditId":"c-1","credits":[
                {"id":"c-1","status":"available","expiresAt":1900000000,"title":"private"},
                {"id":"c-2","status":"available"},{"id":"not one","status":"available"}]});
    }
    fn resets(&self) -> usize {
        let asked = self.asked.lock().unwrap();
        let reset = |(_, frame): &&(String, Value)| frame["command"] == "consume_portable_reset";
        asked.iter().filter(reset).count()
    }
}
impl World {
    /// What is kept of the resets: the grant and how it ended.
    fn kept(&self) -> Vec<(String, String)> {
        let db = self.routes[NEAR].service.journal();
        db.read_with(|tx| {
            let mut rows = tx.prepare(
                "SELECT body FROM service_about_layout WHERE owner GLOB 'usage-reset*' ORDER BY rowid",
            )?;
            let rows = rows.query_map([], |r| r.get::<_, String>(0))?;
            rows.map(|body| {
                let body: Value = serde_json::from_str(&body?)?;
                let word = |name: &str| body[name].as_str().unwrap().to_owned();
                Ok((word("credit"), word("state")))
            })
            .collect()
        })
        .unwrap()
    }
}

/// One confirmed reset is one frame to one Machine, recorded before it
/// leaves. Its end is never called "not spent" unless that is certain.
#[tokio::test]
async fn a_confirmed_reset_is_sent_once_and_never_again_by_itself() -> Result<()> {
    use super::super::super::dashboard::quotas::{Answer, resets::Reset};
    let root = tempfile::tempdir()?;
    let (w, reader, _) = codex_world(root.path())?;
    let said = Arc::new(std::sync::Mutex::new(Value::Null));
    let q = reader.spender(&w, &said);
    let say = |v: Value| *said.lock().unwrap() = v;
    let left = |q: &CodexQuotas| q.resets()["accounts"]["scope"]["left"].clone();
    reader.spare();
    assert_eq!(q.refresh("scope").await, Answer::Read);
    let shown = left(&q);
    assert_eq!(shown["availableCount"], 2);
    assert_eq!(shown["nearestCreditId"], "c-1");
    assert_eq!(shown["credits"].as_array().unwrap().len(), 2);
    assert!(!shown.to_string().contains("private"));
    assert_eq!(reader.resets(), 0, "a reading spends nothing");

    // The account was asked a moment ago. This does not hold a person up.
    say(json!({"accepted":true,"started":true,"payload":{"outcome":"reset","credit_id":"c-1"}}));
    assert_eq!(
        q.reset("scope-far", "c-1".into()).await,
        Reset::Ended(Spent::Reset)
    );
    assert_eq!(reader.resets(), 1);
    let frame = reader.asked.lock().unwrap().last().unwrap().1.clone();
    let request = &frame["request"];
    assert_eq!(request["plugin_id"], "codex");
    assert_eq!(request["auth_generation"], 1);
    assert_eq!(request["reset"]["provider"], "openai");
    assert_eq!(request["reset"]["expected_credit_id"], "c-1");
    let keys = request["reset"]["idempotency_key"].as_str().unwrap();
    assert!(keys.starts_with("matrix-reset-"), "{keys}");
    assert_eq!(w.kept(), [("c-1".to_owned(), "reset".to_owned())]);
    // What is left is unknown until the next reading.
    assert_eq!(left(&q), Value::Null);

    // Certain refusals, and ends that nobody knows.
    let refused = json!({"accepted":false,"started":false,"detail":"portable_usage_busy"});
    let late = json!({"accepted":false,"started":true,"detail":"portable_usage_busy"});
    let other = json!({"accepted":true,"started":true,
        "payload":{"outcome":"reset","credit_id":"c-9"}});
    for (answer, end) in [
        (refused, Spent::Unsent("account_busy")),
        (late, Spent::Unknown),
        (other, Spent::Unknown),
        (json!({"silent":true}), Spent::Unknown),
    ] {
        let before = reader.resets();
        say(answer);
        assert_eq!(q.reset("scope", "c-2".into()).await, Reset::Ended(end));
        assert_eq!(reader.resets(), before + 1);
    }
    let ends: Vec<_> = w.kept().into_iter().map(|(_, end)| end).collect();
    assert_eq!(
        ends,
        ["reset", "account_busy", "unknown", "unknown", "unknown"]
    );

    // No Machine: nothing leaves, and it says so.
    *reader.away.lock().unwrap() = vec!["node".into(), "far".into()];
    let before = reader.resets();
    assert_eq!(
        q.reset("scope", "c-2".into()).await,
        Reset::Ended(Spent::Unsent("machine_unavailable"))
    );
    // Without its record nothing leaves either.
    reader.away.lock().unwrap().clear();
    rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?
        .execute_batch("ALTER TABLE service_about_layout RENAME TO gone")?;
    assert_eq!(
        q.reset("scope", "c-2".into()).await,
        Reset::Ended(Spent::Unsent("unavailable"))
    );
    assert_eq!(reader.resets(), before);
    Ok(())
}
impl World {
    /// The week that the page reads now. Both places give the same one.
    fn week(&self) -> Option<u64> {
        let db = self.routes[NEAR].service.journal();
        let read = |r: &Route| {
            let read = super::super::super::dashboard::codex_quota;
            let quota = read(db, "scope", &r.scope, r).unwrap()?;
            serde_json::to_value(quota).unwrap()["week"]["used"].as_u64()
        };
        let week = read(&self.routes[NEAR]);
        assert_eq!(read(&self.routes[FAR]), week);
        week
    }
    /// Time passes: the last question was this much earlier.
    fn later(&self, ms: u64) {
        let db = self.routes[NEAR].service.journal();
        db.write_with(|tx| {
            tx.execute("UPDATE settings_quota SET attempted=attempted-?", [ms])?;
            Ok(())
        })
        .unwrap();
    }
}

/// The quota vanished: the account moved to the shared sign-in, and no
/// session of it ran on any Machine. Its reader needs none.
#[tokio::test]
async fn codex_is_read_without_a_worker_after_the_shared_sign_in() -> Result<()> {
    use super::super::super::dashboard::quotas::Answer;
    let root = tempfile::tempdir()?;
    let w = World::open(root.path())?;
    let reader = Arc::new(CodexReader::default());
    reader.week(23);
    let q = reader.quotas(&w)?;
    w.sign_in("first", "one")?;
    w.settle(NEAR)?;
    w.settle(FAR)?;
    assert_eq!(q.refresh("scope").await, Answer::Read);
    assert_eq!(w.week(), Some(23));
    // One Machine, once, and it may not renew the sign-in.
    let asked = reader.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    let request = &asked[0].1["request"];
    assert_eq!(asked[0].1["command"], "collect_portable_usage");
    assert_eq!(request["plugin_id"], "codex");
    assert_eq!(request["auth_generation"], 1);
    assert_eq!(
        request["payload"],
        json!({"operation":"collect","provider":"openai","product":"OpenAI",
            "activity":null,"token_refresh":false})
    );
    // Both names of the account share the interval.
    for label in ["scope", "scope-far"] {
        assert_eq!(q.refresh(label).await, Answer::NotDue);
    }
    assert_eq!(reader.places().len(), 1);
    Ok(())
}

fn codex_world(root: &Path) -> Result<(World, Arc<CodexReader>, CodexQuotas)> {
    let w = World::open(root)?;
    let reader = Arc::new(CodexReader::default());
    reader.week(23);
    let q = reader.quotas(&w)?;
    w.sign_in("first", "one")?;
    w.settle(NEAR)?;
    w.settle(FAR)?;
    Ok((w, reader, q))
}

#[tokio::test]
async fn codex_asks_the_other_machine_only_while_one_is_away() -> Result<()> {
    use super::super::super::dashboard::quotas::Answer;
    let root = tempfile::tempdir()?;
    let (w, reader, q) = codex_world(root.path())?;
    // Both away: nothing leaves, and it costs no interval.
    *reader.away.lock().unwrap() = vec!["node".into(), "far".into()];
    assert_eq!(q.refresh("scope").await, Answer::Unavailable);
    assert!(q.state("scope")?.is_none());
    // One comes back, and then the other instead.
    for (away, week) in [("far", 30), ("node", 40)] {
        *reader.away.lock().unwrap() = vec![away.into()];
        reader.week(week);
        assert_eq!(q.refresh("scope").await, Answer::Read);
        assert_eq!(w.week(), Some(week));
        w.later(300_000);
    }
    assert_eq!(reader.places(), ["node", "far"]);
    // A failed answer of one Machine is never a reason to ask the other.
    reader.away.lock().unwrap().clear();
    reader.refuse("portable_usage_failed");
    assert_eq!(q.refresh("scope").await, Answer::Failed("no_reading"));
    assert_eq!(reader.places().len(), 3);
    assert_eq!(w.week(), Some(40), "the last value stays");
    // The old service tries twice early, then ever later.
    for (place, wait) in [(4, 105_000), (5, 165_000), (6, 600_000), (7, 1_200_000)] {
        let state = q.state("scope")?.unwrap();
        assert_eq!(state.failed.as_deref(), Some("no_reading"));
        assert_eq!(state.next_ms - state.last_ms, wait);
        w.later(wait - 5_000);
        assert_eq!(q.refresh("scope").await, Answer::NotDue);
        w.later(5_000);
        // A restart keeps the count.
        let fresh = reader.quotas(&w)?;
        assert_eq!(fresh.refresh("scope").await, Answer::Failed("no_reading"));
        assert_eq!(reader.places().len(), place);
    }
    Ok(())
}

#[tokio::test]
async fn codex_asks_the_machine_with_the_most_live_sessions() -> Result<()> {
    use super::super::super::dashboard::quotas::{Answer, Quotas};
    let root = tempfile::tempdir()?;
    let (w, reader, _) = codex_world(root.path())?;
    let routes = w.routes.iter().map(|r| (r.scope.clone(), r.clone()));
    let routes = routes.collect();
    for (near, far, asked) in [(0, 0, "far"), (1, 0, "node"), (1, 2, "far"), (2, 2, "far")] {
        let ask = reader.clone();
        let q = Quotas::build(
            &routes,
            w.routes[NEAR].service.journal().clone(),
            Box::new(move |place, at, reserve| ask.read(place, at, reserve)),
            Box::new(|_, _, _| panic!("a worker was asked")),
            Box::new(move |r| if r.machine == "node" { near } else { far }),
            Box::new(|_, _| panic!("a reset")),
        );
        assert_eq!(q.refresh("scope").await, Answer::Read);
        assert_eq!(reader.places().last().unwrap(), asked);
        w.later(300_000);
    }
    assert_eq!(reader.places().len(), 4);
    Ok(())
}

#[tokio::test]
async fn an_expired_codex_access_is_shown_and_renews_nothing() -> Result<()> {
    use super::super::super::dashboard::quotas::Answer;
    let root = tempfile::tempdir()?;
    let (w, reader, q) = codex_world(root.path())?;
    assert_eq!(q.refresh("scope").await, Answer::Read);
    w.later(300_000);
    reader.refuse("portable_usage_authentication_required");
    let sent = || w.sent.iter().map(|s| s.borrow().len()).sum::<usize>();
    let before = (sent(), w.generation(), w.holds());
    let refused = Answer::Failed("authentication_required");
    assert_eq!(q.refresh("scope").await, refused);
    // No renewal, no sign-in, no hold. The last value stays, marked as old.
    assert_eq!((sent(), w.generation(), w.holds()), before);
    assert_eq!(w.week(), Some(23));
    let state = q.state("scope")?.unwrap();
    assert_eq!(state.failed.as_deref(), Some("authentication_required"));
    assert_eq!(state.next_ms - state.last_ms, 3_600_000);
    w.later(300_000);
    assert_eq!(q.refresh("scope").await, Answer::NotDue);
    // A session renewed the sign-in by itself: this ends the long wait.
    w.refresh(FAR, 1, "two")?;
    reader.week(31);
    w.settle(NEAR)?;
    w.settle(FAR)?;
    assert_eq!(w.week(), Some(23), "the same sign-in");
    assert_eq!(q.refresh("scope").await, Answer::Read);
    assert_eq!(w.week(), Some(31));
    let asked = reader.asked.lock().unwrap().last().unwrap().1.clone();
    assert_eq!(asked["request"]["auth_generation"], 2);
    for (_, frame) in reader.asked.lock().unwrap().iter() {
        assert_eq!(frame["request"]["payload"]["token_refresh"], false);
    }
    Ok(())
}

#[tokio::test]
async fn a_used_up_codex_limit_is_read_and_other_holds_stop_the_question() -> Result<()> {
    use super::super::super::dashboard::quotas::Answer;
    let root = tempfile::tempdir()?;
    let (w, reader, q) = codex_world(root.path())?;
    let authority = &w.routes[NEAR].authority;
    authority.hold("scope", "usageLimitExceeded").unwrap();
    reader.week(100);
    reader.answer.lock().unwrap()["payload"]["status"] = json!("exhausted");
    assert_eq!(q.refresh("scope").await, Answer::Read);
    assert_eq!(w.week(), Some(100));
    w.later(300_000);
    authority.hold("scope", "verification_required").unwrap();
    assert_eq!(q.refresh("scope").await, Answer::Unavailable);
    assert_eq!(reader.places().len(), 1);
    Ok(())
}

#[tokio::test]
async fn the_codex_quota_comes_back_after_a_restart_and_a_new_sign_in() -> Result<()> {
    use super::super::super::dashboard::quotas::Answer;
    let root = tempfile::tempdir()?;
    let (w, reader, q) = codex_world(root.path())?;
    assert_eq!(q.refresh("scope").await, Answer::Read);
    drop((q, w));
    let w = World::open(root.path())?;
    let q = reader.quotas(&w)?;
    assert_eq!(w.week(), Some(23));
    assert_eq!(q.refresh("scope").await, Answer::NotDue);
    w.later(300_000);
    reader.week(24);
    assert_eq!(q.refresh("scope").await, Answer::Read);
    assert_eq!(w.week(), Some(24));
    // A new sign-in hides the value until its own first reading.
    w.sign_in("next", "two")?;
    assert_eq!(w.week(), None);
    w.later(300_000);
    assert_eq!(q.refresh("scope").await, Answer::Unavailable);
    w.settle(NEAR)?;
    reader.week(25);
    assert_eq!(q.refresh("scope").await, Answer::Read);
    assert_eq!(w.week(), Some(25));
    assert_eq!(reader.places().last().unwrap(), "node");
    // Signed out, there is no value and no question.
    w.later(300_000);
    w.sign_out("person:owner", 2)?;
    assert_eq!(w.week(), None);
    assert_eq!(q.refresh("scope").await, Answer::Unavailable);
    Ok(())
}

/// The credential may be refreshed while the reader works, and workers report
/// on their own. All of it is one sign-in and one row.
#[test]
fn every_codex_observation_belongs_to_the_sign_in() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (w, _, _) = codex_world(root.path())?;
    let login = w.login(FAR);
    let mut answer = login
        .read_limits(now(), &|_| Ok(true), &w.send(FAR))?
        .unwrap();
    let id = w.sent[FAR].borrow().last().unwrap()["request_id"].clone();
    w.refresh(NEAR, 1, "two")?;
    w.receive(
        FAR,
        json!({"event":"plugin_host_response","request_id":id,"accepted":true,"started":true,
            "payload":{"status":"available","rate_limits":{"rateLimits":{"primary":null,
                "secondary":{"usedPercent":7,"windowDurationMins":10080,"resetsAt":1}}}}}),
    )?;
    let quota = serde_json::to_value(answer.try_recv()?.unwrap())?;
    assert_eq!(quota["week"], json!({"used":7,"reset":1}));
    assert!(quota.get("short").is_none_or(Value::is_null));
    // A session of the first or the second credential, on either Machine.
    for pin in [1, 2] {
        let row = login.observed_for("scope-far", pin);
        assert_eq!(row, Some(("scope".to_owned(), 1)));
    }
    assert_eq!(login.observed_for("scope-far", 0), None);
    Ok(())
}

/// The frame as it goes on the line of today's Machines, behind every gate.
#[test]
fn the_codex_question_passes_the_line_only_for_its_current_replica() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (w, _, _) = codex_world(root.path())?;
    let store = machine_fake::Store::default();
    store.one_sign_in(UUID.to_owned().try_into().unwrap(), 1);
    let (link, peer, conn) = line_of(&store, false, "test");
    let route = &w.routes[NEAR];
    let question = |generation: u64, refresh: bool| Out::CollectPortableUsage {
        request_id: "read".into(),
        request: serde_json::from_value(json!({"account_id":UUID,"plugin_id":"codex",
            "plugin_version":"1","generation_digest":"digest","auth_generation":generation,
            "payload":{"token_refresh":refresh}}))
        .unwrap(),
    };
    let before = peer.sent().len();
    assert!(!route.send_login(&link, conn, question(2, false)));
    assert!(!route.send_login(&link, conn, question(1, true)));
    route.authority.admission("scope", Some(false)).unwrap();
    assert!(!route.send_login(&link, conn, question(1, false)));
    route.authority.admission("scope", Some(true)).unwrap();
    assert_eq!(peer.sent().len(), before);
    // A reset passes the same gates: the limit that it ends, and no other.
    let reset = |generation: u64| Out::ConsumePortableReset {
        request_id: "reset".into(),
        request: serde_json::from_value(json!({"account_id":UUID,"plugin_id":"codex",
            "plugin_version":"1","generation_digest":"digest","auth_generation":generation,
            "reset":{"provider":"openai","idempotency_key":"k","expected_credit_id":"c-1"},
            "expires_at_ms":1}))
        .unwrap(),
    };
    assert!(!route.send_login(&link, conn, reset(2)));
    route.authority.hold("scope", "usage_limit").unwrap();
    assert!(route.send_login(&link, conn, question(1, false)));
    assert!(route.send_login(&link, conn, reset(1)));
    route.authority.hold("scope", "suspended").unwrap();
    assert!(!route.send_login(&link, conn, question(1, false)));
    assert!(!route.send_login(&link, conn, reset(1)));
    assert_eq!(peer.sent().len(), before + 2);
    Ok(())
}

#[tokio::test]
async fn codex_after_37_replaces_place_generation_and_verifies_storage() -> Result<()> {
    use super::super::super::dashboard::quotas::Answer;
    let root = tempfile::tempdir()?;
    let (w, reader, q) = codex_world(root.path())?;
    assert_eq!(q.refresh("scope").await, Answer::Read);
    let db = w.routes[NEAR].service.journal();
    // A worker on 37 reported the place generation after a refresh.
    db.write_with(|tx| {
        tx.execute(
            "UPDATE settings_quota SET generation=2 WHERE scope='scope'",
            [],
        )?;
        Ok(())
    })?;
    assert_eq!(w.week(), None);
    w.later(300_000);
    reader.week(24);
    assert_eq!(q.refresh("scope").await, Answer::Read);
    assert_eq!(w.week(), Some(24));
    // A concurrent, newer sample in the same sign-in must win.
    db.write_with(|tx| {
        tx.execute(
            "UPDATE settings_quota SET at=at+100000 WHERE scope='scope'",
            [],
        )?;
        Ok(())
    })?;
    w.later(300_000);
    reader.week(25);
    assert_eq!(q.refresh("scope").await, Answer::Failed("no_reading"));
    assert_eq!(w.week(), Some(24));
    Ok(())
}
