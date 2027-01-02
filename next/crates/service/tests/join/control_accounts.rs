// What a session may do with the accounts of its owner, under the old names.
use super::*;

const SIGN_IN: &str = "https://auth.openai.com/codex/device?7731";

/// A second account of `provider` beside the one that works.
async fn rig(root: &Path, provider: &str, all: bool) -> Result<Rig> {
    let parts = root.to_owned();
    let mut r = Rig::new(root, tasks(), move |v| {
        accounts::add_placement(&parts, v, false, provider).unwrap();
        for flag in [
            "agent_sessions",
            "settings_providers",
            "settings_login",
            "session_login",
        ] {
            v[flag] = json!(true);
        }
        v["machine_browsers"] = json!({"fixture":"fixture"});
        v["agent_reach"] = if all { json!(["fixture"]) } else { json!([]) };
    })
    .await?;
    // With two accounts of one provider a person names the account.
    for session in ["n-a", TARGET] {
        accounts::scoped(&r.host, "", &create(session)).await?;
        r.until("a session did not start", |r| !r.texts(session).is_empty())
            .await?;
    }
    Ok(r)
}

fn of(account: &str, action: &str, body: Value) -> Value {
    json!({"name":format!("accounts.{action}"),"input":{"account":account,"body":body}})
}

fn code(said: &Value) -> &str {
    let value = &said["value"];
    said["error"]["code"]
        .as_str()
        .or(value["error"].as_str())
        .or(value["status"].as_str())
        .unwrap_or("none")
}

impl Rig {
    async fn act(&mut self, op: &str, name: &str, args: Value) -> Result<Value> {
        self.ask("n-a", op, name, args).await
    }
    async fn look(&mut self, name: &str, args: Value) -> Result<Value> {
        let said = self.ask("n-a", "", name, args).await?;
        ensure!(said["state"] == "ok", "{name} {said}");
        Ok(said["value"].clone())
    }
    /// An event of the Machine.
    async fn hears(&mut self, event: Value) -> Result<()> {
        let frame = json!({"type":"event","event":event}).to_string();
        Ok(self.ws.send(Message::Text(frame.into())).await?)
    }
    fn commands(&self, what: &str) -> usize {
        self.other.iter().filter(|k| k.starts_with(what)).count()
    }
}

