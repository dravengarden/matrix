//! What a collection of a named Claude account sends and what becomes of each
//! answer, recorded before the usage rows and the Machine registry got a source
//! of their own. A changed line is a changed collector. Record on purpose with
//! `RECORD_COLLECTED=1`.
use super::*;
use crate::machine_protocol::{MachineEvent, NATIVE_RESET_SPACING_PROTOCOL_VERSION};
use std::time::Duration;

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/server/provider_accounts/usage/native_target_tests/collected.json"
);
const RECORDED: &str = include_str!("collected.json");
/// Times are recorded in steps of this, so that a slow host changes nothing.
const STEP_MS: i64 = 30_000;
/// Two Machines of the world, recorded as "home" and "remote".
const HOME: &str = MACHINES[1];
const REMOTE: &str = MACHINES[2];

/// What happens once the Machine has the command.
enum Then {
    Answers(Result<Value, &'static str>),
    Disconnects,
    Reconnects,
    IsRevoked,
}

fn available(limits: &Value) -> Then {
    Then::Answers(Ok(json!({
        "status": "available",
        "account": {"plan": "fixture"},
        "rate_limits": limits,
        "unknown": "not passed on",
    })))
}

/// Without what differs from run to run or with a release of the Plugin.
fn recorded(value: &mut Value, account: &str, start: i64) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if matches!(
                    key.as_str(),
                    "request_id" | "generation_digest" | "auth_contract_fingerprint"
                ) {
                    *value = json!("*");
                } else {
                    recorded(value, account, start);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                recorded(item, account, start);
            }
        }
        Value::String(text) if text == account => *text = "account".into(),
        Value::String(text) if text == HOME => *text = "home".into(),
        Value::String(text) if text == REMOTE => *text = "remote".into(),
        Value::Number(number) => {
            if let Some(at) = number.as_i64().filter(|at| *at > start - 600_000) {
                let after = (at - start).div_euclid(STEP_MS) * STEP_MS / 1_000;
                *value = json!(format!("start + {after} s"));
            }
        }
        _ => {}
    }
}

impl World {
    /// The Machine admits the account serialized, and says so.
    fn connect_admitting(&mut self, machine: &str, protocol: u16) {
        let account = vec![self.serialized()];
        self.connect_with(
            machine,
            protocol,
            Capabilities::new(account.clone(), account),
        );
    }

    /// Signed in on `machine`, which is connected with `protocol`.
    async fn signed_in(machine: &str, protocol: Option<u16>, pins: &[&str]) -> Self {
        let mut world = Self::new("sqlite::memory:").await;
        world.pin(pins);
        world.sign_in(machine, 0, 3).await.unwrap();
        if let Some(protocol) = protocol {
            world.connect_admitting(machine, protocol);
        }
        world
    }

    fn sent(&mut self) -> Vec<MachineCommand> {
        let sent = self.commands.iter_mut();
        sent.flat_map(|commands| std::iter::from_fn(|| commands.try_recv().ok()))
            .collect()
    }

    /// The first command within `wait`.
    async fn next(&mut self, wait: Duration) -> Option<MachineCommand> {
        let end = tokio::time::Instant::now() + wait;
        loop {
            let mut sent = self.sent();
            assert!(sent.len() <= 1, "one command at a time");
            if sent.is_empty() && tokio::time::Instant::now() < end {
                tokio::time::sleep(Duration::from_millis(5)).await;
                continue;
            }
            return sent.pop();
        }
    }

    async fn answer(&mut self, machine: &str, command: &MachineCommand, then: Then) {
        let MachineCommand::CollectNativeUsage { request_id, .. } = command else {
            panic!("another command than a collection")
        };
        let control = &self.state.machine_control;
        match then {
            Then::Answers(answer) => {
                let (token, _) = control.connection_protocol(machine).unwrap();
                control.record_remote(
                    &token,
                    MachineEvent::PluginHostResponse {
                        request_id: request_id.clone(),
                        accepted: answer.is_ok(),
                        started: true,
                        detail: answer.as_ref().err().map(|code| (*code).into()),
                        payload: answer.ok(),
                        busy: None,
                    },
                );
            }
            Then::Disconnects => control.disconnect(machine),
            Then::Reconnects => self.connect_admitting(machine, MACHINE_PROTOCOL_VERSION),
            Then::IsRevoked => {
                self.store.revoke_machine(machine).await.unwrap();
                self.state.machine_control.disconnect(machine);
            }
        }
    }

