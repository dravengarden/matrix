//! Fixed and random preference work whose every answer is written down, to
//! compare two ways of storing the same preferences.
use super::{
    DELEGATION_SCOPE, DOC_TRANSLATION_SCOPE, PreferenceChange, PreferenceResult, SKILLS_SCOPE,
    skills,
};
use crate::store::{
    ProductUser, StorageBackend, Store, observed_sql as sql, portolan::BlueprintCommit,
};
use anyhow::Result;
use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const OWNERS: [&str; 2] = [
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
];
const SCOPES: [&str; 11] = [
    "about",
    "trash",
    "context_rollover",
    SKILLS_SCOPE,
    DOC_TRANSLATION_SCOPE,
    crate::superagent::SCOPE,
    DELEGATION_SCOPE,
    "subscriptions",
    "p10_ceilings",
    "code",
    "unknown",
];

/// Rows as earlier releases left them, and one that cannot be read if
/// `damaged`. Written with plain SQL, because no writer accepts them any more.
///
/// # Errors
/// When the database refuses a row.
pub async fn seed(store: &Store, damaged: bool) -> Result<()> {
    let now = 1;
    for owner in OWNERS {
        store
            .insert_user(&ProductUser {
                id: owner.into(),
                username: owner.into(),
                password_algo: "none".into(),
                password_hash: "unavailable".into(),
                created_at_ms: now,
                updated_at_ms: now,
                disabled_at_ms: None,
            })
            .await?;
    }
    let about =
        json!({"scope":"about","revision":4,"values":{"usage_order":["codex"],"machine_order":[]}});
    let subscriptions =
        json!({"scope":"subscriptions","revision":4,"values":{"legacy_labels":{"codex":"Old"}}});
    let retired = json!({"scope":DELEGATION_SCOPE,"revision":1,"values":{"prefer_sol_for_new_sessions":true}});
    let ceilings =
        json!({"scope":"p10_ceilings","revision":7,"values":{"max_depth":3,"max_slots":2}});
    for (owner, scope, value) in [
        (OWNERS[0], "about", about.to_string()),
        (OWNERS[0], "subscriptions", subscriptions.to_string()),
        (OWNERS[0], DELEGATION_SCOPE, retired.to_string()),
        (OWNERS[0], "p10_ceilings", ceilings.to_string()),
        // Unusual spacing must survive a move byte for byte.
        (
            OWNERS[1],
            "trash",
            r#"{ "scope":"trash", "revision":2, "values":{"retention_days":90} }"#.into(),
        ),
        (
            OWNERS[1],
            SKILLS_SCOPE,
            json!({"scope":SKILLS_SCOPE,"revision":3,"values":{"review":null}}).to_string(),
        ),
    ] {
        execute(
            store,
            "INSERT INTO user_preferences(owner_user_id,scope,value) VALUES($1,$2,$3)",
            &[owner, scope, &value],
        )
        .await?;
    }
    if damaged {
        execute(
            store,
            "INSERT INTO user_preferences(owner_user_id,scope,value) VALUES($1,$2,$3)",
            &[OWNERS[1], "context_rollover", "{damaged"],
        )
        .await?;
    }
    let change = legacy();
    execute(
        store,
        "INSERT INTO user_preference_operations(owner_user_id,operation_id,request_hash,result) VALUES($1,$2,$3,$4)",
        &[
            OWNERS[0],
            "legacy",
            &crate::digest::hex_sha256(&serde_json::to_vec(&change)?),
            &retired.to_string(),
        ],
    )
    .await
}

fn legacy() -> PreferenceChange {
    PreferenceChange {
        scope: DELEGATION_SCOPE.into(),
        expected_revision: 0,
        changes: json!({"prefer_sol_for_new_sessions":true}),
    }
}

async fn execute(store: &Store, statement: &str, values: &[&str]) -> Result<()> {
    macro_rules! run {
        ($db:expr) => {{
            let mut query = sql::query(statement);
            for value in values {
                query = query.bind(*value);
            }
            query.execute(&$db.pool).await?;
        }};
    }
    match &store.backend {
        StorageBackend::Postgres(db) => run!(db),
        StorageBackend::Sqlite(db) => run!(db),
    }
    Ok(())
}

