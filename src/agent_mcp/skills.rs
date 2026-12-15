use super::{Action, exchange, wiring};
use crate::cowboy_skills_catalog::{SKILLS, Skill, TTL_MS, by_id};
use std::collections::BTreeMap;
use std::sync::LazyLock;

use blitz_protocol::{ResourceUri, SkillUri};
use blitz_security::lockfile::snapshot_digest;
use blitz_skills::{Access, Catalog, EmbeddedProvider};
use serde_json::{Value, json};

type RpcResult<T> = Result<T, (i64, String)>;

pub(super) fn uri(params: &Value) -> RpcResult<&str> {
    params["uri"].as_str().ok_or((
        -32602,
        "invalid params: uri must be a string; use a URI from skills/list or resources/list".into(),
    ))
}

fn catalog(enabled: bool) -> &'static Catalog {
    static EMPTY: LazyLock<Catalog> = LazyLock::new(|| Catalog::new(TTL_MS, true, false));
    static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
        let mut catalog = Catalog::new(TTL_MS, true, false);
        for skill in SKILLS {
            let provider = EmbeddedProvider::new(
                skill.id,
                BTreeMap::from([("SKILL.md".to_owned(), skill.skill_md.as_bytes().to_vec())]),
            )
            .expect("embedded Matrix skill is valid");
            catalog
                .add(provider, Access::Public)
                .expect("unique built-in skill");
        }
        catalog
    });
    if enabled { &CATALOG } else { &EMPTY }
}

// The old content-addressed URI remains readable for exactly the same
// immutable bytes. The SEP-2640 entry URI names a directory whose last
// segment matches its frontmatter name, and is also accepted by skills.load.
fn canonical_uri(uri: &str) -> String {
    SKILLS.iter().find(|skill| skill.uri() == uri).map_or_else(
        || uri.to_owned(),
        |skill| format!("skill://{}/SKILL.md", skill.id),
    )
}

fn catalog_result(value: impl serde::Serialize, key: &str) -> RpcResult<Value> {
    let mut value = blitz_protocol::to_json(&value).map_err(|_| catalog_error())?;
    let digest = snapshot_digest(&value[key]).map_err(|_| catalog_error())?;
    value["_meta"] = json!({"cowboy/manifestDigest":digest.as_str()});
    Ok(value)
}

fn catalog_error() -> (i64, String) {
    (-32603, "skill catalog unavailable; retry skills/list or use matrix_read({help:\"skills\"}) when connected".into())
}

pub(super) fn discover(method: &str, params: &Value, enabled: bool) -> RpcResult<Value> {
    let skills = if enabled { SKILLS } else { &[] };
    match method {
        "skills/list" => catalog_result(
            catalog(enabled).list("").map_err(|_| catalog_error())?,
            "skills",
        ),
        "skills/get" => {
            let uri = SkillUri::new(canonical_uri(uri(params)?))
                .map_err(|_| (-32002, "skill not found; use skills/list to discover a valid skill://<id>/SKILL.md URI (legacy skill://<id>@<12-hex-digest>/SKILL.md must match exactly)".into()))?;
            let skill = catalog(enabled)
                .get("", &uri)
                .map_err(|_| (-32002, "skill not found; use skills/list to discover a valid skill://<id>/SKILL.md URI (legacy skill://<id>@<12-hex-digest>/SKILL.md must match exactly)".into()))?;
            catalog_result(skill, "skill")
        }
        "prompts/list" => Ok(json!({
            "prompts": skills.iter().map(Skill::prompt_meta).collect::<Vec<_>>()
        })),
        "prompts/get" => {
            let skill = params["name"]
                .as_str()
                .and_then(by_id)
                .filter(|_| enabled)
                .ok_or((
                    -32602,
                    "invalid params: unknown prompt; discover a valid name with prompts/list"
                        .into(),
                ))?;
            skill
                .prompt(&params["arguments"])
                .map_err(|_| (-32602, "invalid params: prompt arguments; use the argument names and types from prompts/list".into()))
        }
        _ => unreachable!(),
    }
}

fn not_found() -> (i64, String) {
    (-32002, "resource not found; use skills/get or skills/list for skill://<id>/SKILL.md, cowboy://skills/<id>/config for live settings, or resources/list for cowboy://sdk/v1; overflow links must still be valid".into())
}

pub(super) async fn read(uri: &str, enabled: bool) -> RpcResult<Value> {
    if enabled && uri.starts_with("skill://") {
        let canonical = ResourceUri::new(canonical_uri(uri)).map_err(|_| not_found())?;
        let resource = catalog(true)
            .read("", &canonical)
            .map_err(|_| not_found())?;
        let mut result = blitz_protocol::to_json(&resource).map_err(|_| not_found())?;
        // Older in-process SDKs may still hold a digest-addressed alias.
        if canonical.as_str() != uri {
            result["contents"][0]["uri"] = json!(uri);
        }
        return Ok(result);
    }
    if !enabled
        || uri
            .strip_prefix("cowboy://skills/")
            .and_then(|rest| rest.strip_suffix("/config"))
            .and_then(by_id)
            .is_none()
    {
        return Err(not_found());
    }
    let context = wiring().map_err(|_| not_found())?;
    let action = Action::AgentRead {
        code: format!("return await cowboy.skills.read({});", json!(uri)),
        language: Some("js".into()),
        format: None,
        timeout_ms: None,
    };
    let timeout = action.wait_ms();
    let reply = exchange(context, action, timeout).await;
    config_result(uri, &reply)
}

fn config_result(uri: &str, reply: &Value) -> RpcResult<Value> {
    let resource = &reply["value"];
    if reply["state"] != "ok" || resource["uri"].as_str() != Some(uri) {
        return Err(not_found());
    }
    let mime_type = resource["mimeType"].as_str().ok_or_else(not_found)?;
    let text = resource["text"].as_str().ok_or_else(not_found)?;
    Ok(
        json!({"contents":[{"uri": uri, "mimeType":mime_type, "text":text}],
        "ttlMs":0, "cacheScope":"private"}),
    )
}

#[cfg(test)]
mod tests;
