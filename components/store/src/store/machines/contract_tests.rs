//! What the registry of Machines answers to a fixed list of requests, recorded
//! before its rows move. All keys are made up. Tokens and times are not recorded.
use std::path::Path;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use crate::store::{MachineRecord, Store};

const ANSWERS: &str = include_str!("answers.json");
/// The Machines that the requests are about, beside those of a new Store.
const NEW: [&str; 4] = ["alpha", "beta", "gamma", "delta"];
const EPOCHS: [&str; 4] = ["one", "two", "three", "four"];

fn signing(name: &str) -> String {
    format!("ssh-ed25519 {}", STANDARD.encode(name))
}

fn encryption(seed: u8) -> String {
    let secret = x25519_dalek::StaticSecret::from([seed; 32]);
    STANDARD.encode(x25519_dalek::PublicKey::from(&secret).as_bytes())
}

fn answer<T: Into<Value>>(result: anyhow::Result<T>) -> Value {
    match result {
        Ok(value) => json!({"ok": value.into()}),
        Err(error) => json!({"error": format!("{error:#}")}),
    }
}

pub(super) struct Registry<'a> {
    store: &'a Store,
    /// The state directory of the Home, if its ledger has the rows.
    home: Option<&'a Path>,
    /// Those of a new Store, which get neutral names.
    first: Vec<MachineRecord>,
    seen: serde_json::Map<String, Value>,
    log: Vec<Value>,
}

impl<'a> Registry<'a> {
    async fn new(store: &'a Store, home: Option<&'a Path>) -> Self {
        let first = store.list_machines().await.unwrap();
        Self {
            store,
            home,
            first,
            seen: serde_json::Map::new(),
            log: Vec::new(),
        }
    }

    fn name(&self, id: &str) -> String {
        let first = self.first.iter().position(|machine| machine.id == id);
        first.map_or_else(|| id.to_owned(), |at| format!("first-{at}"))
    }

    /// Note the answer, and every Machine that is different since the last one.
    async fn note(&mut self, request: &str, answer: Value) {
        let mut changed = serde_json::Map::new();
        let all = self.store.list_machines().await.unwrap();
        let mut order = Vec::new();
        for machine in &all {
            let id = &machine.id;
            let mut epoch = Vec::new();
            for known in EPOCHS {
                if self
                    .store
                    .machine_connection_is_current(id, known)
                    .await
                    .unwrap()
                {
                    epoch.push(known);
                }
            }
            let inventory = self.store.machine_inventory(id).await.unwrap();
            assert_eq!(inventory, machine.inventory);
            let name = self.name(id);
            let state = json!({
                "display_name": if name == *id { machine.display_name.clone() } else { name.clone() },
                "connection_mode": machine.connection_mode,
                "platform": machine.platform,
                "architecture": machine.architecture,
                "status": machine.status,
                "inventory": inventory,
                "seen": machine.last_seen_at_ms.is_some(),
                "revoked": machine.revoked,
                "fingerprint": machine.fingerprint,
                "public_key": self.store.machine_public_key(id).await.unwrap(),
                "encryption_public_key":
                    self.store.machine_encryption_public_key(id).await.unwrap(),
                "epoch": epoch,
            });
            order.push(name.clone());
            if self.seen.get(&name) != Some(&state) {
                self.seen.insert(name.clone(), state.clone());
                changed.insert(name, state);
            }
        }
        let mut entry = json!({"request": request, "answer": answer, "changed": changed});
        let order = json!(order);
        if self.seen.get("order") != Some(&order) {
            entry["order"] = order.clone();
            self.seen.insert("order".into(), order);
        }
        self.log.push(entry);
    }

    /// Ask for a token. The recording says only that there is one.
    async fn token(&mut self, request: &str, id: &str, name: &str, ttl: i64) -> String {
        let token = self.store.create_machine_enrollment(id, name, ttl).await;
        let masked = token.as_ref().map(|token| format!("{} bytes", token.len()));
        let masked = masked.map_err(|error| anyhow::anyhow!("{error:#}"));
        self.note(request, answer(masked)).await;
        token.unwrap_or_default()
    }

    async fn enrol(&mut self, request: &str, token: &str, key: &str, encryption: &str) {
        let enrolled = self
            .store
            .consume_machine_enrollment(token, key, encryption)
            .await;
        let names = |id: &str| self.name(id);
        let enrolled = enrolled.map(
            |new| json!({"id": names(&new.id), "name": new.display_name, "key": new.fingerprint}),
        );
        self.note(request, answer(enrolled)).await;
    }

    async fn cancel(&mut self, request: &str, token: &str) {
        let done = self.store.cancel_machine_enrollment(token).await;
        self.note(request, answer(done)).await;
    }

    async fn bind(&mut self, request: &str, id: &str, key: &str, encryption: &str) {
        let done = self
            .store
            .bind_machine_encryption_public_key(id, key, encryption)
            .await;
        self.note(request, answer(done)).await;
    }

