//! What the Store's own readers of an account's hold answer inside their
//! transactions, and what each write makes of the stored one. Recorded before
//! the holds got a source of their own; a changed line is a changed decision.
//! Record on purpose with `RECORD_HOLDS=1`.
use super::account_controls::{Raise, StateChange, test_home};
use super::background_commands::types::{AdmitBackgroundCommand, AdmitBackgroundCommandOutcome};
use super::provider_accounts::portable::{PortableCall, Use};
use super::provider_accounts::{Change, Mutation, MutationResult};
use super::*;
use crate::account_controls::AccountState;
use crate::provider_account::{AccountFenceAction, ProviderAccountId};
use crate::store::observed_sql as sql;
use serde_json::{Value, json};

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/store/hold_reader_tests.json"
);
const OWNER: &str = "0123456789abcdef0123456789abcdef";
const SESSION: &str = "sess-holdreaders";
const CONTROLS: &str = "provider_account_controls";

struct Book {
    store: Store,
    /// Where the Home is, if its ledger has the holds.
    home: Option<std::path::PathBuf>,
    account: ProviderAccountId,
    provider: &'static str,
}

impl Book {
    async fn run(&self, sql: &str) {
        match &self.home {
            Some(dir) if sql.contains("provider_account_") => test_home::execute(dir, sql),
            _ => self.store.execute_for_test(sql).await.unwrap(),
        }
    }

    async fn registry(&self, change: Change) -> ProviderAccountId {
        change_registry(&self.store, change).await
    }

    async fn set(&self, state: AccountState) {
        let change = StateChange {
            account_id: self.account.as_str(),
            owner_user_id: OWNER,
            provider_id: self.provider,
            state,
            reason: "before",
            until_ms: None,
            expected_revision: None,
            fence: None,
            now_ms: 10,
        };
        self.store.set_account_state(&change).await.unwrap();
    }

    async fn forget(&self) {
        for table in [CONTROLS, "provider_account_fences"] {
            self.run(&format!("DELETE FROM {table}")).await;
        }
    }

