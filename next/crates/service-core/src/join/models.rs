//! The models of an Antigravity account. Its two usage groups run out on
//! their own, so a refusal of one group leaves the other one open.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

/// The models of the released worker with its own names, until a worker of
/// this service has reported its list.
const MODELS: [(&str, &str); 8] = [
    ("gemini-4-neon", "Gemini Neon"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("gemini-4-carbon", "Gemini Carbon"),
    ("gemini-helium", "Gemini Helium"),
    ("gemini-4-hydrogen", "Gemini Hydrogen"),
    ("gemini-pro-orchestrator-neon", "Orchestrator (Neon)"),
    ("gemini-pro-orchestrator", "Orchestrator (Carbon)"),
];
/// What a new session runs when nobody chose: the preset that the package
/// of the worker marks as its default. Every way to start one ends here.
const MODEL: &str = call_presets::NEON.model;
const EFFORT: &str = call_presets::NEON.effort;
const EFFORTS: [(&str, &str); 4] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra high"),
];

/// The same names as `modelQuotaGroup` of the worker. Subagents stay in the
/// group of their session. `None` counts as every group.
pub(crate) fn group(model: &str) -> Option<&'static str> {
    let model = model.trim().to_ascii_lowercase();
    if model.contains("argon") || model.contains("orchestrator") {
        None
    } else if model.starts_with("gemini") {
        Some("gemini")
    } else if model.starts_with("claude") || model.starts_with("gpt") {
        Some("claude_gpt")
    } else {
        None
    }
}

fn row(value: &str, name: &str) -> Value {
    let efforts = match group(value) {
        Some("claude_gpt") => &EFFORTS[..3],
        Some(_) => &EFFORTS[..],
        None => &[],
    };
    let efforts: Vec<_> = efforts
        .iter()
        .map(|(value, name)| json!({"value":value,"name":name}))
        .collect();
    let mut row = json!({"value":value,"name":name,"efforts":efforts});
    if value == MODEL {
        row["default"] = json!(EFFORT);
    }
    row
}

fn reported(tx: &Transaction<'_>, session: &str) -> Result<Option<Value>> {
    Ok(
        summary::latest(tx, session, "config_options")?.and_then(|mut event| {
            event["options"]
                .as_array_mut()?
                .iter_mut()
                .find(|o| o["id"] == "model")
                .map(Value::take)
        }),
    )
}

/// For the creation form. The newest report counts.
pub(crate) fn offer(db: &Journal) -> Result<Value> {
    let list = db.read_with(|tx| {
        let mut recent = tx.prepare(
            "SELECT s.session,s.registration FROM service_sessions s JOIN service_activity a USING(session)
             ORDER BY a.changed DESC LIMIT 200",
        )?;
        let mut rows = recent.query([])?;
        while let Some(row) = rows.next()? {
            let (session, body): (String, Vec<u8>) = (row.get(0)?, row.get(1)?);
            let known: Registration = serde_json::from_slice(&body)?;
            if known.provider == "antigravity"
                && let Some(option) = reported(tx, &session)?
                && let Some(list) = option["options"].as_array().filter(|l| !l.is_empty())
            {
                return Ok(Some(list.clone()));
            }
        }
        Ok(None)
    })?;
    Ok(match list {
        Some(list) => list
            .iter()
            .filter_map(|o| {
                let value = o["value"].as_str()?;
                Some(row(value, o["name"].as_str().unwrap_or(value)))
            })
            .collect(),
        None => MODELS
            .iter()
            .map(|(value, name)| row(value, name))
            .collect(),
    })
}

/// A new session names its model, so that no start falls back to the
/// worker's own one. A repeated request keeps what the first one `saved`,
/// also when another release with another default had stored it.
pub(super) fn complete(
    map: &mut serde_json::Map<String, Value>,
    saved: Option<&serde_json::Map<String, Value>>,
) {
    if map.contains_key("model") {
        return;
    }
    for (name, default) in [("model", MODEL), ("thought_level", EFFORT)] {
        let value = match saved {
            Some(saved) => saved.get(name).cloned(),
            None => Some(json!(default)),
        };
        if let Some(value) = value {
            map.entry(name).or_insert(value);
        }
    }
}

/// The group that the next start or turn draws on. A turn leaves only after
/// the worker has confirmed the chosen model.
pub(crate) fn session_group(db: &Journal, session: &str) -> Option<&'static str> {
    let model = db
        .read_with(|tx| {
            let chosen: Option<String> = tx
                .query_row(
                    "SELECT desired FROM service_options WHERE session=? AND name='model'",
                    [session],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(match chosen {
                Some(text) => Some(serde_json::from_str(&text)?),
                None => reported(tx, session)?.map(|mut o| o["currentValue"].take()),
            })
        })
        .ok()??;
    group(model.as_str()?)
}

impl Joined {
    pub(crate) fn journal(&self) -> &Journal {
        &self.db
    }
}

/// Reuse only a worker's report for this exact account and login. A cold
/// account has no catalog, so the first launch keeps the package defaults.
pub(crate) fn account_offer(
    db: &Journal,
    scope: &str,
    provider: &str,
    generation: u64,
) -> Result<Option<Value>> {
    db.read_with(|tx| {
        let mut recent = tx.prepare(
            "SELECT s.session FROM service_sessions s JOIN service_activity a USING(session)
             ORDER BY a.changed DESC LIMIT 200",
        )?;
        let mut rows = recent.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let Some(reg) = Joined::registration_in(tx, &id)? else {
                continue;
            };
            if !same_account(&reg, scope, provider) {
                continue;
            }
            let Some(view) = machine::view(tx, &id)? else {
                continue;
            };
            if view.binding.launch.provider_auth_generation != Some(generation) {
                continue;
            }
            if let Some(report) = summary::latest(tx, &id, "config_options")? {
                return Ok(worker_choices(&report));
            }
        }
        Ok(None)
    })
}