/// The old Matrix left these to a person, and says so before anything else.
#[tasks::test]
#[ignore = "staged service"]
async fn only_a_person_gives_an_account_more() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), "codex", true).await?;
    for name in [
        "accounts.revoke",
        "accounts.login_start",
        "accounts.promote_native_login",
        "accounts.transition_plan",
    ] {
        let said = r
            .act("person", name, json!({"account_id":"fixture"}))
            .await?;
        assert_eq!(code(&said), "owner_only_preference", "{name} {said}");
    }
    for (n, change) in [
        json!({"type":"create","provider_id":"codex","label":"New"}),
        json!({"type":"set_default","provider_id":"codex","id":"other"}),
        json!({"type":"set_enabled","id":"other","enabled":true}),
        json!({"type":"set_browser_enabled","id":"other","enabled":true}),
        json!({"type":"set_agent_initiated_use","id":"other","value":"allow"}),
        json!({"type":"create_browser_share","label":"share"}),
        json!({"type":"set_browser_share","member":{"account_id":"other"},"share_id":null}),
    ]
    .into_iter()
    .enumerate()
    {
        let args = json!({"expected_revision":0,"change":change});
        let said = r.act(&format!("u{n}"), "accounts.update", args).await?;
        assert_eq!(code(&said), "owner_only_preference", "{change} {said}");
    }
    for (change, why) in [
        (
            json!({"type":"rename","id":"other","label":" "}),
            "invalid_account",
        ),
        (
            json!({"type":"set_enabled","id":"other","enabled":false}),
            "deployed_configuration",
        ),
        (
            json!({"type":"rename","id":"none","label":"New"}),
            "account_unavailable",
        ),
        (json!({"type":"rename","id":"other"}), "invalid_argument"),
    ] {
        let args = json!({"expected_revision":0,"change":change});
        let said = r.act("less", "accounts.update", args).await?;
        assert_eq!(code(&said), why, "{change} {said}");
    }
    let new =
        json!({"expected_revision":0,"change":{"type":"rename","id":"other","label":" New "}});
    let done = json!({"status":"committed","revision":1,"account_id":"other"});
    for _ in 0..2 {
        let said = r.act("name", "accounts.update", new.clone()).await?;
        assert_eq!(said["value"], done, "{said}");
    }
    let said = r.act("late", "accounts.update", new).await?;
    assert_eq!(code(&said), "revision_conflict", "{said}");
    let asked = json!({"domain":"accounts","operation":"name"});
    assert_eq!(r.look("receipts.get", asked).await?, done);
    let registry = r.look("accounts.list", json!({})).await?["registry"].clone();
    assert_eq!(registry["revision"], 1);
    let rows = registry["accounts"].as_array().context("no accounts")?;
    ensure!(
        rows.iter()
            .any(|a| a["id"] == "other" && a["label"] == "New")
    );
    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, list) = r.host.request("/v1/projects", None, &person).await?;
    let list: Value = serde_json::from_str(&list)?;
    assert_eq!(list["display_names"]["accounts"]["other"], "New");
    for action in ["admit", "clear", "unblock", "logout"] {
        let said = r
            .apply(action, of("fixture", "control", json!({"action":action})))
            .await?;
        assert_eq!(code(&said), "owner_only_preference", "{said}");
    }
    let reset = json!({"machine_id":"fixture","expected_profile_revision":3});
    let said = r
        .apply("reset", of("fixture", "browser_reset", reset))
        .await?;
    assert_eq!(code(&said), "owner_only_preference", "{said}");
    // Nothing of the kind was ever begun here.
    let transition = r
        .act("none", "accounts.transition_reconcile", json!({}))
        .await?;
    assert_eq!(transition["value"]["reconciliation"], "not_admitted");
    for (name, args, why) in [
        (
            "accounts.reconcile",
            json!({}),
            "revocation_operation_missing",
        ),
        (
            "accounts.login_cancel",
            json!({}),
            "login_operation_not_found",
        ),
        (
            "accounts.login_cancel_request",
            json!({"account_id":"other","request_id":"none"}),
            "login_operation_not_found",
        ),
    ] {
        let said = r.act("none", name, args).await?;
        assert_eq!(code(&said), why, "{name} {said}");
    }
    for domain in ["accounts", "logins", "promotions"] {
        let args = json!({"domain":domain,"operation":"none"});
        let none = r.look("receipts.get", args).await?;
        assert_eq!(none["status"], "unknown", "{domain} {none}");
    }
    let state = r
        .look("accounts.revocation_status", json!({"account_id":"other"}))
        .await?;
    assert_eq!(state["status"], "not_started");
    let state = r
        .look("accounts.transition_status", json!({"operation":"x"}))
        .await?;
    assert_eq!(
        (&state["operation"], &state["stage"]),
        (&json!("x"), &json!("unknown"))
    );
    ensure!(r.other.is_empty(), "{:?}", r.other);
    r.host.stop().await
}