    async fn connect(&mut self, request: &str, id: &str, key: &str, epoch: &str) {
        let inventory = json!({"workspaces": [{"id": "p-1"}, {"id": "p-2"}], "epoch": epoch});
        let done = self
            .store
            .machine_connected(
                id,
                key,
                epoch,
                "linux",
                "x86_64",
                "outbound_wss",
                &inventory,
            )
            .await;
        self.note(request, answer(done)).await;
    }

    async fn seen(&mut self, request: &str, id: &str, epoch: &str, inventory: Option<Value>) {
        let current = self.store.machine_seen(id, epoch, inventory.as_ref()).await;
        self.note(request, answer(current)).await;
    }

    async fn disconnect(&mut self, request: &str, id: &str, epoch: &str, grace: i32) {
        let done = self.store.machine_disconnected(id, epoch, grace).await;
        self.note(request, answer(done)).await;
    }

    async fn expire(&mut self, request: &str) {
        let offline = self.store.expire_machine_reconnects().await;
        self.note(request, answer(offline)).await;
    }

    async fn revoke(&mut self, request: &str, id: &str) {
        let done = self.store.revoke_machine(id).await;
        self.note(request, answer(done)).await;
    }

    async fn lists(&mut self, request: &str) {
        let mut lists = serde_json::Map::new();
        for (name, enrolled) in [("all", false), ("enrolled", true)] {
            let mut keys = self.store.card_machine_keys(enrolled).await.unwrap();
            keys.sort();
            let keys = keys.into_iter().map(|(id, projects)| {
                let projects: Value = serde_json::from_str(&projects).unwrap();
                json!([self.name(&id), projects])
            });
            lists.insert(name.into(), keys.collect());
        }
        let stable = self.store.stable_machine_rows().await.unwrap();
        let stable = stable.into_iter().map(|(id, key, platform, arch, mode)| {
            json!([self.name(&id), key, platform, arch, mode])
        });
        lists.insert("stable".into(), stable.collect());
        let none = self.store.machine_inventory("unknown").await.unwrap();
        lists.insert("inventory_of_an_unknown_one".into(), none);
        self.note(request, Value::Object(lists)).await;
    }

    /// Let the time of every token run out.
    async fn tokens_run_out(&self) {
        if let Some(home) = self.home {
            let db = rusqlite::Connection::open(home.join("home.sqlite3")).unwrap();
            db.execute("UPDATE core_machines_tokens SET expires_at_ms=1", [])
                .unwrap();
            return;
        }
        let expire = if self.store.postgres_pool().is_some() {
            "UPDATE machine_enrollment_tokens SET expires_at=now()-interval '1 second'"
        } else {
            "UPDATE machine_enrollment_tokens SET expires_at_ms=1"
        };
        self.store.execute_for_test(expire).await.unwrap();
    }
}

async fn enrolment(registry: &mut Registry<'_>) {
    let [alpha, beta, gamma, delta] = NEW;
    let (key, other) = (signing("alpha key"), signing("another key"));
    for (request, id, name, ttl) in [
        ("a token for an invalid ID", "Alpha!", "Alpha", 60),
        ("a token for the reserved ID", "local", "Local", 60),
        ("a token without a name", alpha, "  ", 60),
        ("a token for too short a time", alpha, "Alpha", 59),
        ("a token for too long a time", alpha, "Alpha", 3601),
    ] {
        registry.token(request, id, name, ttl).await;
    }
    let old = registry.token("a token", alpha, " Alpha ", 60).await;
    let token = registry
        .token("a second token for the same ID", alpha, "Alpha", 3600)
        .await;
    let same = old == token;
    assert!(!same, "both requests gave the same token");
    registry
        .enrol("enrol with the replaced token", &old, &key, &encryption(1))
        .await;
    registry
        .enrol("enrol with a bad encryption key", &token, &key, "AAAA")
        .await;
    registry.enrol("enrol", &token, &key, &encryption(1)).await;
    registry
        .enrol("enrol with the used token", &token, &other, &encryption(1))
        .await;
    registry.cancel("cancel the used token", &token).await;
    registry
        .token("a token for an active Machine", alpha, "Alpha", 60)
        .await;

    let token = registry.token("a token to cancel", beta, "Beta", 60).await;
    registry.cancel("cancel nothing", " ").await;
    registry.cancel("cancel an unknown token", "unknown").await;
    registry.cancel("cancel", &format!(" {token}\n")).await;
    registry
        .enrol(
            "enrol with the cancelled token",
            &token,
            &other,
            &encryption(2),
        )
        .await;
    let token = registry
        .token("a token that runs out", gamma, "Gamma", 60)
        .await;
    registry.tokens_run_out().await;
    registry
        .enrol("enrol with the late token", &token, &other, &encryption(2))
        .await;
    let token = registry
        .token("a token for a malformed key", delta, "Delta", 60)
        .await;
    registry
        .enrol("enrol a malformed key", &token, "no key", &encryption(3))
        .await;
    let known = registry.first[0].id.clone();
    registry.revoke("revoke one without a key", &known).await;
    let token = registry
        .token("a token for the first Machine", &known, "Known", 60)
        .await;
    registry
        .enrol("enrol the first Machine", &token, &other, &encryption(4))
        .await;
}

