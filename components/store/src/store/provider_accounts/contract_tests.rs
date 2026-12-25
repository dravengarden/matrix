//! What the registry of accounts and all that hangs on it answer to a fixed list of
//! requests, recorded before one source holds the rows. Every entry has the answer or the
//! refusal, and the rows it changed. Accounts, keys and Machines are made up; an ID that is
//! different in each run gets a number, a time gets a word.
use std::collections::BTreeMap;

use anyhow::Result;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{Change, Mutation, MutationResult, Receipt, Registry};
use crate::provider_account::ProviderAccountId;
use crate::store::{StorageBackend, Store, observed_sql as sql};

mod browsers;
mod grants;
mod metadata;
mod native;
mod revocation;

const ANSWERS: &str = include_str!("contract_tests/answers.json");
const MACHINE: &str = "harbour";
const OTHER_MACHINE: &str = "island";

/// The rows that move together, with how many of the first columns are the key. Those of a
/// session are there because a sign-in and a transition write them in the same transaction.
const TABLES: [(&str, usize, &str); 28] = [
    (
        "provider_account_registries",
        1,
        "owner_user_id,revision,value",
    ),
    (
        "provider_account_operations",
        2,
        "owner_user_id,operation_id,request_hash,result",
    ),
    (
        "provider_login_operations",
        2,
        "owner_user_id,operation_id,request_hash,request_id,value",
    ),
    (
        "provider_native_generations",
        3,
        "owner_user_id,account_id,machine_id,generation",
    ),
    (
        "provider_native_login_renewals",
        3,
        "owner_user_id,account_id,machine_id,generation,request_id,reason,observed_at_ms,active,cleared_at_ms,superseded_by_generation,finalized_generation",
    ),
    (
        "provider_account_grants",
        2,
        "owner_user_id,operation_id,request_hash,value",
    ),
    (
        "provider_grant_routes",
        1,
        "commitment,owner_user_id,operation_id",
    ),
    (
        "provider_account_stops",
        3,
        "owner_user_id,operation_id,session_id,value",
    ),
    (
        "provider_account_agent_stops",
        4,
        "owner_user_id,operation_id,session_id,agent_no,value",
    ),
    (
        "provider_browser_shares",
        2,
        "owner_user_id,share_id,browser_key,label,created_ms,revision,deleting_ms,pending_reset",
    ),
    (
        "provider_browser_share_members",
        2,
        "owner_user_id,member,share_id,family",
    ),
    (
        "provider_browser_share_bindings",
        3,
        "owner_user_id,share_id,family,member",
    ),
    ("provider_legacy_browsers", 2, "owner_user_id,card_id"),
    (
        "provider_session_transitions",
        2,
        "owner_user_id,operation_id,session_id,value,finished",
    ),
    (
        "provider_session_transition_commits",
        2,
        "owner_user_id,operation_id,value",
    ),
    (
        "provider_session_transition_stops",
        2,
        "owner_user_id,operation_id,value",
    ),
    (
        "browser_placements",
        3,
        "owner_user_id,account_id,machine_id,instance_id,profile_revision,last_open_ms",
    ),
    (
        "browser_pending_navigations",
        1,
        "request_id,owner_user_id,browser_key,machine_id,instance_id,incarnation,observed_at_ms,started_at_ms",
    ),
    (
        "account_metadata",
        2,
        "owner_user_id,account_id,vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,identity_scope,fingerprint,agent_initiated_use",
    ),
    (
        "provider_accounts",
        2,
        "owner_user_id,account_id,entitlement_id",
    ),
    (
        "identities",
        2,
        "owner_user_id,identity_id,vendor,handle,display_label,source_account_id,revision",
    ),
    (
        "entitlements",
        2,
        "owner_user_id,entitlement_id,identity_id,vendor,kind,source_account_id,revision",
    ),
    (
        "quota_pools",
        2,
        "owner_user_id,quota_pool_id,entitlement_id,meter_kind,revision",
    ),
    (
        "quota_observation_pools",
        4,
        "owner_user_id,quota_pool_id,meter,observed_at_ms,verified_pool_key",
    ),
    (
        "identity_links",
        2,
        "owner_user_id,member_identity_id,primary_identity_id,vendor",
    ),
    (
        "identity_link_operations",
        2,
        "owner_user_id,operation_id,actor,request,before_id,after_id,result",
    ),
    ("provider_account_reset_schedules", 2, "owner_id,account_id"),
    (
        "sessions",
        1,
        "id,provider_account_id,provider_version,provider_generation_digest,provider_auth_generation,agent_session_id,status",
    ),
];