    /// Whether a workflow or a child agent may use the account.
    async fn child(&self) -> String {
        use super::child_capacity::{check_account_active_pg, check_account_active_sqlite};
        let account = self.account.as_str();
        let answer = match &self.store.backend {
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin(&db.pool).await.unwrap();
                check_account_active_pg(&mut tx, OWNER, account).await
            }
            StorageBackend::Sqlite(db) => {
                let mut tx = sql::begin(&db.pool).await.unwrap();
                check_account_active_sqlite(&mut tx, OWNER, account).await
            }
        };
        answer.map_or_else(|_| "error".into(), |open| open.to_string())
    }

    async fn command(&self) -> String {
        let admit = AdmitBackgroundCommand {
            command_id: "bg-holdreaders".into(),
            session_id: SESSION.into(),
            owner_user_id: OWNER.into(),
            provider_account_id: self.account.as_str().into(),
            target_machine_id: "hawk".into(),
            operation_id: "op".into(),
            args_hash: "hash".into(),
            expected_clear_generation: None,
            command_preview: "true".into(),
            cwd: "/tmp".into(),
            deadline_ms: 2_000_000,
            now_ms: 1_000_000,
        };
        let answer = match self.store.admit_background_command(admit).await {
            Ok(AdmitBackgroundCommandOutcome::Refused { code, .. }) => code.into(),
            Ok(AdmitBackgroundCommandOutcome::Admitted(_)) => "admitted".into(),
            Ok(AdmitBackgroundCommandOutcome::Replayed(_)) => "replayed".into(),
            Err(_) => "error".into(),
        };
        self.run("DELETE FROM background_commands").await;
        answer
    }

    /// One reading of the account's usage, and whether its action ran.
    async fn usage(&self) -> String {
        let mut ran = false;
        let answer = self.store.with_portable_account(
            OWNER,
            &self.account,
            Use::Observe,
            PortableCall::Usage,
            |_| true,
            || {
                ran = true;
                async { Ok(()) }
            },
        );
        let answer = match answer.await {
            Ok(()) => "admitted".into(),
            Err(error) => match error.to_string() {
                code if code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => code,
                _ => "error".into(),
            },
        };
        assert_eq!(ran, answer == "admitted", "{answer}");
        answer
    }

    async fn readers(&self) -> Value {
        let one = self.store.account_control(self.account.as_str()).await;
        let all = self.store.account_controls().await;
        json!({
            "child": self.child().await,
            "command": self.command().await,
            "usage": self.usage().await,
            "one": one.map_or_else(|_| "error".into(), |row| format!("{:?}", row.map(|r| r.state))),
            "all": all.map_or_else(|_| "error".into(), |rows| rows.len().to_string()),
        })
    }

    /// The stored hold and the commands owed to the Machine.
    async fn stored(&self) -> String {
        let row = self.store.account_control(self.account.as_str()).await;
        let row = row.unwrap().map(|row| {
            let until = row.until_ms.map_or("no end".into(), |at| at.to_string());
            format!(
                "{} r{} {:?} {until}",
                row.state.as_str(),
                row.revision,
                row.reason
            )
        });
        let fences = self.store.account_fences().await.unwrap();
        let fences: Vec<_> = fences.iter().map(|f| (f.action, f.state)).collect();
        format!("{} {fences:?}", row.unwrap_or_else(|| "none".into()))
    }

    /// Every hold a row can hold, read inside each transaction.
    async fn read_all(&self) -> Value {
        let mut out = serde_json::Map::new();
        self.forget().await;
        out.insert("nothing stored".into(), self.readers().await);
        for state in AccountState::ALL {
            self.set(state).await;
            out.insert(state.as_str().into(), self.readers().await);
        }
        let postgres = matches!(self.store.backend, StorageBackend::Postgres(_));
        let unknown = format!("UPDATE {CONTROLS} SET state = 'made_up'");
        if postgres {
            let check = format!("{CONTROLS}_state_check");
            self.run(&format!("ALTER TABLE {CONTROLS} DROP CONSTRAINT {check}"))
                .await;
            self.run(&unknown).await;
        } else {
            self.run(&format!("PRAGMA ignore_check_constraints = ON; {unknown}"))
                .await;
        }
        out.insert("unknown state".into(), self.readers().await);
        self.run(&format!("ALTER TABLE {CONTROLS} RENAME TO gone"))
            .await;
        out.insert("unreadable".into(), self.readers().await);
        self.run(&format!("ALTER TABLE gone RENAME TO {CONTROLS}"))
            .await;
        self.forget().await;
        if postgres {
            let states = AccountState::ALL.map(|state| format!("'{}'", state.as_str()));
            let check = format!(
                "{CONTROLS}_state_check CHECK (state IN ({}))",
                states.join(",")
            );
            self.run(&format!("ALTER TABLE {CONTROLS} ADD CONSTRAINT {check}"))
                .await;
        }
        let id = self.account.clone();
        for (what, change) in [
            (
                "disabled",
                Change::SetEnabled {
                    id: id.clone(),
                    enabled: false,
                },
            ),
            (
                "enabled",
                Change::SetEnabled {
                    id: id.clone(),
                    enabled: true,
                },
            ),
            ("revoking", Change::BeginRevocation { id }),
        ] {
            self.registry(change).await;
            out.insert(what.into(), self.readers().await);
            self.set(AccountState::Blocked).await;
            out.insert(format!("{what}, blocked"), self.readers().await);
            self.forget().await;
        }
        Value::Object(out)
    }

    /// What a signal of the provider makes of each stored hold.
    async fn raise_all(&self) -> Value {
        let machines = ["host-b".to_owned()];
        let mut out = serde_json::Map::new();
        for from in std::iter::once(None).chain(AccountState::ALL.map(Some)) {
            for to in AccountState::ALL {
                for stop_units in [false, true] {
                    self.forget().await;
                    if let Some(from) = from {
                        self.set(from).await;
                    }
                    let until = (to == AccountState::RateLimited).then_some(500);
                    let raise = Raise {
                        account_id: self.account.as_str(),
                        owner_user_id: OWNER,
                        provider_id: self.provider,
                        state: (to, "signal", until),
                        stop_units,
                        machines: &machines,
                        now_ms: 20,
                    };
                    let written = self.store.raise_account_state(&raise).await.unwrap();
                    let from = from.map_or("none", AccountState::as_str);
                    let stop = if stop_units { ", stop" } else { "" };
                    out.insert(
                        format!("{from}, signal {}{stop}", to.as_str()),
                        json!(format!("{written}: {}", self.stored().await)),
                    );
                }
            }
        }
        Value::Object(out)
    }

    /// What a person's change makes of the stored hold, by revision.
    async fn enter_all(&self) -> Value {
        let machines = ["host-b".to_owned()];
        let mut out = serde_json::Map::new();
        for stored in [false, true] {
            for expected_revision in [None, Some(0), Some(1), Some(2)] {
                for (state, action) in [
                    (AccountState::Blocked, AccountFenceAction::Stop),
                    (AccountState::Ok, AccountFenceAction::Admit),
                ] {
                    self.forget().await;
                    if stored {
                        self.set(AccountState::VerificationRequired).await;
                    }
                    let change = StateChange {
                        account_id: self.account.as_str(),
                        owner_user_id: OWNER,
                        provider_id: self.provider,
                        state,
                        reason: "person",
                        until_ms: None,
                        expected_revision,
                        fence: Some((action, &machines)),
                        now_ms: 20,
                    };
                    let written = self.store.set_account_state(&change).await.unwrap();
                    let before = if stored { "held" } else { "none" };
                    out.insert(
                        format!("{before}, {} over {expected_revision:?}", state.as_str()),
                        json!(format!("{}: {}", written.is_some(), self.stored().await)),
                    );
                }
            }
        }
        Value::Object(out)
    }
}

