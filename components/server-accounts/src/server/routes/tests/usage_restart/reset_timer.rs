//! What the timer of the scheduled resets does with a schedule in each state,
//! recorded before the schedules and their log got a source of their own. A changed
//! line is a changed timer: for Claude it may never send more, or earlier. Record
//! on purpose with `RECORD_RESET_TIMER=1`.
use super::*;

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/server/routes/tests/usage_restart/reset_timer.json"
);
const RECORDED: &str = include_str!("reset_timer.json");
/// Waits are recorded in steps of this, so that a slow host changes nothing.
const STEP_MS: i64 = 30_000;
/// A little early still counts as the step. No wait is near the border.
const EARLY_MS: i64 = 10_000;

/// These wait for the pacing, so their time counts from the last collection.
const PACED: [&str; 2] = ["old figures", "right after a collection"];

const CASES: [&str; 22] = [
    "due",
    "not due",
    "59 minutes late",
    "61 minutes late",
    "the hold cannot be read",
    "the owner is disabled",
    "the owner cannot be read",
    "the account is disabled",
    "the account is not there",
    "this is no account",
    "after another sign-in",
    "another login of the same sign-in",
    "the Machine is away",
    "the Machine is away, third try",
    "nothing to spend",
    "nothing to spend, third try",
    "old figures",
    "old figures, the Machine is away",
    "right after a collection",
    "the claim is not stored",
    "refused before the start",
    "refused after the start",
];

impl Scene {
    /// A due schedule in this state.
    async fn in_state(name: &str) -> Self {
        let mut scene = Self::new().await;
        scene.requests.lock().no_grants = name.starts_with("nothing to spend");
        scene.poll().await;
        assert_eq!(scene.collections(), 1);
        // Past the Provider window, with an observation still fresh enough.
        scene.restart(match name {
            "right after a collection" => 0,
            name if name.starts_with("old figures") => 11 * MINUTE,
            _ => 4 * MINUTE,
        });
        scene.schedule_reset().await;
        if name.ends_with("third try") {
            scene.change("attempt_count = 2").await;
        }
        if name.contains("the Machine is away") {
            scene.state.machine_control.disconnect(MACHINE);
        }
        match name {
            "not due" => scene.reset_due_since(-10 * MINUTE).await,
            "59 minutes late" => scene.reset_due_since(59 * MINUTE).await,
            "61 minutes late" => scene.reset_due_since(61 * MINUTE).await,
            "the hold cannot be read" => {
                scene
                    .sql("ALTER TABLE provider_account_controls RENAME TO gone")
                    .await;
            }
            "the owner is disabled" => {
                scene
                    .sql("UPDATE users SET disabled_at_ms = 1 WHERE id = 'owner'")
                    .await;
            }
            "the owner cannot be read" => scene.sql("ALTER TABLE users RENAME TO gone").await,
            "the account is disabled" => {
                scene
                    .sql(
                        "UPDATE provider_account_registries \
                         SET value = replace(value, '\"enabled\":true', '\"enabled\":false')",
                    )
                    .await;
            }
            "the account is not there" => {
                scene
                    .change("account_id = '22222222-2222-4222-8222-222222222222'")
                    .await;
            }
            "this is no account" => scene.change("account_id = 'fixture'").await,
            "after another sign-in" => scene.change("authority = 'other' || authority").await,
            "another login of the same sign-in" => {
                scene.change("authority = authority || 'other'").await;
            }
            "the claim is not stored" => {
                scene
                    .sql(
                        "CREATE TRIGGER refuses BEFORE DELETE ON provider_account_reset_schedules \
                         BEGIN SELECT RAISE(ABORT, 'fixture'); END",
                    )
                    .await;
            }
            "refused before the start" => scene.requests.lock().refuses = Some(false),
            "refused after the start" => scene.requests.lock().refuses = Some(true),
            _ => {}
        }
        scene
    }

    async fn change(&self, assignment: &str) {
        let sql = format!("UPDATE provider_account_reset_schedules SET {assignment}");
        self.sql(&sql).await;
    }

    /// What is left of the schedule, and what the log got since `logged` lines.
    async fn shown(&self, start: i64, logged: usize, paced: bool) -> Value {
        let store = self.state.store.as_ref().unwrap();
        let rows = store.account_reset_schedules("owner").await.unwrap();
        let schedule = match rows.as_slice() {
            [] => json!("gone"),
            [row] => {
                let from = match paced {
                    true => self.requests.lock().collected_at_ms,
                    false => start,
                };
                let steps = (row.next_attempt_at_ms - from + EARLY_MS).div_euclid(STEP_MS);
                json!({
                    "tried_again_after_s": steps * STEP_MS / 1_000,
                    "refusals": row.attempt_count,
                })
            }
            rows => panic!("{rows:?}"),
        };
        let mut logs = store.provider_action_logs(100).await.unwrap();
        logs.truncate(logs.len() - logged);
        logs.reverse();
        let line = |log: &crate::store::ProviderActionLog| {
            format!(
                "{} {} {}: {}",
                log.trigger, log.status, log.phase, log.message
            )
        };
        let seen = self.requests.lock();
        json!({
            "resets": seen.resets,
            "collections": seen.collections - 1,
            "schedule": schedule,
            "log": logs.iter().map(line).collect::<Vec<_>>(),
        })
    }

    /// The timer's first look, until nothing changes any more.
    async fn looked_at(&self, name: &str) -> Value {
        let store = self.state.store.as_ref().unwrap();
        let logged = store.provider_action_logs(100).await.unwrap().len();
        let start = now_ms();
        let paced = PACED.contains(&name);
        let timer = tokio::spawn(schedule::run(Arc::clone(&self.state)));
        let mut shown = Value::Null;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let now = self.shown(start, logged, paced).await;
            if now == shown {
                break;
            }
            shown = now;
        }
        timer.abort();
        shown
    }
}

async fn recorded_now() -> Value {
    let mut all = serde_json::Map::new();
    for names in CASES.chunks(4) {
        let looks = names.iter().map(|name| async move {
            let scene = Scene::in_state(name).await;
            ((*name).to_owned(), scene.looked_at(name).await)
        });
        all.extend(futures::future::join_all(looks).await);
    }
    for states in AccountState::ALL.chunks(4) {
        let looks = states.iter().map(|state| async move {
            let scene = Scene::in_state("due").await;
            scene.hold(*state).await;
            (
                format!("the account is {}", state.as_str()),
                scene.looked_at("due").await,
            )
        });
        all.extend(futures::future::join_all(looks).await);
    }
    Value::Object(all)
}

#[tokio::test]
async fn the_timer_does_with_each_schedule_what_was_recorded() {
    let all = recorded_now().await;
    if std::env::var_os("RECORD_RESET_TIMER").is_some() {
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