/// One row, by the names of its columns. A document is a value of its own.
type Row = Map<String, Value>;

fn is_uuid(text: &[u8]) -> bool {
    text.iter().enumerate().all(|(at, byte)| match at {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    })
}

/// The kind and the length of what is different in each run at the start of `text`.
fn varies(text: &[u8]) -> Option<(&'static str, usize)> {
    let ends = |len: usize| text.len() == len || !text[len].is_ascii_alphanumeric();
    let hex = |len: usize| {
        text.len() >= len && ends(len) && text[..len].iter().all(u8::is_ascii_hexdigit)
    };
    if text.len() >= 36 && ends(36) && is_uuid(&text[..36]) {
        return Some(("id", 36));
    }
    if hex(64) {
        return Some(("hash", 64));
    }
    if hex(32) {
        return Some(("id", 32));
    }
    for prefix in ["idn-", "ent-", "qpl-", "op-"] {
        if let Some(body) = text.strip_prefix(prefix.as_bytes()) {
            let len = body
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric())
                .count();
            if len == crate::model::short_id::TIER_M {
                return Some((prefix.trim_end_matches('-'), prefix.len() + len));
            }
        }
    }
    let now = text.starts_with(b"1") && text.len() >= 13 && ends(13);
    (now && text[..13].iter().all(u8::is_ascii_digit)).then_some(("time", 13))
}

pub(super) struct Book<'a> {
    pub(super) store: &'a Store,
    names: BTreeMap<String, String>,
    counts: BTreeMap<&'static str, usize>,
    rows: BTreeMap<String, Row>,
    log: Vec<Value>,
}

impl<'a> Book<'a> {
    async fn new(store: &'a Store) -> Self {
        let mut book = Self {
            store,
            names: BTreeMap::new(),
            counts: BTreeMap::new(),
            rows: BTreeMap::new(),
            log: Vec::new(),
        };
        // What a new Store has is not part of any answer.
        book.rows = book.all().await;
        book
    }

    /// `text` with a number for each ID. An unknown one gets its number, or with `peek` a mark.
    fn clean(&mut self, text: &str, peek: bool) -> String {
        let (bytes, mut out, mut at) = (text.as_bytes(), String::new(), 0);
        while at < bytes.len() {
            let start = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
            let Some((kind, len)) = start.then(|| varies(&bytes[at..])).flatten() else {
                let end = (at + 1..=bytes.len()).find(|end| text.is_char_boundary(*end));
                out.push_str(&text[at..end.unwrap()]);
                at = end.unwrap();
                continue;
            };
            let found = &text[at..at + len];
            if kind == "time" {
                out.push_str("<now>");
            } else if let Some(name) = self.names.get(found) {
                out.push_str(name);
            } else if peek {
                out.push_str("<new>");
            } else {
                let count = self.counts.entry(kind).or_default();
                *count += 1;
                let name = format!("<{kind} {count}>");
                out.push_str(&name);
                self.names.insert(found.to_owned(), name);
            }
            at += len;
        }
        out
    }

