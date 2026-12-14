//! On-demand read-only strategy discovery. No operation here starts a call
//! or changes the owner's preferences.
use super::*;
use crate::server::cowboy_skills;
use crate::store::preferences::skills::catalog;

pub(super) fn is_skills_read(op: &str, args: &Value) -> bool {
    op.starts_with("skills.")
        || (op == "preferences.get" && args["scope"] == crate::store::preferences::SKILLS_SCOPE)
}

fn string_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| {
            format!("invalid_argument: {key} must be a nonempty string of at most 256 bytes")
        })
}

fn get_skill(id_or_uri: &str) -> Result<&'static catalog::Skill, String> {
    catalog::get(id_or_uri).ok_or_else(|| "skill_not_found".into())
}

fn group(id: &str) -> Result<&'static str, String> {
    match id {
        "review" => Ok("review"),
        "delegation" => Ok("delegation"),
        _ => catalog::by_id(id)
            .map(|skill| skill.config_group)
            .ok_or_else(|| "skill_not_found".into()),
    }
}

pub(super) struct SkillRead {
    pub id: &'static str,
    pub op: &'static str,
    pub bytes: i64,
}

pub(super) async fn read(
    state: &AppState,
    meta: &SessionMeta,
    op: &str,
    args: &Value,
    observed: &parking_lot::Mutex<Vec<SkillRead>>,
) -> Result<Value, String> {
    // Even static reads on the Controller require the current parent grant;
    // native SEP-2640 discovery uses its own trusted launch descriptors.
    let owner = cowboy_skills::resolve_skills_owner(state, meta).await?;
    let pins = crate::server::agents::resources::skills(state, &owner, meta).await?;
    let mut live = false;
    let (mut value, id, skill_op) = match op {
        "skills.list" => {
            only_keys(args, &[])?;
            (catalog::list(), "other", "list")
        }
        "skills.get" => {
            only_keys(args, &["uri"])?;
            let skill = get_skill(string_arg(args, "uri")?)?;
            (
                json!({"skill":skill.metadata(),"ttlMs":catalog::TTL_MS,"cacheScope":"private"}),
                skill.id,
                "get",
            )
        }
        "skills.read" => {
            only_keys(args, &["uri"])?;
            let uri = string_arg(args, "uri")?;
            if let Some(id) = uri
                .strip_prefix("cowboy://skills/")
                .and_then(|rest| rest.strip_suffix("/config"))
            {
                let skill = catalog::by_id(id).ok_or("skill_not_found")?;
                live = true;
                let config = cowboy_skills::read_owner(state, &owner)
                    .await?
                    .config_view(skill.config_group)
                    .ok_or("skill_not_found")?;
                let value = json!({"uri":uri,"mimeType":"application/json","text":serde_json::to_string(&config).map_err(|_| "preferences_unavailable")?});
                (value, skill.id, "read")
            } else {
                let skill = get_skill(uri)?;
                (skill.markdown_resource(), skill.id, "read")
            }
        }
        "skills.config" => {
            only_keys(args, &["group"])?;
            let group = group(string_arg(args, "group")?)?;
            live = true;
            let value = cowboy_skills::read_owner(state, &owner)
                .await?
                .config_view(group)
                .ok_or("skill_not_found")?;
            (value, group, "config")
        }
        "skills.load" => {
            only_keys(args, &["id"])?;
            let skill = catalog::by_id(string_arg(args, "id")?).ok_or("skill_not_found")?;
            live = true;
            (
                cowboy_skills::read_owner(state, &owner).await?.load(skill),
                skill.id,
                "load",
            )
        }
        "skills.prompt" => {
            only_keys(args, &["name", "args"])?;
            let skill = catalog::by_id(string_arg(args, "name")?).ok_or("skill_not_found")?;
            (skill.prompt(&args["args"])?, skill.id, "prompt")
        }
        _ => return Err("unknown_operation".into()),
    };
    if let Some(pins) = pins {
        project_pins(&mut value, &pins, op, id)?;
    }
    if live && cowboy_skills::resolve_skills_owner(state, meta).await? != owner {
        return Err("permission_denied".into());
    }
    if crate::store::eval_facts::capture::enabled()
        && let Ok(bytes) = serde_json::to_vec(&value)
    {
        observed.lock().push(SkillRead {
            id,
            op: skill_op,
            bytes: i64::try_from(bytes.len()).unwrap_or(i64::MAX),
        });
    }
    Ok(value)
}