    /// One collection, and a second one at once.
    async fn collected(&mut self, machine: &str, then: Then) -> Value {
        let start = now_ms();
        let mut then = Some(then);
        let mut rounds = Vec::new();
        for _ in 0..2 {
            let (state, account) = (self.state.clone(), self.account.clone());
            let task = tokio::spawn(async move { refresh_one(&state, OWNER, &account).await });
            let mut command = None;
            while !task.is_finished() && command.is_none() {
                command = self.next(Duration::from_millis(5)).await;
            }
            if let Some(command) = &command {
                self.answer(machine, command, then.take().unwrap()).await;
            }
            let result = task.await.unwrap();
            let read = read_one(&self.state, OWNER, &self.account).await;
            let provider = self.state.usage.limiter.view(
                "anthropic",
                &crate::usage::limiter::Limiter::account_key("other", "other"),
                now_ms(),
            );
            rounds.push(json!({
                "sent": command.or_else(|| self.sent().pop()),
                "result": result.err(),
                "read": read.unwrap(),
                "next account not before": provider.next_allowed_ms,
            }));
        }
        let list = list_value(&self.state, OWNER).await.unwrap();
        let mut value = json!({"first": rounds[0], "at once again": rounds[1], "list": list});
        recorded(&mut value, self.account.as_str(), start);
        value
    }
}

async fn collections() -> serde_json::Map<String, Value> {
    let current = Some(MACHINE_PROTOCOL_VERSION);
    let limits = json!({"five_hour": {"used_percent": 42, "resets_at": 7}, "seven_day": null});
    let answers = [
        ("available", available(&limits)),
        ("without limits", available(&Value::Null)),
        (
            "not available",
            Then::Answers(Ok(json!({"status": "none"}))),
        ),
        ("disconnects", Then::Disconnects),
        ("reconnects", Then::Reconnects),
        ("is revoked", Then::IsRevoked),
    ];
    let refusals = [
        "native_usage_authentication_required",
        "native_usage_throttled",
        "native_usage_location_unsupported",
        "native_usage_collector_failed",
        "native_usage_profile_changed",
        "native_usage_busy",
        "account_busy",
        "a text that is no code",
    ];
    let refusals = refusals.map(|code| (code, Then::Answers(Err(code))));
    let mut all = serde_json::Map::new();
    for (name, then) in answers.into_iter().chain(refusals) {
        let mut world = World::signed_in(REMOTE, current, &[REMOTE]).await;
        let collected = world.collected(REMOTE, then).await;
        // Without a command there is no answer, and nothing would be compared.
        assert!(
            collected["first"]["sent"].is_object(),
            "{name}: {collected}"
        );
        all.insert(name.into(), collected);
    }
    let unasked = [
        ("offline", None, REMOTE),
        ("an old Machine", Some(1), REMOTE),
        (
            "no reset spacing",
            Some(NATIVE_RESET_SPACING_PROTOCOL_VERSION - 1),
            REMOTE,
        ),
        ("refused by the host", current, HOME),
    ];
    for (name, protocol, pin) in unasked {
        let mut world = World::signed_in(REMOTE, protocol, &[pin]).await;
        all.insert(
            name.into(),
            world.collected(REMOTE, available(&limits)).await,
        );
    }
    // Of two signed-in Machines one is asked.
    let mut world = World::signed_in(HOME, current, &[REMOTE]).await;
    world.sign_in(REMOTE, 0, 3).await.unwrap();
    world.connect_admitting(REMOTE, MACHINE_PROTOCOL_VERSION);
    all.insert(
        "two Machines".into(),
        world.collected(REMOTE, available(&limits)).await,
    );
    let mut world = World::signed_in(REMOTE, current, &[REMOTE]).await;
    world.enable(false).await;
    all.insert(
        "a disabled account".into(),
        world.collected(REMOTE, available(&limits)).await,
    );
    all
}

#[tokio::test]
async fn a_collection_sends_and_shows_what_was_recorded() {
    let all = Value::Object(collections().await);
    if std::env::var_os("RECORD_COLLECTED").is_some() {
        let text = serde_json::to_string_pretty(&all).unwrap();
        std::fs::write(FILE, text + "\n").unwrap();
        return;
    }
    let before: Value = serde_json::from_str(RECORDED).unwrap();
    for (name, now) in all.as_object().unwrap() {
        assert_eq!(now, &before[name], "{name}");
    }
    assert_eq!(all, before);
}

#[tokio::test]
async fn a_pass_of_the_collector_asks_once_for_an_account() {
    let mut world = World::signed_in(REMOTE, Some(MACHINE_PROTOCOL_VERSION), &[REMOTE]).await;
    add_account(&world.store, "second", PROVIDER, "Not signed in").await;
    let collector = tokio::spawn(run(world.state.clone()));
    let command = world.next(Duration::from_secs(20)).await.unwrap();
    let limits = json!({"five_hour": null});
    world.answer(REMOTE, &command, available(&limits)).await;
    assert!(world.next(Duration::from_secs(2)).await.is_none());
    let read = read_one(&world.state, OWNER, &world.account).await.unwrap();
    assert_eq!(read["usage"]["rate_limits"], limits, "{read}");
    collector.abort();
}