async fn change_registry(store: &Store, change: Change) -> ProviderAccountId {
    let input = Mutation {
        expected_revision: store.provider_accounts(OWNER).await.unwrap().revision,
        change,
    };
    let operation = uuid::Uuid::new_v4().to_string();
    let changed = store.mutate_provider_accounts(OWNER, &operation, &input);
    match changed.await.unwrap() {
        MutationResult::Applied(receipt) => receipt.account_id,
        other => panic!("{other:?}"),
    }
}

async fn answers(url: &str, moved: bool) -> Value {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let session = serde_json::from_value(json!({
        "id": SESSION, "provider": "antigravity", "machine_id": "hawk", "cwd": "/tmp",
        "title": "holds", "origin": "api", "status": "running",
    }));
    store.insert_session(&session.unwrap()).await.unwrap();
    let ledger = moved.then(|| test_home::open(root.path()));
    if let Some(ledger) = &ledger {
        let moved = test_home::move_out(&store, ledger, root.path()).await;
        moved.unwrap();
    }
    let mut out = serde_json::Map::new();
    for provider in ["claude-code", "antigravity", "codex"] {
        let create = Change::Create {
            provider_id: provider.into(),
            label: provider.into(),
        };
        let account = change_registry(&store, create).await;
        let book = Book {
            store: store.clone(),
            home: moved.then(|| root.path().to_owned()),
            account,
            provider,
        };
        let mut part = serde_json::Map::new();
        if provider == "claude-code" {
            part.insert("signals".into(), book.raise_all().await);
            part.insert("changes".into(), book.enter_all().await);
        }
        part.insert("readers".into(), book.read_all().await);
        out.insert(provider.into(), Value::Object(part));
    }
    Value::Object(out)
}

fn compare(now: &Value) {
    let before: Value = serde_json::from_str(include_str!("hold_reader_tests.json")).unwrap();
    for (provider, parts) in before.as_object().unwrap() {
        for (part, cases) in parts.as_object().unwrap() {
            for (case, answer) in cases.as_object().unwrap() {
                assert_eq!(&now[provider][part][case], answer, "{provider}, {case}");
            }
        }
    }
    assert_eq!(now, &before);
}

#[tokio::test]
async fn holds_are_read_and_changed_as_recorded() {
    let now = answers("sqlite::memory:", false).await;
    if std::env::var_os("RECORD_HOLDS").is_some() {
        std::fs::write(FILE, serde_json::to_string_pretty(&now).unwrap() + "\n").unwrap();
        return;
    }
    compare(&now);
}

/// The same from the ledger. Child agents, workflows and background commands do not
/// ask it yet, so they get no account that has a control, or none.
#[tokio::test]
async fn holds_in_the_ledger_are_read_and_changed_as_recorded() {
    let mut now = answers("sqlite::memory:", true).await;
    let before: Value = serde_json::from_str(include_str!("hold_reader_tests.json")).unwrap();
    for (provider, parts) in before.as_object().unwrap() {
        for (case, recorded) in parts["readers"].as_object().unwrap() {
            let answers = &mut now[provider]["readers"][case];
            assert_eq!(answers["child"], "false", "{provider}, {case}");
            let refusal = match recorded["command"].as_str().unwrap() {
                "account_unavailable" => "account_unavailable",
                _ => "account_suspended",
            };
            assert_eq!(answers["command"], refusal, "{provider}, {case}");
            for closed in ["child", "command"] {
                answers[closed] = recorded[closed].clone();
            }
        }
    }
    compare(&now);
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_holds_are_read_and_changed_as_recorded() {
    compare(&answers(&std::env::var("MATRIX_TEST_POSTGRES_URL").unwrap(), false).await);
}