fn project_pins(
    value: &mut Value,
    pins: &std::collections::BTreeMap<String, Value>,
    op: &str,
    id: &str,
) -> Result<(), String> {
    if op == "skills.list" {
        if let Some(items) = value["skills"].as_array_mut() {
            items.retain_mut(|item| {
                let Some(pin) = item["frontmatter"]["name"]
                    .as_str()
                    .and_then(|key| pins.get(key))
                else {
                    return false;
                };
                item["resource"] = pin.clone();
                true
            });
        }
        if let Some(items) = value["prompts"].as_array_mut() {
            items.retain(|item| {
                item["name"]
                    .as_str()
                    .is_some_and(|key| pins.contains_key(key))
            });
        }
    } else if op != "skills.config" {
        let pin = pins.get(id).ok_or("skill_not_found")?;
        value["resource"] = pin.clone();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
    use crate::store::preferences::{PreferenceChange, SKILLS_SCOPE};

    #[test]
    fn policy_profiles_skills_only_expose_admitted_revisions() {
        let pin = json!({"id":"skl-pinned","revision":3});
        let pins = std::collections::BTreeMap::from([("review".into(), pin.clone())]);
        let mut list = catalog::list();
        project_pins(&mut list, &pins, "skills.list", "other").unwrap();
        assert_eq!(list["skills"].as_array().unwrap().len(), 1);
        assert_eq!(list["skills"][0]["resource"], pin);
        for op in ["skills.get", "skills.read", "skills.load", "skills.prompt"] {
            let mut value = json!({});
            assert!(project_pins(&mut value, &pins, op, "delegation").is_err());
            project_pins(&mut value, &pins, op, "review").unwrap();
            assert_eq!(value["resource"], pin);
        }
    }

    #[tokio::test]
    async fn skills_reads_share_the_static_catalog_and_live_owner_snapshot() {
        let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let meta = fixture.add("parent", "codex", false).await;
        let meta = &meta;
        let call = |op: &'static str, args: Value| async move {
            read(state, meta, op, &args, &parking_lot::Mutex::new(Vec::new())).await
        };
        let list = call("skills.list", json!({})).await.unwrap();
        assert_eq!(list, catalog::list());
        let skill = call("skills.get", json!({"uri":"review"})).await.unwrap();
        let uri = skill["skill"]["uri"].as_str().unwrap();
        let static_md = call("skills.read", json!({"uri":uri})).await.unwrap();
        let loaded = call("skills.load", json!({"id":"review"})).await.unwrap();
        assert_eq!(loaded["skill_md"], static_md["text"]);
        assert_eq!(loaded["routing_source"], "legacy_tools");
        assert!(!loaded["migrated"].as_bool().unwrap());
        assert!(catalog::fits_load_budget(&loaded));
        let config = call("skills.config", json!({"group":"review"}))
            .await
            .unwrap();
        assert_eq!(loaded["config"], config["config"]);
        let resource = call(
            "skills.read",
            json!({"uri":"cowboy://skills/review/config"}),
        )
        .await
        .unwrap();
        let text: Value = serde_json::from_str(resource["text"].as_str().unwrap()).unwrap();
        assert_eq!(text, config);
        assert!(
            call(
                "skills.get",
                json!({"uri":"skill://review@000000000000/SKILL.md"})
            )
            .await
            .is_err()
        );
        assert!(
            call("skills.config", json!({"group":"review","owner":"other"}))
                .await
                .is_err()
        );
        let prompt = call(
            "skills.prompt",
            json!({"name":"dispatch-plan","args":{"request":"Use this plan."}}),
        )
        .await
        .unwrap();
        assert_eq!(prompt["messages"][0]["role"], "user");
        let store = state.store.as_ref().unwrap();
        store
            .approved_preferences_for_test(
                OWNER_ID,
                "reset",
                &PreferenceChange {
                    scope: SKILLS_SCOPE.into(),
                    expected_revision: 0,
                    changes: json!({"review":null}),
                },
            )
            .await
            .unwrap();
        let loaded = call("skills.load", json!({"id":"review"})).await.unwrap();
        assert_eq!(loaded["routing_source"], "skills");
        assert_eq!(loaded["config_revision"], 1);
        assert_eq!(loaded["uri"], uri);
        store.execute_for_test(&format!("UPDATE user_preferences SET value='{{\"scope\":\"skills\",\"revision\":2,\"values\":{{\"review\":null}}}}' WHERE owner_user_id='{OWNER_ID}' AND scope='skills'")).await.unwrap();
        assert_eq!(
            call("skills.load", json!({"id":"review"})).await,
            Err("preferences_unavailable".into())
        );
        // Static resources still exist; corrupt config cannot be defaulted.
        assert_eq!(call("skills.list", json!({})).await.unwrap(), list);
        store.set_user_disabled_at(OWNER_ID, Some(2)).await.unwrap();
        assert_eq!(
            call("skills.config", json!({"group":"review"})).await,
            Err("permission_denied".into())
        );
    }
}
