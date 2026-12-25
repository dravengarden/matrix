//! What every gate of an account answers for each thing the controls may know
//! about its hold. Recorded before the holds got a source of their own; a
//! changed line is a changed decision. Record on purpose with `RECORD_HOLDS=1`.
use super::*;
use crate::store::{DomainPlace, account_controls::test_home};
use std::path::Path;

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/server/provider_accounts/controls/tests/hold_gate_tests.json"
);
const NOW: i64 = 1_000_000;
const UNREADABLE: &str = "ALTER TABLE provider_account_controls RENAME TO gone";
const UNKNOWN: &str = "PRAGMA ignore_check_constraints = ON; \
                       UPDATE provider_account_controls SET state = 'made_up'";

/// What happened before the gates are asked.
const CASES: [&str; 25] = [
    "nothing stored",
    "ok",
    "verification_required",
    "location_unsupported",
    "rate_limited",
    "suspended",
    "blocked",
    "unknown_refusal",
    "needs_attention",
    "limit without an end",
    "limit ended",
    "limit ended, holds off",
    "unknown sign-in",
    "never loaded",
    "never loaded, blocked",
    "unreadable",
    "unreadable, blocked",
    "readable again",
    "unknown state",
    "ok lost",
    "blocked lost",
    "signal pending",
    "signal recorded",
    "restore not dealt with",
    "not admitted",
];

/// Run a statement where the holds are.
async fn store(controls: &Controls, root: &Path, sql: &str) {
    if controls.store.holds_place().await == DomainPlace::Home {
        test_home::execute(root, sql);
    } else {
        controls.store.execute_for_test(sql).await.unwrap();
    }
}

async fn move_holds(controls: &Controls, root: &Path) {
    let ledger = test_home::open(root);
    let moved = test_home::move_out(&controls.store, &ledger, root);
    moved.await.unwrap();
}

async fn put(controls: &Controls, provider: &str, state: AccountState, until: Option<i64>) {
    let none = initial(ACCOUNT, "owner", provider);
    let entered = controls.enter(&none, state, "test", until, None, false);
    entered.await.unwrap();
}

/// The controls of one account after `case`.
async fn after(
    case: &str,
    provider: &str,
    moved: bool,
) -> (Arc<Fake>, Controls, tempfile::TempDir) {
    let (fake, mut controls, root) = fixture().await;
    if moved {
        move_holds(&controls, root.path()).await;
    }
    *fake.clock.lock() = Some(NOW);
    for (meta, _) in fake.sessions.lock().values_mut() {
        meta.provider = provider.into();
    }
    let blocked = AccountState::Blocked;
    match case {
        "nothing stored" => {}
        "limit without an end" => put(&controls, provider, AccountState::RateLimited, None).await,
        "rate_limited" => {
            put(
                &controls,
                provider,
                AccountState::RateLimited,
                Some(NOW + 1),
            )
            .await;
        }
        "limit ended" | "limit ended, holds off" => {
            let off = case.ends_with("off");
            fake.limit_only.store(off, Ordering::Relaxed);
            put(
                &controls,
                provider,
                AccountState::RateLimited,
                Some(NOW - 1),
            )
            .await;
        }
        "unknown sign-in" => {
            let meta = meta(&fake, "s1");
            controls.begin_signal(&meta);
            let refusal = crate::account_controls::claude_hold::ClaudeRefusal::Login;
            controls.hold_claude(&meta, refusal, None).await;
        }
        "never loaded" | "never loaded, blocked" => {
            if case.ends_with("blocked") {
                put(&controls, provider, blocked, None).await;
            }
            controls = Controls::new(fake.clone(), controls.store.clone(), Arc::default());
        }
        "unreadable" | "unreadable, blocked" | "readable again" => {
            if case.ends_with("blocked") {
                put(&controls, provider, blocked, None).await;
            }
            store(&controls, root.path(), UNREADABLE).await;
            controls.refresh().await.unwrap_err();
            if case == "readable again" {
                let back = "ALTER TABLE gone RENAME TO provider_account_controls";
                store(&controls, root.path(), back).await;
                controls.refresh().await.unwrap();
            }
        }
        "unknown state" => {
            put(&controls, provider, AccountState::Ok, None).await;
            store(&controls, root.path(), UNKNOWN).await;
            controls.refresh().await.unwrap_err();
        }
        "ok lost" | "blocked lost" => {
            let state = if case == "ok lost" {
                AccountState::Ok
            } else {
                blocked
            };
            put(&controls, provider, state, None).await;
            store(
                &controls,
                root.path(),
                "DELETE FROM provider_account_controls",
            )
            .await;
            controls.refresh().await.unwrap();
        }
        "signal pending" => controls.begin_signal(&meta(&fake, "s1")),
        "signal recorded" => {
            controls.begin_signal(&meta(&fake, "s1"));
            controls.end_signal(ACCOUNT);
        }
        "restore not dealt with" => fake.hold_after_restore.store(true, Ordering::Relaxed),
        "not admitted" => fake.admitted.lock().clear(),
        state => {
            put(
                &controls,
                provider,
                AccountState::parse(state).unwrap(),
                None,
            )
            .await
        }
    }
    (fake, controls, root)
}