/// A person began it. A session sees how it stands, never its address, and may
/// cancel it.
#[tasks::test]
#[ignore = "staged service"]
async fn a_sign_in_is_observed_and_cancelled() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), "codex", false).await?;
    let none = r
        .look("accounts.logins", json!({"account_id":"other"}))
        .await?;
    assert_eq!(none["logins"], json!([]), "{none}");
    let cfg: Value = serde_json::from_slice(&fs::read(&r.cfg)?)?;
    let other = &cfg["accounts"]["other"];
    let (version, digest) = (
        &other["provider_version"],
        other["provider_generation_digest"]
            .as_str()
            .context("digest")?,
    );
    let inventory = json!({"event":"plugin_inventory","observed_at_ms":1,"plugins":[{
        "plugin_id":"codex","plugin_version":version,"plugin_kind":"agent_provider","generation_digest":digest,
        "contract_fingerprint":"contract","state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"}]});
    r.hears(inventory).await?;
    accounts::other(
        &r.host,
        json!({"tag":"open","number":1,"approval":"own login"}),
    )
    .await?;
    r.pump(300).await?;
    let options = json!({"account_id":"other","machine_id":"fixture"});
    let ready = r.look("accounts.login_options", options.clone()).await?;
    assert_eq!(ready["available"], true, "{ready}");
    assert_eq!(ready["methods"][0]["id"], "chatgpt-subscription");
    let away = json!({"account_id":"other","machine_id":"elsewhere"});
    let away = r.look("accounts.login_options", away).await?;
    assert_eq!(away["reason"], "machine_not_permitted", "{away}");

    let person = format!(
        "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nx-matrix-account: other\r\nx-matrix-provider-digest: {digest}\r\n"
    );
    let begin = json!({"tag":"begin_login","operation":"first"}).to_string();
    let (status, body) = r
        .host
        .request("/v1/account/other", Some(&begin), &person)
        .await?;
    ensure!(status == 200, "{status} {body}");
    r.until("no sign-in", |r| r.commands("begin_native_login") == 1)
        .await?;
    let began = r.other.last().context("no sign-in")?;
    let began: Value = serde_json::from_str(began.trim_start_matches("begin_native_login "))?;
    let challenge = json!({"event":"login_challenge","request_id":began["request_id"],"provider":"codex",
        "verification_url":SIGN_IN,"user_code":"CODE-7731","input_required":false,"secret_input":false,"expires_at_ms":4_102_444_800_000_u64});
    r.hears(challenge).await?;
    r.pump(300).await?;
    let named = json!({"account_id":"other","request_id":"first"});
    let login = r.look("accounts.login_status", named.clone()).await?;
    assert_eq!(
        (&login["status"], &login["machine_id"]),
        (&json!("active"), &json!("fixture")),
        "{login}"
    );
    let all = r
        .look("accounts.logins", json!({"account_id":"other"}))
        .await?;
    assert_eq!(all["logins"][0]["request_id"], "first", "{all}");
    for said in [&login, &all] {
        ensure!(!said.to_string().contains("7731"), "{said}");
    }
    let pending = r.look("accounts.login_options", options).await?;
    assert_eq!(pending["reason"], "sign_in_pending", "{pending}");
    for (account, request) in [("other", "second"), ("fixture", "first")] {
        let named = json!({"account_id":account,"request_id":request});
        let said = r.ask("n-a", "", "accounts.login_status", named).await?;
        let text = said["error"]["message"].as_str().unwrap_or_default();
        ensure!(text.contains("login_operation_not_found"), "{said}");
    }
    let said = r
        .act("stop", "accounts.login_cancel_request", named)
        .await?;
    assert_eq!(said["value"]["status"], "cancellation_requested", "{said}");
    r.until("no cancellation", |r| {
        r.commands("cancel_login_request") == 1
    })
    .await?;
    assert_eq!(r.commands("begin_native_login"), 1);
    r.host.stop().await
}