    fn cleaned(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.clean(text, false)),
            Value::Number(number) => match self.clean(&number.to_string(), false) {
                text if text == number.to_string() => value.clone(),
                text => Value::String(text),
            },
            Value::Array(all) => all.iter().map(|one| self.cleaned(one)).collect(),
            Value::Object(all) => {
                let all = all.iter();
                Value::Object(
                    all.map(|(key, one)| (self.clean(key, false), self.cleaned(one)))
                        .collect(),
                )
            }
            other => other.clone(),
        }
    }

    /// Every row of the group, by its table and its key.
    async fn all(&self) -> BTreeMap<String, Row> {
        let mut rows = BTreeMap::new();
        for (table, keys, columns) in TABLES {
            let columns: Vec<_> = columns.split(',').collect();
            let texts = columns.iter().map(|column| match *column {
                "finished" => "CASE WHEN finished THEN '1' ELSE '0' END".to_owned(),
                column => format!("COALESCE(CAST({column} AS TEXT),'null')"),
            });
            let texts = texts.collect::<Vec<_>>().join("||$1||");
            let query = format!("SELECT {texts} FROM {table}");
            macro_rules! read {
                ($db:expr) => {
                    sql::query_scalar::<_, String>(&query)
                        .bind("\u{1f}")
                        .fetch_all(&$db.pool)
                        .await
                        .unwrap()
                };
            }
            let found = match &self.store.backend {
                StorageBackend::Postgres(db) => read!(db),
                StorageBackend::Sqlite(db) => read!(db),
            };
            for line in found {
                let cells: Vec<_> = line.split('\u{1f}').collect();
                let key = format!("{table} {}", cells[..keys].join(" "));
                let row = columns.iter().zip(&cells).skip(keys).map(|(column, cell)| {
                    let document = cell.starts_with(['{', '[']);
                    let value = document.then(|| serde_json::from_str(cell).ok()).flatten();
                    ((*column).to_owned(), value.unwrap_or_else(|| json!(cell)))
                });
                rows.insert(key, row.collect());
            }
        }
        rows
    }

    /// Only what is different, by its path.
    fn differences(old: &Value, new: &Value, path: &str, out: &mut Map<String, Value>) {
        if old == new {
            return;
        }
        let (Value::Object(before), Value::Object(after)) = (old, new) else {
            out.insert(path.to_owned(), new.clone());
            return;
        };
        for key in before.keys().filter(|key| !after.contains_key(*key)) {
            out.insert(format!("{path}.{key}"), Value::Null);
        }
        for (key, new) in after {
            let old = before.get(key).unwrap_or(&Value::Null);
            Self::differences(old, new, &format!("{path}.{key}"), out);
        }
    }

    /// Note the answer and every row that is different since the last one.
    pub(super) async fn note<T: Serialize>(
        &mut self,
        request: &str,
        answer: Result<T>,
    ) -> Option<T> {
        let (noted, answer) = match answer {
            Ok(value) => (
                json!({"ok": serde_json::to_value(&value).unwrap()}),
                Some(value),
            ),
            Err(error) => {
                let text = format!("{error:#}");
                // Each database has words of its own for it.
                let own = text.contains("constraint") || text.contains("database");
                (
                    json!({"error": if own { "the database".to_owned() } else { text }}),
                    None,
                )
            }
        };
        let mut rows = self.all().await;
        let mut changes = Vec::new();
        for (key, row) in &mut rows {
            // An operation keeps the registry it left. Say it once.
            let owner = key.split(' ').nth(1).unwrap_or_default().to_owned();
            if key.starts_with("provider_account_operations ") && self.rows.get(key).is_none() {
                let kept = row["result"]["registry"].clone();
                let now = self.store.provider_accounts(&owner).await.unwrap();
                if kept == serde_json::to_value(&now).unwrap() {
                    changes.push((key.clone(), json!("the registry as it is now")));
                }
            }
            let old = self.rows.get(key);
            if old == Some(row) {
                continue;
            }
            let change = old.map_or_else(
                || {
                    let mut new = row.clone();
                    if let Some(result) = new.get_mut("result").and_then(Value::as_object_mut) {
                        result.remove("registry");
                    }
                    Value::Object(new)
                },
                |old| {
                    let mut out = Map::new();
                    for (column, new) in row.iter() {
                        Self::differences(&old[column], new, column, &mut out);
                    }
                    Value::Object(out)
                },
            );
            changes.push((key.clone(), change));
        }
        for key in self.rows.keys().filter(|key| !rows.contains_key(*key)) {
            changes.push((key.clone(), Value::Null));
        }
        self.rows = rows;
        let answered = self.cleaned(&noted);
        // The order of rows with new IDs must not depend on the IDs.
        let mut changes: Vec<_> = changes
            .into_iter()
            .map(|(key, change)| {
                let sorted = self.clean(&format!("{key} {change}"), true);
                (sorted, key, change)
            })
            .collect();
        changes.sort_by(|a, b| a.0.cmp(&b.0));
        let changed = changes.into_iter().map(|(_, key, change)| {
            let key = self.clean(&key, false);
            json!([key, self.cleaned(&change)])
        });
        let changed: Vec<_> = changed.collect();
        self.log
            .push(json!({"request": request, "answer": answered, "changed": changed}));
        answer
    }

    /// One change of the registry. The answer is what the operation keeps, and the same
    /// request gives it again.
    pub(super) async fn change(
        &mut self,
        owner: &str,
        operation: &str,
        change: Change,
    ) -> Option<Receipt> {
        let expected_revision = self.registry(owner).await.revision;
        let input = Mutation {
            expected_revision,
            change,
        };
        self.mutate(operation, owner, operation, &input).await
    }

    pub(super) async fn mutate(
        &mut self,
        request: &str,
        owner: &str,
        operation: &str,
        input: &Mutation,
    ) -> Option<Receipt> {
        let result = self
            .store
            .mutate_provider_accounts(owner, operation, input)
            .await;
        self.mutated(request, owner, operation, result).await
    }

    pub(super) async fn mutated(
        &mut self,
        request: &str,
        owner: &str,
        operation: &str,
        result: Result<MutationResult>,
    ) -> Option<Receipt> {
        let mut applied = None;
        let answer = match result {
            Ok(MutationResult::Applied(receipt)) => {
                let kept = self.store.provider_account_receipt(owner, operation).await;
                assert_eq!(kept.unwrap().as_ref(), Some(&receipt), "{request}");
                let answer =
                    json!({"applied": receipt.account_id, "share": receipt.browser_share_id});
                applied = Some(receipt);
                Ok(answer)
            }
            Ok(MutationResult::Conflict(registry)) => {
                assert_eq!(registry, self.registry(owner).await, "{request}");
                Ok(json!({"conflict": registry.revision}))
            }
            Ok(MutationResult::Invalid(code)) => Ok(json!({"invalid": code})),
            Err(error) => Err(error),
        };
        self.note(&format!("{owner}: {request}"), answer).await;
        applied
    }

    pub(super) async fn registry(&self, owner: &str) -> Registry {
        self.store.provider_accounts(owner).await.unwrap()
    }

    /// A new account of a new owner, who may also have sessions.
    pub(super) async fn owner(&mut self, owner: &str, provider: &str) -> ProviderAccountId {
        let user = crate::store::ProductUser {
            id: owner.into(),
            username: owner.into(),
            password_algo: "argon2id".into(),
            password_hash: "fixture".into(),
            created_at_ms: 0,
            updated_at_ms: 0,
            disabled_at_ms: None,
        };
        self.store.insert_user(&user).await.unwrap();
        self.create(owner, "create", provider).await
    }

    pub(super) async fn create(
        &mut self,
        owner: &str,
        operation: &str,
        provider: &str,
    ) -> ProviderAccountId {
        let change = Change::Create {
            provider_id: provider.into(),
            label: "Personal".into(),
        };
        self.change(owner, operation, change)
            .await
            .unwrap()
            .account_id
    }
}