/// The refusal of each gate; `null` is an open one.
fn gates(controls: &Controls, meta: &SessionMeta) -> Value {
    json!({
        "transport": controls.refusal(meta),
        "queue": controls.parked_reason(meta),
        "handoff": controls.handoff_reason(meta),
        "revival": controls.revival_gate(meta).err(),
    })
}

async fn answers(case: &str, provider: &str, moved: bool) -> Value {
    let (fake, controls, _root) = after(case, provider, moved).await;
    let meta = meta(&fake, "s1");
    let first = gates(&controls, &meta);
    let blocked = controls.cache.blocked(&controls.store, ACCOUNT).await;
    let dispatch = controls.before_dispatch("s1").await.err();
    let stored = controls.store.account_control(ACCOUNT).await;
    let stored = stored.map(|row| row.map(|row| (row.state, row.reason, row.revision)));
    json!({
        "gates": first,
        "blocked": format!("{blocked:?}"),
        "dispatch": dispatch,
        "after the dispatch": gates(&controls, &meta),
        "stored": stored.map_or_else(|_| "unreadable".into(), |row| format!("{row:?}")),
    })
}

/// The commands the account's Machine gets when `state` starts and ends.
async fn stops(state: AccountState, moved: bool) -> Value {
    let (fake, controls, root) = fixture().await;
    if moved {
        move_holds(&controls, root.path()).await;
    }
    fake.connected.lock().insert("ovh".into());
    put(&controls, "claude-code", state, None).await;
    settle(&controls).await;
    let confirmed = controls.stop_confirmed(ACCOUNT);
    put(&controls, "claude-code", AccountState::Ok, None).await;
    settle(&controls).await;
    let sent: Vec<_> = fake.fences.lock().iter().map(|(_, f)| f.action).collect();
    json!({"sent": sent, "stop confirmed": confirmed,
        "stop confirmed after the release": controls.stop_confirmed(ACCOUNT)})
}

async fn all(moved: bool) -> Value {
    let mut all = serde_json::Map::new();
    for provider in ["claude-code", "antigravity", "codex"] {
        let mut cases = serde_json::Map::new();
        for case in CASES {
            if case == "unknown sign-in" && provider != "claude-code" {
                continue;
            }
            cases.insert(case.into(), answers(case, provider, moved).await);
        }
        all.insert(provider.into(), Value::Object(cases));
    }
    let mut machines = serde_json::Map::new();
    for state in AccountState::ALL {
        machines.insert(state.as_str().into(), stops(state, moved).await);
    }
    all.insert("machine".into(), Value::Object(machines));
    Value::Object(all)
}

#[tokio::test]
async fn every_gate_answers_as_recorded() {
    let now = all(false).await;
    if std::env::var_os("RECORD_HOLDS").is_some() {
        std::fs::write(FILE, serde_json::to_string_pretty(&now).unwrap() + "\n").unwrap();
        return;
    }
    compare(&now);
}

#[tokio::test]
async fn every_gate_answers_the_same_from_the_ledger() {
    compare(&all(true).await);
}

fn compare(now: &Value) {
    let before: Value = serde_json::from_str(include_str!("hold_gate_tests.json")).unwrap();
    for (part, cases) in before.as_object().unwrap() {
        for (case, answers) in cases.as_object().unwrap() {
            assert_eq!(&now[part][case], answers, "{part}, {case}");
        }
    }
    assert_eq!(now, &before);
}

/// Whatever is not known for certain is closed at every gate.
#[tokio::test]
async fn an_uncertain_hold_closes_every_gate() {
    for provider in ["claude-code", "antigravity"] {
        for case in [
            "never loaded",
            "never loaded, blocked",
            "unreadable",
            "unreadable, blocked",
            "unknown state",
            "blocked lost",
            "signal pending",
        ] {
            for moved in [false, true] {
                let (fake, controls, _root) = after(case, provider, moved).await;
                let answers = gates(&controls, &meta(&fake, "s1"));
                for (gate, refusal) in answers.as_object().unwrap() {
                    assert!(refusal.is_string(), "{provider}, {case}: {gate} is open");
                }
            }
        }
    }
}