async fn connection(registry: &mut Registry<'_>) {
    let [alpha, beta, ..] = NEW;
    let (key, other) = (signing("alpha key"), signing("another key"));
    registry
        .bind("bind for another identity", alpha, &other, &encryption(1))
        .await;
    registry
        .bind("bind another key", alpha, &key, &encryption(5))
        .await;
    registry.bind("bind a bad key", alpha, &key, "AAAA").await;
    registry
        .bind("bind the same key", alpha, &key, &encryption(1))
        .await;
    registry
        .bind("bind for an unknown one", beta, &key, &encryption(1))
        .await;

    registry
        .connect("connect another identity", alpha, &other, "one")
        .await;
    registry
        .connect("connect an unknown one", beta, &key, "one")
        .await;
    registry.connect("connect", alpha, &key, "one").await;
    registry.seen("seen", alpha, "one", None).await;
    let inventory = json!([{"component": "worker"}]);
    registry
        .seen("seen with an inventory", alpha, "one", Some(inventory))
        .await;
    registry
        .seen("seen by an old one", alpha, "two", None)
        .await;
    registry
        .disconnect("disconnect an old one", alpha, "two", 0)
        .await;
    registry.disconnect("disconnect", alpha, "one", 0).await;
    registry
        .seen("seen after the end", alpha, "one", None)
        .await;
    registry.expire("the grace is over").await;
    registry.expire("nothing is left to expire").await;
    registry.connect("connect again", alpha, &key, "two").await;
    registry
        .disconnect("disconnect with a grace", alpha, "two", 3600)
        .await;
    registry.expire("the grace is not over").await;
    registry
        .connect("connect in the grace", alpha, &key, "three")
        .await;
    registry
        .connect("connect over a connection", alpha, &key, "four")
        .await;
    registry
        .disconnect("the late end of the other", alpha, "three", 0)
        .await;
    registry.lists("the lists").await;
}

async fn revocation(registry: &mut Registry<'_>) {
    let [alpha, beta, ..] = NEW;
    let (key, other) = (signing("alpha key"), signing("another key"));
    registry.revoke("revoke the reserved ID", "local").await;
    registry.revoke("revoke an unknown one", beta).await;
    registry.revoke("revoke", alpha).await;
    registry.revoke("revoke again", alpha).await;
    registry
        .seen("seen when revoked", alpha, "four", None)
        .await;
    registry
        .connect("connect when revoked", alpha, &key, "one")
        .await;
    registry
        .bind("bind when revoked", alpha, &key, &encryption(1))
        .await;
    registry.lists("the lists without it").await;

    let token = registry
        .token("a token for a revoked one", alpha, "Alpha two", 60)
        .await;
    registry
        .enrol("enrol the revoked key", &token, &key, &encryption(1))
        .await;
    // The refusal did not use the token.
    registry
        .enrol("enrol a new key", &token, &signing("new"), &encryption(6))
        .await;
    registry
        .connect("connect with the old key", alpha, &key, "one")
        .await;
    registry
        .connect("connect with the new key", alpha, &signing("new"), "one")
        .await;
    let known = registry.first[0].id.clone();
    registry.revoke("revoke the first Machine", &known).await;
    let token = registry
        .token("a token for the first one again", &known, "Known", 60)
        .await;
    registry.cancel("cancel that one", &token).await;
    registry
        .enrol("enrol the first one again", &token, &other, &encryption(4))
        .await;
}

/// Every answer, one line for each request.
pub(super) async fn answers(store: &Store, home: Option<&Path>) -> String {
    let mut registry = Registry::new(store, home).await;
    registry.lists("a new Store").await;
    enrolment(&mut registry).await;
    connection(&mut registry).await;
    revocation(&mut registry).await;
    let lines: Vec<_> = registry.log.iter().map(Value::to_string).collect();
    format!("[\n{}\n]\n", lines.join(",\n"))
}

pub(super) async fn same_answers(store: &Store, home: Option<&Path>) {
    let answers = answers(store, home).await;
    for (now, recorded) in answers.lines().zip(ANSWERS.lines()) {
        assert_eq!(now, recorded);
    }
    assert!(answers == ANSWERS, "RECORDED\n{answers}END");
}

async fn opened(url: &str) -> (Store, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    (store, root)
}

#[tokio::test]
async fn sqlite_machine_contract() {
    let (store, _root) = opened("sqlite::memory:").await;
    same_answers(&store, None).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_machine_registry_contract() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    let (store, _root) = opened(&url).await;
    let answers = answers(&store, None).await;
    // PostgreSQL gives the keys of an inventory in an order of its own.
    let [now, recorded] =
        [&answers, ANSWERS].map(|text| serde_json::from_str::<Vec<Value>>(text).unwrap());
    for (now, recorded) in now.iter().zip(&recorded) {
        assert_eq!(now, recorded);
    }
    assert_eq!(now.len(), recorded.len());
}