/// The Machine is slow or refuses: then nobody knows what became of it.
#[tasks::test]
#[ignore = "staged service"]
async fn a_machine_browser_is_opened_and_stopped() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), "codex", true).await?;
    let capability = json!({"kind":"capability","supports_ipv4_only":true,"guarded_policy":true,"plugin_id":"machine-browser",
        "plugin_version":"1","generation_digest":"d","available":true,"max_instances":2});
    r.hears(json!({"event":"browser","browser":capability}))
        .await?;
    r.pump(300).await?;
    let size = || json!({"width":720,"height":1280,"scale":1});
    let open = of("fixture", "browser_open", size());
    let opened = r.apply("open", open.clone()).await?;
    assert_eq!(code(&opened), "accepted", "{opened}");
    assert_eq!(r.apply("open", open).await?, opened);
    assert_eq!(r.commands("browser {\"account_id\""), 1, "{:?}", r.other);
    let seen = r
        .look("accounts.browser", json!({"account_id":"fixture"}))
        .await?;
    let instance = seen["state"]["instance"].clone();
    assert_eq!(instance["account_id"], "fixture", "{seen}");
    let named = || json!({"machine_id":"fixture","instance":instance.clone()});
    let mut go = named();
    go["url"] = json!("https://example.invalid/");
    let gone = r.apply("go", of("fixture", "browser_navigate", go)).await?;
    assert_eq!(code(&gone), "unknown", "{gone}");
    let stop = r
        .apply("stop", of("fixture", "browser_hibernate", named()))
        .await?;
    assert_eq!(code(&stop), "accepted", "{stop}");
    let away = json!({"account_id":"fixture","machine_id":"elsewhere"});
    let away = r.ask("n-a", "", "accounts.browser", away).await?;
    ensure!(away.to_string().contains("browser_not_placed"), "{away}");
    let none = r
        .look("accounts.browser", json!({"account_id":"other"}))
        .await?;
    assert_eq!(none["admission"], "browser_not_enabled", "{none}");
    let none = of("other", "browser_open", size());
    assert_eq!(code(&r.apply("none", none).await?), "rejected");
    r.host.stop().await
}

/// The account is closed until a person opens it again.
#[tasks::test]
#[ignore = "staged service"]
async fn an_account_is_blocked_at_once() -> Result<()> {
    for all in [false, true] {
        let root = tempfile::tempdir()?;
        let mut r = rig(root.path(), "antigravity", all).await?;
        let blocked = |sure: bool| of("other", "control", json!({"action":"block","confirm":sure}));
        if !all {
            let said = r.apply("no", blocked(true)).await?;
            assert_eq!(code(&said), "machine_scope_denied", "{said}");
            let size = json!({"width":720,"height":1280,"scale":1});
            let said = r.apply("no", of("fixture", "browser_open", size)).await?;
            assert_eq!(code(&said), "machine_scope_denied", "{said}");
            r.host.stop().await?;
            continue;
        }
        for (op, account, action, why) in [
            ("unsure", "other", "block", "confirmation_required"),
            ("units", "other", "stop_units", "no_unconfirmed_fences"),
            ("unadmit", "other", "unadmit", "deployed_configuration"),
            // The old one had these controls for Antigravity only.
            ("codex", "fixture", "block", "account_unavailable"),
        ] {
            let said = r
                .apply(op, of(account, "control", json!({"action":action})))
                .await?;
            assert_eq!(code(&said), why, "{said}");
        }
        let status = json!({"tag":"status"});
        let before = accounts::other(&r.host, status.clone()).await?;
        let held = |view: &Value| {
            let holds = view["holds"].as_array().cloned().unwrap_or_default();
            holds
                .into_iter()
                .find(|h| h["reason"] == "end_account_workers")
        };
        ensure!(held(&before).is_none(), "{before}");
        let done = r.apply("block", blocked(true)).await?;
        assert_eq!(code(&done), "accepted", "{done}");
        assert_eq!(done["value"]["result"]["account"]["state"], "blocked");
        let after = accounts::other(&r.host, status.clone()).await?;
        let hold = held(&after).context("not blocked")?;
        // Once more changes nothing, and only a person opens it again.
        assert_eq!(code(&r.apply("again", blocked(true)).await?), "accepted");
        let units = of("other", "control", json!({"action":"stop_units"}));
        assert_eq!(code(&r.apply("more", units).await?), "accepted");
        assert_eq!(
            held(&accounts::other(&r.host, status).await?),
            Some(hold.clone())
        );
        let free = json!({"tag":"release","id":hold["id"],"reason":hold["reason"]});
        ensure!(held(&accounts::other(&r.host, free).await?).is_none());
        // The receipt of the first one does not close it again.
        assert_eq!(r.apply("block", blocked(true)).await?, done);
        let end = accounts::other(&r.host, json!({"tag":"status"})).await?;
        ensure!(held(&end).is_none(), "{end}");
        r.host.stop().await?;
    }
    Ok(())
}