fn changes(rng: &mut StdRng, scope: &str) -> Value {
    let mut review = skills::defaults()["review"].clone();
    let mut delegation = skills::defaults()["delegation"].clone();
    let pool = match scope {
        "about" => vec![
            json!({"usage_order":["a","b"]}),
            json!({"machine_order":["hawk"],"usage_order":[]}),
            json!({"usage_top_bar_hidden":["a","a"]}),
            json!({"usage_windows":["bad"]}),
            json!({"unknown":[]}),
        ],
        "trash" => vec![
            json!({"retention_days": rng.gen_range(1..=365)}),
            json!({"retention_days": rng.gen_range(1..=365)}),
            json!({"retention_days": 0}),
            json!({"retention_days": 366}),
        ],
        "context_rollover" => vec![
            json!({"enabled":false}),
            json!({"enabled":true}),
            json!({"min_context_tokens": rng.gen_range(8_000..=2_000_000)}),
            json!({"min_context_tokens": 100}),
            json!({"idle_minutes":{"claude-code":rng.gen_range(1..=600)}}),
            json!({"idle_minutes":{"claude-code":null,"codex":240}}),
        ],
        SKILLS_SCOPE => {
            review["rounds"]["high_max"] = json!(rng.gen_range(1..=3));
            delegation["default_max_parallel"] = json!(rng.gen_range(1..=3));
            vec![
                json!({"review":review}),
                json!({"delegation":delegation}),
                json!({"review":null}),
                json!({"delegation":null}),
                json!({"review":{"unknown":1}}),
            ]
        }
        DOC_TRANSLATION_SCOPE => vec![
            json!({"enabled":true}),
            json!({"enabled":false}),
            json!({"default_mode":"zh"}),
            json!({"model":"gpt-6-luna","reasoning_effort":"medium"}),
            json!({"account_id":null}),
            json!({"provider":"nobody"}),
        ],
        crate::superagent::SCOPE => vec![
            json!({"configuration":{"projects":{}}}),
            json!({"configuration":{"sessions":{}, "sources":[]}}),
            json!({"configuration":{"projects":{"p":{"profile":"none","coordinator":"c","preset":"astra-max"}}}}),
            json!({"configuration":{}}),
            json!({"other":1}),
        ],
        _ => vec![json!({"prefer_sol_for_new_sessions":true}), json!({})],
    };
    pool.choose(rng).unwrap().clone()
}

fn answer(result: Result<PreferenceResult>) -> String {
    match result {
        Ok(PreferenceResult::Applied(value)) => {
            format!("applied {}", serde_json::to_string(&value).unwrap())
        }
        Ok(PreferenceResult::Conflict(value)) => {
            format!("conflict {}", serde_json::to_string(&value).unwrap())
        }
        Ok(PreferenceResult::Invalid(code)) => format!("invalid {code}"),
        Err(error) => format!("error {error}"),
    }
}

/// Writes drawn from one seed. The same store contents and seed always give
/// the same answers.
pub struct Sequence {
    seed: u64,
    rng: StdRng,
    step: usize,
    sent: Vec<(&'static str, String, PreferenceChange)>,
}

impl Sequence {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            rng: StdRng::seed_from_u64(seed),
            step: 0,
            sent: vec![(OWNERS[0], "legacy".into(), legacy())],
        }
    }

    /// Run the next `steps` writes and return every answer.
    ///
    /// # Errors
    /// Only when the fixture itself fails; a refused write is an answer.
    pub async fn run(&mut self, store: &Store, steps: usize) -> Result<Vec<String>> {
        let mut lines = Vec::with_capacity(steps);
        for _ in 0..steps {
            lines.push(self.write(store).await?);
            self.step += 1;
        }
        Ok(lines)
    }

    async fn write(&mut self, store: &Store) -> Result<String> {
        let Self {
            seed,
            rng,
            step,
            sent,
        } = self;
        let mut owner = *OWNERS.choose(rng).unwrap();
        let written = if rng.gen_bool(0.1) { 9 } else { 6 };
        let scope = *SCOPES[..written].choose(rng).unwrap();
        let current = store
            .preferences(owner, scope)
            .await
            .ok()
            .flatten()
            .map_or(0, |value| value.revision);
        let mut change = PreferenceChange {
            scope: scope.into(),
            expected_revision: match rng.gen_range(0..10) {
                0 => current + 1,
                1 => -1,
                2 => 0,
                _ => current,
            },
            changes: changes(rng, scope),
        };
        let mut operation = format!("op-{seed}-{step}");
        match rng.gen_range(0..12) {
            0 | 1 => {
                let (by, id, before) = sent.choose(rng).unwrap().clone();
                (owner, operation, change) = (by, id, before);
            }
            2 => operation = sent.choose(rng).unwrap().1.clone(),
            3 => operation = "not valid".into(),
            _ => sent.push((owner, operation.clone(), change.clone())),
        }
        let plan = "plan".repeat(16);
        let how = rng.gen_range(0..10);
        let result = match how {
            0..=3 => store.update_preferences(owner, &operation, &change).await,
            4..=6 => {
                store
                    .approved_preferences_for_test(owner, &operation, &change)
                    .await
            }
            7 | 8 => {
                store
                    .update_preferences_as(owner, &operation, &change, Some("sess-agent"), None)
                    .await
            }
            _ => {
                let base = i64::try_from(store.portolan_history().await?.len())?;
                let commit = BlueprintCommit {
                    base: base - i64::from(rng.gen_bool(0.3)),
                    digest: &plan,
                    confirmation: None,
                };
                let agent = rng.gen_bool(0.3).then_some("sess-agent");
                store
                    .update_preferences_as(owner, &operation, &change, agent, Some(commit))
                    .await
            }
        };
        Ok(format!(
            "{step} {owner} {scope} {how} {operation}: {}",
            answer(result)
        ))
    }
}

