#![cfg(feature = "full")]

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::{SinkExt, StreamExt};
use p256::ecdsa::{Signature, SigningKey, signature::Signer as _};
use serde_json::{Value, json};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

struct Controller(Child);

#[tokio::test]
async fn project_check_http_rejects_old_epochs_and_retries_definite_refusals() {
    let mut fixture = Fixture::new().await;
    sqlx::query("INSERT INTO machines(id,display_name,connection_mode,platform,architecture) VALUES ('local','Local fixture','outbound_wss','linux','x86_64')")
        .execute(&fixture.store).await.unwrap();
    sqlx::query("UPDATE sessions SET machine_id='local'")
        .execute(&fixture.store)
        .await
        .unwrap();
    let (_controller, base) = fixture.start().await;
    let url = format!("{base}/api/code/sessions/source/checks");
    let stale = fixture
        .request(reqwest::Method::POST, &url)
        .json(&json!({"check":"lint", "operation":"test-request", "epoch":"old"}))
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), 409);
    assert_eq!(
        stale.json::<Value>().await.unwrap()["status"],
        "epoch_changed"
    );
    let checks = fixture.get(&url).await;
    assert_eq!(checks["runnable"], false);
    for _ in 0..2 {
        let refused = fixture
            .request(reqwest::Method::POST, &url)
            .json(&json!({"check":"lint", "operation":"test-request", "epoch":checks["epoch"]}))
            .send()
            .await
            .unwrap();
        assert_eq!(refused.status(), 503);
        assert_eq!(refused.json::<Value>().await.unwrap()["status"], "refused");
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn project_check_http_rejects_viewer_and_foreign_operator() {
    for (role, foreign, expected) in [("viewer", false, 403), ("operator", true, 404)] {
        let mut fixture = Fixture::new().await;
        sqlx::query("UPDATE settings SET value=?1 WHERE key='cowboy.permissions'")
            .bind(json!({"default_role":role, "grants":[]}).to_string())
            .execute(&fixture.store)
            .await
            .unwrap();
        if foreign {
            sqlx::query("INSERT INTO users(id,username,password_algo,password_hash) VALUES ('foreign-owner','foreign-owner','fixture','unused')")
                .execute(&fixture.store).await.unwrap();
            sqlx::query("UPDATE sessions SET owner_user_id='foreign-owner'")
                .execute(&fixture.store)
                .await
                .unwrap();
        }
        let (_controller, base) = fixture.start().await;
        let response = fixture
            .request(
                reqwest::Method::POST,
                &format!("{base}/api/code/sessions/source/checks"),
            )
            .json(&json!({"check":"lint", "operation":"must-not-start", "epoch":"old"}))
            .send()
            .await
            .unwrap();
        // Authorization must reject before even reaching the epoch handler.
        assert_eq!(response.status().as_u16(), expected, "{role}");
    }
}

struct Fixture {
    root: tempfile::TempDir,
    store: sqlx::SqlitePool,
    url: String,
    http: reqwest::Client,
    key: SigningKey,
    epoch: String,
    cookie: Option<String>,
}

impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", root.path().join("service.sqlite3").display());
        let options = url
            .parse::<sqlx::sqlite::SqliteConnectOptions>()
            .unwrap()
            .create_if_missing(true);
        let store = sqlx::SqlitePool::connect_with(options).await.unwrap();
        let mut migrations = sqlx::migrate!("../../migrations/sqlite");
        migrations.set_ignore_missing(true);
        migrations.run(&store).await.unwrap();
        sqlx::query("INSERT INTO machines(id,display_name,connection_mode,platform,architecture) VALUES ('offline-fixture','Fixture','outbound_wss','linux','x86_64')")
            .execute(&store).await.unwrap();
        // `retired` is a historical session of a retired card's default
        // account; the others run on a Provider that never had a card.
        for (id, provider) in [
            ("source", "fixture-agent"),
            ("destination", "fixture-agent"),
            ("retired", "codex"),
        ] {
            sqlx::query("INSERT INTO sessions(id,provider,machine_id,cwd,title,status,origin,agent_session_id) VALUES (?1,?4,'offline-fixture',?2,?1,'exited','web',?3)")
                .bind(id).bind(root.path().to_str().unwrap()).bind(format!("original-native-{id}")).bind(provider)
                .execute(&store).await.unwrap();
        }
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut fixture = Self {
            root,
            store,
            url,
            http: reqwest::Client::new(),
            key: SigningKey::random(&mut rand::rngs::OsRng),
            epoch: String::new(),
            cookie: None,
        };
        let (controller, base) = fixture.start().await;
        let token = std::fs::read_to_string(fixture.root.path().join("admin-setup.token")).unwrap();
        let setup = fixture
            .request(reqwest::Method::POST, &format!("{base}/api/auth/setup"))
            .json(&json!({"token":token.trim()}))
            .send()
            .await
            .unwrap();
        assert_eq!(setup.status(), 200);
        let registered = fixture
            .request(reqwest::Method::POST, &format!("{base}/api/auth/register"))
            .header("cookie", cookie(&setup, "cowboy_admin_setup="))
            .json(&json!({"account":"context-fixture","password":"Correct-horse-bat1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(registered.status(), 200);
        fixture.cookie = Some(cookie(&registered, "cowboy_user="));
        let owner = fixture.get(&format!("{base}/api/auth/me")).await;
        // Seed only this private fixture DB. Production ownership is assigned
        // by session creation, never by this test helper.
        sqlx::query("UPDATE sessions SET owner_user_id=?1")
            .bind(owner["user_id"].as_str().unwrap())
            .execute(&fixture.store)
            .await
            .unwrap();
        // Grants persist through the Controller's write-behind queue, and this
        // process is killed rather than drained.
        tokio::time::timeout(Duration::from_secs(5), async {
            while sqlx::query_scalar::<_, String>(
                "SELECT value FROM settings WHERE key = 'cowboy.permissions'",
            )
            .fetch_optional(&fixture.store)
            .await
            .unwrap()
            .is_none_or(|grants| !grants.contains("context-fixture"))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the owner grant reaches the database");
        drop(controller);
        fixture
    }

    /// Another process can take the free port before the Controller does. Then
    /// this one exits, and the other one may even answer, so its own log says
    /// who listens.
    async fn start(&mut self) -> (Controller, String) {
        for _ in 0..5 {
            if let Some(started) = self.start_on_a_free_port().await {
                return started;
            }
        }
        panic!("no port stayed free");
    }

    async fn start_on_a_free_port(&mut self) -> Option<(Controller, String)> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let log = std::fs::File::create(self.root.path().join("controller.log")).unwrap();
        let mut controller = Controller(
            Command::new(env!("CARGO_BIN_EXE_cowboy-controller"))
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .envs(
                    std::env::vars_os()
                        .filter(|(name, _)| name == "SSL_CERT_FILE" || name == "SSL_CERT_DIR"),
                )
                .env("COWBOY_PUBLIC_ORIGIN", "https://cowboy.example")
                .args([
                    "serve",
                    "--bind",
                    &address.to_string(),
                    "--product-auth-enabled=true",
                ])
                .args(["--database-url", &self.url])
                .arg("--data-dir")
                .arg(self.root.path())
                .arg("--workspace-root")
                .arg(self.root.path())
                .arg("--telemetry-dir")
                .arg(self.root.path().join("telemetry"))
                .stdin(Stdio::null())
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .unwrap(),
        );
        let base = format!("http://{address}");
        let said = || std::fs::read_to_string(self.root.path().join("controller.log")).unwrap();
        let listens = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if said().contains("WS/HTTP listening") {
                    let health = self.http.get(format!("{base}/healthz")).send();
                    if health.await.is_ok() {
                        return true;
                    }
                }
                if let Some(status) = controller.0.try_wait().unwrap() {
                    let said = said();
                    assert!(
                        said.contains("Address already in use"),
                        "controller {status}: {said}"
                    );
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the Controller does not listen: {}", said()));
        if !listens {
            return None;
        }
        let challenge: Value = self
            .http
            .get(format!("{base}/api/auth/browser/challenge"))
            .header("x-forwarded-proto", "https")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        self.epoch = challenge["epoch"].as_str().unwrap().to_owned();
        Some((controller, base))
    }

    fn browser_proof(&self, method: &str, target: &str) -> String {
        use rand::RngCore as _;
        let mut nonce = [0; 32];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let nonce = URL_SAFE_NO_PAD.encode(nonce);
        let public =
            URL_SAFE_NO_PAD.encode(self.key.verifying_key().to_encoded_point(false).as_bytes());
        let time = chrono::Utc::now().timestamp_millis();
        let message = format!(
            "cowboy-browser-proof-v1\n{}\nhttps://cowboy.example\n{public}\n{method}\n{target}\n{time}\n{nonce}",
            self.epoch
        );
        let signature: Signature = self.key.sign(message.as_bytes());
        URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({
                "key":public,"epoch":self.epoch,"origin":"https://cowboy.example","time":time,
                "nonce":nonce,"signature":URL_SAFE_NO_PAD.encode(signature.to_bytes())
            }))
            .unwrap(),
        )
    }

    fn request(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        let target = reqwest::Url::parse(url).unwrap();
        let proof = self.browser_proof(method.as_str(), target.path());
        let request = self
            .http
            .request(method, url)
            .header("x-forwarded-proto", "https")
            .header("origin", "https://cowboy.example")
            .header("x-cowboy-browser-proof", proof);
        if let Some(cookie) = &self.cookie {
            request.header("cookie", cookie)
        } else {
            request
        }
    }

    async fn get(&self, url: &str) -> Value {
        let response = self
            .request(reqwest::Method::GET, url)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }
}

fn cookie(response: &reqwest::Response, prefix: &str) -> String {
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with(prefix))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn session_context_cas_is_durable_and_first_send_replays_only_its_receipt() {
    let mut fixture = Fixture::new().await;
    let (controller, base) = fixture.start().await;
    let context_url = format!("{base}/api/sessions/destination/context");
    let edit = json!({"revision":0,"sources":["source"]});
    let (first, second) = tokio::join!(
        fixture
            .request(reqwest::Method::PUT, &context_url)
            .json(&edit)
            .send(),
        fixture
            .request(reqwest::Method::PUT, &context_url)
            .json(&edit)
            .send(),
    );
    let mut statuses = [
        first.unwrap().status().as_u16(),
        second.unwrap().status().as_u16(),
    ];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409]);
    let context = fixture.get(&context_url).await;
    assert_eq!(context["revision"], 1);
    // Links wait for a prompt: nothing is pending, and they survive a restart.
    assert_eq!(context["applied_revision"], 1);
    assert_eq!(context["pending_links"], json!(["source"]));
    drop(controller);

    let (controller, base) = fixture.start().await;
    let context_url = format!("{base}/api/sessions/destination/context");
    let restored = fixture.get(&context_url).await;
    assert_eq!(restored["revision"], 1);
    assert_eq!(restored["pending_links"], json!(["source"]));
    let send_url = format!("{context_url}/send");
    // Exercise the HTTP body budget used by inline attachments. Axum's default
    // 2 MiB limit would reject this before the context handler ran.
    let message = json!({"revision":1,"operation":"one-send","text":"continue","content":[{"type":"text","text":"x".repeat(2 * 1024 * 1024)}]});
    let send = fixture
        .request(reqwest::Method::POST, &send_url)
        .json(&message)
        .send()
        .await
        .unwrap();
    assert_eq!(send.status(), 202);
    let accepted: Value = send.json().await.unwrap();
    assert_eq!(accepted["state"], "accepted");
    assert_eq!(accepted["session_id"], "destination");
    let retry = fixture
        .request(reqwest::Method::POST, &send_url)
        .json(&message)
        .send()
        .await
        .unwrap();
    assert_eq!(retry.status(), 202);
    let replay: Value = retry.json().await.unwrap();
    assert_eq!(replay["operation"], accepted["operation"]);
    assert_eq!(replay["session_id"], accepted["session_id"]);
    let changed = fixture
        .request(reqwest::Method::POST, &send_url)
        .json(&json!({"revision":1,"operation":"one-send","text":"different"}))
        .send()
        .await
        .unwrap();
    assert_eq!(changed.status(), 409);
    assert_eq!(fixture.get(&context_url).await["applied_revision"], 2);
    let stale_edit = fixture
        .request(reqwest::Method::PUT, &context_url)
        .json(&json!({"revision":1,"sources":["source"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_edit.status(), 409);
    assert!(stale_edit.text().await.unwrap().contains("Context changed"));
    let saved: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key='session_context:destination'")
            .fetch_one(&fixture.store)
            .await
            .unwrap();
    let saved: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved["injection"]["cmid"], "context-one-send");
    assert_eq!(saved["delivery"]["state"], "accepted");
    assert_eq!(saved["injection"]["sources"][0]["session_id"], "source");
    let native: String =
        sqlx::query_scalar("SELECT agent_session_id FROM sessions WHERE id='source'")
            .fetch_one(&fixture.store)
            .await
            .unwrap();
    assert_eq!(native, "original-native-source");
    drop(controller);

    // A second restart must keep the receipt; retrying cannot reserve another
    // destination or submit another prompt under the same operation.
    let (_controller, base) = fixture.start().await;
    let replay = fixture
        .request(
            reqwest::Method::POST,
            &format!("{base}/api/sessions/destination/context/send"),
        )
        .json(&message)
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 202);
    assert_eq!(replay.json::<Value>().await.unwrap()["state"], "accepted");
    let clear = fixture
        .request(
            reqwest::Method::PUT,
            &format!("{base}/api/sessions/destination/context"),
        )
        .json(&json!({"revision":2,"sources":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(clear.status(), 200);
    assert_eq!(
        clear.json::<Value>().await.unwrap()["delivery"]["operation"],
        "one-send"
    );
    let retained = fixture
        .request(
            reqwest::Method::POST,
            &format!("{base}/api/sessions/destination/context/send"),
        )
        .json(&message)
        .send()
        .await
        .unwrap();
    assert_eq!(retained.status(), 202);
}

#[tokio::test]
async fn refused_fresh_agent_records_failure_and_releases_its_destination_fence() {
    let mut fixture = Fixture::new().await;
    let (_controller, base) = fixture.start().await;
    let context_url = format!("{base}/api/sessions/source/context");
    // A retired legacy card's default never becomes a next agent.
    let retired = fixture.request(reqwest::Method::PUT, &context_url).json(&json!({
        "revision":0,"sources":["source"],"next_agent":{
            "provider":"codex","provider_account_id":"default","machine_id":"offline-fixture","cwd":"missing-project","inherit_settings":false
        }
    })).send().await.unwrap();
    assert_eq!(retired.status(), 409);
    assert!(
        retired
            .text()
            .await
            .unwrap()
            .contains("named_account_required")
    );
    let saved = fixture.request(reqwest::Method::PUT, &context_url).json(&json!({
        "revision":0,"sources":["source"],"next_agent":{
            "provider":"fixture-agent","provider_account_id":"default","machine_id":"offline-fixture","cwd":"missing-project","inherit_settings":false
        }
    })).send().await.unwrap();
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());
    let sent = fixture
        .request(reqwest::Method::POST, &format!("{context_url}/send"))
        .json(&json!({"revision":1,"operation":"refused-fresh","text":"continue"}))
        .send()
        .await
        .unwrap();
    assert_eq!(sent.status(), 202);
    let receipt: Value = sent.json().await.unwrap();
    assert_eq!(receipt["state"], "failed");
    assert!(!receipt["error"].as_str().unwrap().is_empty());
    let source = fixture.get(&context_url).await;
    assert_eq!(source["revision"], 2);
    assert_eq!(source["delivery"]["state"], "failed");
    let saved: String = sqlx::query_scalar("SELECT value FROM settings WHERE key=?1")
        .bind(format!(
            "session_context:{}",
            receipt["session_id"].as_str().unwrap()
        ))
        .fetch_one(&fixture.store)
        .await
        .unwrap();
    let target: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(target["revision"], target["applied_revision"]);
    assert_eq!(target["delivery"]["state"], "failed");
    let clear = fixture
        .request(reqwest::Method::PUT, &context_url)
        .json(&json!({"revision":2,"sources":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(clear.status(), 200);
}

#[tokio::test]
async fn legacy_draft_send_cannot_strand_a_message_behind_a_staged_agent() {
    let mut fixture = Fixture::new().await;
    let draft = json!([{
        "id":"q1","cmid":"original-draft","text":"Continue",
        "content":[{"type":"image","mimeType":"image/png","data":"AQID"}]
    }]);
    sqlx::query("UPDATE sessions SET drafts = ?1 WHERE id = 'source'")
        .bind(draft.to_string())
        .execute(&fixture.store)
        .await
        .unwrap();
    let (_controller, base) = fixture.start().await;
    let staged = fixture
        .request(
            reqwest::Method::PUT,
            &format!("{base}/api/sessions/source/context"),
        )
        .json(&json!({
            "revision":0,"sources":["source"],"next_agent":{
                "provider":"fixture-agent","provider_account_id":"default",
                "machine_id":"offline-fixture","cwd":"missing-project","inherit_settings":false
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(staged.status(), 200);
    let dataset = fixture.get(&format!("{base}/api/sync/dataset")).await;
    let target = format!(
        "/ws?bootstrap=lazy&client_kind=browser&client_id=context-draft-fixture&dataset={}",
        dataset["dataset_id"].as_str().unwrap()
    );
    let mut request = format!("{}{target}", base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    headers.insert("cookie", fixture.cookie.as_ref().unwrap().parse().unwrap());
    headers.insert("origin", "https://cowboy.example".parse().unwrap());
    headers.insert("x-forwarded-proto", "https".parse().unwrap());
    headers.insert(
        "x-cowboy-browser-proof",
        fixture.browser_proof("GET", &target).parse().unwrap(),
    );
    headers.insert("sec-websocket-protocol", "cowboy-sync-v1".parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    socket
        .send(Message::Text(
            json!({
                "type":"activate_draft","session_id":"source","id":"q1","cmid":"legacy-draft-send"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let refusal = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["type"] == "command_result" && value["cmid"] == "legacy-draft-send" {
                return value;
            }
            assert!(
                value["state"] != "queue:source"
                    || value["value"]["queue"].as_array().is_none_or(Vec::is_empty),
                "the draft was put on the queue that the staged agent holds"
            );
        }
        panic!("socket closed before draft send result");
    })
    .await
    .expect("the stale draft send must receive a definite refusal");
    assert_eq!(refusal["outcome"], "rejected");
    for kind in ["request_send_queued", "force_push_queued"] {
        socket
            .send(Message::Text(
                json!({"type":kind,"session_id":"source","id":"q1","cmid":kind})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "command_result" && value["cmid"] == kind {
                    assert_eq!(value["outcome"], "rejected");
                    return;
                }
            }
            panic!("socket closed without the addressed refusal");
        })
        .await
        .expect("the queued send must receive a definite refusal");
    }
    let saved: String = sqlx::query_scalar("SELECT drafts FROM sessions WHERE id = 'source'")
        .fetch_one(&fixture.store)
        .await
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap(), draft);
}

#[tokio::test]
async fn inheritance_preflight_refusal_creates_no_destination_or_context_reservation() {
    let mut fixture = Fixture::new().await;
    let (_controller, base) = fixture.start().await;
    let context_url = format!("{base}/api/sessions/source/context");
    let saved = fixture.request(reqwest::Method::PUT, &context_url).json(&json!({
        "revision":0,"sources":["source"],"next_agent":{
            "provider":"fixture-agent","provider_account_id":"default","machine_id":"offline-fixture","cwd":"missing-project"
        }
    })).send().await.unwrap();
    assert_eq!(saved.status(), 200);
    let receipt = fixture
        .request(reqwest::Method::POST, &format!("{context_url}/send"))
        .json(&json!({"revision":1,"operation":"preflight-refused","text":"continue"}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(receipt["state"], "failed");
    let id = receipt["session_id"].as_str().unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sessions WHERE id=?1")
            .bind(id)
            .fetch_one(&fixture.store)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM settings WHERE key=?1")
            .bind(format!("session_context:{id}"))
            .fetch_one(&fixture.store)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        fixture.get(&context_url).await["delivery"]["state"],
        "failed"
    );
}

#[tokio::test]
async fn account_inventory_serves_older_web_clients_after_the_card_retirement() {
    let mut fixture = Fixture::new().await;
    let (_controller, base) = fixture.start().await;
    // The read-only `subscriptions` projection an older Web compares.
    let inventory = fixture.get(&format!("{base}/api/provider-accounts")).await;
    assert_eq!(inventory["display_preferences"]["revision"], 0);
    assert!(
        inventory["retired_default_providers"]
            .as_array()
            .unwrap()
            .contains(&json!("codex"))
    );
    let dataset = inventory["dataset"]["dataset_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let url = format!("{base}/api/provider-accounts");
    // A committed unrelated mutation whose operation id a legacy change reuses.
    let created = fixture
        .request(reqwest::Method::PUT, &url)
        .json(
            &json!({"operation":"reused-op","dataset":dataset,"expected_revision":0,
            "change":{"type":"create_browser_share","label":"Google"}}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200, "{}", created.text().await.unwrap());
    // An older tab's pending card change gets a JSON rejection it reconciles,
    // never another request's receipt.
    for (operation, change) in [
        (
            "old-tab",
            json!({"type":"set_legacy_browser_enabled","card":"anthropic","enabled":true}),
        ),
        (
            "old-tab-share",
            json!({"type":"set_browser_share","member":{"card":"openai"},"share_id":null}),
        ),
        (
            "reused-op",
            json!({"type":"set_browser_share","member":{"card":"openai"},"share_id":null}),
        ),
    ] {
        let response = fixture
            .request(reqwest::Method::PUT, &url)
            .json(&json!({"operation":operation,"dataset":dataset,"expected_revision":0,"change":change}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 422, "{operation}");
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["code"],
            "invalid_argument"
        );
    }
    // Another dataset's journal is not answered.
    let foreign = fixture
        .request(reqwest::Method::PUT, &url)
        .json(
            &json!({"operation":"old-tab","dataset":"another","expected_revision":0,
            "change":{"type":"set_legacy_browser_enabled","card":"anthropic","enabled":true}}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), 409);
}

#[tokio::test]
async fn a_retired_default_session_refuses_input_before_any_change() {
    let mut fixture = Fixture::new().await;
    let (_controller, base) = fixture.start().await;
    // A legacy interrupt queues nothing and cancels nothing.
    let response = fixture
        .request(
            reqwest::Method::POST,
            &format!("{base}/api/sessions/retired/prompt"),
        )
        .json(&json!({"text":"continue","delivery":"interrupt","operation":"retired-interrupt"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    assert!(
        response
            .text()
            .await
            .unwrap()
            .contains("retired legacy default account")
    );
}

#[tokio::test]
async fn wrap_up_http_receipts_and_ws_refusals_settle_authored_outbox() {
    let mut fixture = Fixture::new().await;
    let (_controller, base) = fixture.start().await;

    // 1. Invalid wrap_up operation IDs are rejected with 400.
    for bad_op in ["", "bad/slash", "bad space", &"a".repeat(129)] {
        let resp = fixture
            .request(
                reqwest::Method::POST,
                &format!("{base}/api/sessions/source/prompt"),
            )
            .json(&json!({
                "text": "please wrap up",
                "delivery": "wrap_up",
                "operation": bad_op,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "bad op {bad_op:?}");
    }

    // 2. Missing session returns 404.
    let missing = fixture
        .request(
            reqwest::Method::POST,
            &format!("{base}/api/sessions/no-such-session/prompt"),
        )
        .json(&json!({
            "text": "please wrap up",
            "delivery": "wrap_up",
            "operation": "wrap-missing-1",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);

    // 3. Valid wrap_up prompt returns 202 with delivery="wrap_up", and exact
    //    duplicate returns status="already_accepted" + delivery="wrap_up".
    let first = fixture
        .request(
            reqwest::Method::POST,
            &format!("{base}/api/sessions/source/prompt"),
        )
        .json(&json!({
            "text": "please wrap up",
            "delivery": "wrap_up",
            "operation": "wrap-op-1",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 202);
    let first_body: Value = first.json().await.unwrap();
    assert_eq!(first_body["delivery"], "wrap_up");
    assert!(
        matches!(first_body["status"].as_str(), Some("dispatched" | "queued")),
        "unexpected status: {first_body}"
    );
    assert_eq!(first_body["hinted"], false);

    let dup = fixture
        .request(
            reqwest::Method::POST,
            &format!("{base}/api/sessions/source/prompt"),
        )
        .json(&json!({
            "text": "please wrap up",
            "delivery": "wrap_up",
            "operation": "wrap-op-1",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup.status(), 202);
    let dup_body: Value = dup.json().await.unwrap();
    assert_eq!(dup_body["delivery"], "wrap_up");
    assert_eq!(dup_body["status"], "already_accepted");
    assert_eq!(dup_body["hinted"], false);

    // 4. WebSocket wrap_up refusals settle authored cmid with CommandResult::Rejected.
    let dataset = fixture.get(&format!("{base}/api/sync/dataset")).await;
    let target = format!(
        "/ws?bootstrap=lazy&client_kind=browser&client_id=wrap-up-refusal-fixture&dataset={}",
        dataset["dataset_id"].as_str().unwrap()
    );
    let mut request = format!("{}{target}", base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    headers.insert("cookie", fixture.cookie.as_ref().unwrap().parse().unwrap());
    headers.insert("origin", "https://cowboy.example".parse().unwrap());
    headers.insert("x-forwarded-proto", "https".parse().unwrap());
    headers.insert(
        "x-cowboy-browser-proof",
        fixture.browser_proof("GET", &target).parse().unwrap(),
    );
    headers.insert("sec-websocket-protocol", "cowboy-sync-v1".parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();

    for (cmid, payload) in [
        (
            "ws-wrap-conflict",
            json!({
                "type": "submit",
                "session_id": "source",
                "text": "hello",
                "cmid": "ws-wrap-conflict",
                "force": true,
                "wrap_up": true,
            }),
        ),
        (
            "ws-wrap-empty",
            json!({
                "type": "submit",
                "session_id": "source",
                "text": "   \u{feff}  ",
                "cmid": "ws-wrap-empty",
                "wrap_up": true,
            }),
        ),
    ] {
        socket
            .send(Message::Text(payload.to_string().into()))
            .await
            .unwrap();
        let refusal = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "command_result" && value["cmid"] == cmid {
                    return value;
                }
            }
            panic!("socket closed before command_result for {cmid}");
        })
        .await
        .expect("wrap_up refusal must settle authored cmid");
        assert_eq!(refusal["outcome"], "rejected", "{cmid}");
    }
}