/// The enrolled key of a made-up Machine, as the hash that admissions compare.
fn recipient(seed: u8) -> String {
    crate::digest::hex_sha256(public_key(seed).as_bytes())
}

fn public_key(seed: u8) -> String {
    use base64::Engine as _;
    let key = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([seed; 32]));
    base64::engine::general_purpose::STANDARD.encode(key.as_bytes())
}

async fn enrol(store: &Store, machine: &str, seed: u8) {
    let token = store
        .create_machine_enrollment(machine, "Fixture", 60)
        .await
        .unwrap();
    let key = public_key(seed);
    store
        .consume_machine_enrollment(&token, &format!("ssh-ed25519 {key}"), &key)
        .await
        .unwrap();
}

/// Every answer, one line for each request.
pub(super) async fn answers(store: &Store) -> String {
    enrol(store, MACHINE, 3).await;
    enrol(store, OTHER_MACHINE, 4).await;
    let mut book = Book::new(store).await;
    metadata::accounts(&mut book).await;
    metadata::identities(&mut book).await;
    native::vault(&mut book).await;
    native::sign_ins(&mut book).await;
    grants::journal(&mut book).await;
    browsers::placements(&mut book).await;
    browsers::shares(&mut book).await;
    revocation::portable(&mut book).await;
    revocation::native(&mut book).await;
    revocation::granted(&mut book).await;
    let lines: Vec<_> = book.log.iter().map(Value::to_string).collect();
    format!("[\n{}\n]\n", lines.join(",\n"))
}

pub(super) async fn same_answers(store: &Store) {
    let answers = answers(store).await;
    if let Some(path) = std::env::var_os("ACCOUNT_ANSWERS_RECORD") {
        std::fs::write(path, &answers).unwrap();
        return;
    }
    let [now, recorded] =
        [&answers, ANSWERS].map(|text| serde_json::from_str::<Vec<Value>>(text).unwrap());
    for (now, recorded) in now.iter().zip(&recorded) {
        assert_eq!(now, recorded);
    }
    assert_eq!(now.len(), recorded.len());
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
async fn sqlite_account_registry_contract() {
    let (store, _root) = opened("sqlite::memory:").await;
    same_answers(&store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_account_registry_contract() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    let (store, _root) = opened(&url).await;
    same_answers(&store).await;
}