/// Claude before its first worker reported: the presets of its package.
pub(crate) fn claude_offer() -> Value {
    let row = |value: &str, name: &str, efforts: &[(&str, &str)]| {
        let efforts: Vec<_> = (efforts.iter())
            .map(|(value, name)| json!({"value":value,"name":name}))
            .collect();
        json!({"value":value,"name":name,"efforts":efforts})
    };
    let mut opus = row(
        call_presets::OPUS.model,
        "Opus",
        &[("default", "Default"), ("high", "High"), ("max", "Max")],
    );
    opus["default"] = json!(call_presets::OPUS.effort);
    let sonnet = [("medium", "Medium"), ("xhigh", "Extra high")];
    let fable = [("high", "High"), ("max", "Max")];
    json!([
        opus,
        row("sonnet", "Sonnet", &sonnet),
        row("claude-fable-5-2[1m]", "Fable", &fable),
    ])
}

fn same_account(reg: &Registration, scope: &str, provider: &str) -> bool {
    reg.account() == Some(scope) && reg.provider == provider
}

#[test]
fn project_models_belong_to_the_named_provider_account() {
    for provider in [
        "grok",
        "codex-deepseek",
        "deepseek-harness",
        "matrix-pi-deepseek",
        "claude-deepseek",
    ] {
        let mut reg = Registration {
            delegation: None,
            scope: Some("project/paid/demo".into()),
            owner: Principal::Person("owner".into()),
            provider: provider.into(),
            digest: "digest".into(),
            creation: "create".into(),
            idle_restart: false,
        };
        assert!(same_account(&reg, "paid", provider));
        assert!(!same_account(&reg, "demo", provider));
        assert!(!same_account(&reg, "paid", "codex"));
        reg.scope = Some("paid".into());
        assert!(same_account(&reg, "paid", provider));
    }
}

fn worker_choices(event: &Value) -> Option<Value> {
    let options = event["options"].as_array()?;
    let find = |id: &str| options.iter().find(|o| o["id"] == id);
    let model = find("model")?;
    let effort = find("reasoning_effort").or_else(|| find("effort"));
    let choices = |o: &Value| -> Vec<Value> {
        let mut choices = Vec::new();
        for item in o["options"].as_array().into_iter().flatten() {
            let items = item["options"]
                .as_array()
                .map_or(std::slice::from_ref(item), Vec::as_slice);
            for choice in items {
                if let Some(value) = choice["value"].as_str() {
                    choices.push(
                        json!({"name":choice["name"].as_str().unwrap_or(value),"value":value}),
                    );
                }
            }
        }
        choices
    };
    let mut models = choices(model);
    let efforts = effort.map(choices).unwrap_or_default();
    let current = effort
        .and_then(|o| o["currentValue"].as_str())
        .unwrap_or("");
    for item in &mut models {
        item["efforts"] = json!(efforts);
        if item["value"] == model["currentValue"] {
            item["default"] = json!(current)
        }
    }
    (!models.is_empty() && serde_json::to_vec(&models).ok()?.len() <= 65536)
        .then_some(Value::Array(models))
}

#[test]
fn choices_keep_grouped_worker_ids_and_current_effort() {
    let event = json!({"options":[{"id":"model","currentValue":"b","options":[{"options":[{"value":"a","name":"First"},{"value":"b","name":"Second"}]}]},{"id":"reasoning_effort","currentValue":"max","options":[{"value":"max"}]}]});
    let list = worker_choices(&event).unwrap();
    assert_eq!(list[1]["default"], "max");
    assert_eq!(list[0]["efforts"][0]["value"], "max");
    assert!(worker_choices(&json!({"options":[]})).is_none());
}

#[cfg(test)]
mod tests {
    use super::*;
    // The table of modelQuotaGroup in antigravity-acp/subagents.test.mjs.
    #[test]
    fn groups_match_the_worker() {
        for (model, expected) in [
            ("gemini-4-neon", Some("gemini")),
            ("gemini-4-hydrogen", Some("gemini")),
            ("gemini-4-argon", None),
            ("gemini-pro-orchestrator-neon", None),
            ("claude-opus-4-6", Some("claude_gpt")),
            ("gpt-5.4", Some("claude_gpt")),
            ("unknown-model", None),
        ] {
            assert_eq!(group(model), expected, "{model}");
        }
    }

    #[test]
    fn the_newest_report_replaces_the_known_list() -> Result<()> {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("ledger"), &root.path().join("witness"))?;
        Joined::install_events(&db)?;
        let first = offer(&db)?;
        assert_eq!(first.as_array().unwrap().len(), MODELS.len());
        assert_eq!(first[0]["value"], MODEL);
        assert_eq!(first[0]["default"], EFFORT);
        assert_eq!(first[0]["efforts"].as_array().unwrap().len(), 4);
        assert_eq!((MODEL, EFFORT), ("gemini-4-neon", "high"));
        let mut map = serde_json::Map::new();
        complete(&mut map, None);
        assert_eq!(json!(map), json!({"model":MODEL,"thought_level":EFFORT}));
        let older = json!({"model":"claude-sonnet-5-5","thought_level":"low"});
        let mut map = serde_json::Map::new();
        complete(&mut map, older.as_object());
        assert_eq!(json!(map), older);
        let mut map = serde_json::Map::from_iter([("model".into(), json!("other"))]);
        complete(&mut map, older.as_object());
        assert_eq!(json!(map), json!({"model":"other"}));
        Ok(())
    }
}