/// Everything a reader can see, and what else a write leaves behind.
///
/// # Errors
/// When the audit tables cannot be read.
pub async fn contents(store: &Store) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for owner in OWNERS {
        for scope in SCOPES {
            lines.push(format!(
                "{owner} {scope} = {:?}",
                store
                    .preferences(owner, scope)
                    .await
                    .map_err(|error| error.to_string())
            ));
        }
        lines.push(format!(
            "{owner} projects = {:?}",
            store
                .superagent_projects(owner)
                .await
                .map_err(|error| error.to_string())
        ));
        lines.push(format!(
            "{owner} labels = {:?}",
            store
                .retired_subscriptions_preferences(owner)
                .await
                .map_err(|error| error.to_string())
        ));
    }
    lines.push(format!(
        "superagent owners = {:?}",
        store
            .superagent_owners()
            .await?
            .into_iter()
            .collect::<BTreeSet<_>>()
    ));
    for row in store.portolan_history().await? {
        lines.push(format!(
            "audit {} {} {} {} {}",
            row.revision, row.owner_id, row.actor, row.privileged, row.projection
        ));
    }
    macro_rules! approvals {
        ($db:expr) => {
            sql::query_as::<_, (String, String)>(
                "SELECT owner_id,operation_id FROM portolan_approvals ORDER BY owner_id,operation_id",
            )
            .fetch_all(&$db.pool)
            .await?
        };
    }
    let approvals = match &store.backend {
        StorageBackend::Postgres(db) => approvals!(db),
        StorageBackend::Sqlite(db) => approvals!(db),
    };
    lines.extend(approvals.iter().map(|row| format!("approval {row:?}")));
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded with the SQL tables as the only place, before the rules moved
    /// out of the transaction. A new digest means that an answer changed.
    const ANSWERS: [(u64, bool, &str); 4] = [
        (
            1,
            false,
            "68624b8f1be7cfe903b5c29e3a2fc8268783e7372fff5f80a4d60db92882ca1e",
        ),
        (
            2,
            false,
            "9c822e4c7e0bf4f6996dbf566e7649fe4d0cb7f7baf2c47ba4b11ac8f0d0c769",
        ),
        (
            3,
            true,
            "8e8c79f0d4d2943ac710f781581969dd2fdfeab54c161f2484fc1ee6ecbc9265",
        ),
        (
            4,
            true,
            "0f201883a9153803a88dde9d96bb5259e38d5b3e91e8cb431698c2ab0f045c4d",
        ),
    ];

    #[tokio::test]
    async fn the_answers_of_the_sql_tables_are_unchanged() {
        let mut found = Vec::new();
        for (seed, capture, _) in ANSWERS {
            let dir = tempfile::tempdir().unwrap();
            let url = format!(
                "sqlite://{}?mode=rwc",
                dir.path().join("prefs.sqlite").display()
            );
            let store = Store::connect(&url, dir.path().into()).await.unwrap();
            store.migrate().await.unwrap();
            super::seed(&store, !capture).await.unwrap();
            if capture {
                store
                    .start_capture(|_| Ok(()), |_, value| value, None, false)
                    .await
                    .unwrap();
            }
            let mut lines = Sequence::new(seed).run(&store, 400).await.unwrap();
            lines.extend(contents(&store).await.unwrap());
            for kind in ["applied", "conflict", "invalid"] {
                assert!(lines.iter().any(|line| line.contains(kind)), "{kind}");
            }
            eprintln!("{}", lines.join("\n"));
            let digest = crate::digest::hex_sha256(lines.join("\n").as_bytes());
            found.push((seed, capture, digest));
        }
        let expected = ANSWERS.map(|(seed, capture, digest)| (seed, capture, digest.to_owned()));
        assert_eq!(found, expected);
    }
}
