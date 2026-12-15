//! Overflow resources travel over the existing authenticated AgentRead
//! gateway. The exact reserved body is not executed as code; the Controller
//! interprets it as a read of an already-produced result for the current grant.

use super::{Action, exchange, wiring};
use serde_json::Value;

pub const OVERFLOW_ROOT: &str = "cowboy://overflow/";
const READ_PREFIX: &str = "// cowboy:mcp-overflow-read ";

fn valid_uri(uri: &str) -> bool {
    uri.strip_prefix(OVERFLOW_ROOT).is_some_and(|id| {
        uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.hyphenated().to_string() == id)
    })
}

/// Construct the reserved AgentRead body for a canonical overflow URI.
pub fn overflow_read_code(uri: &str) -> Option<String> {
    valid_uri(uri).then(|| format!("{READ_PREFIX}{uri}"))
}

/// Parse only the exact reserved body, never a partial program or arbitrary URI.
pub fn overflow_read_uri(code: &str) -> Option<&str> {
    code.strip_prefix(READ_PREFIX).filter(|uri| valid_uri(uri))
}

pub(super) fn valid_link(link: &Value) -> bool {
    link["type"] == "resource_link"
        && link["mimeType"] == "application/json"
        && link["uri"].as_str().is_some_and(valid_uri)
}

pub(super) async fn read(uri: &str) -> Result<Value, (i64, String)> {
    let not_found = || {
        (-32002, "resource not found: the Matrix overflow link may be expired, invalid or unavailable to this session; re-run matrix_read with a narrower projection".to_owned())
    };
    let code = overflow_read_code(uri).ok_or_else(not_found)?;
    let context = wiring().map_err(|_| not_found())?;
    let action = Action::AgentRead {
        code,
        language: Some("js".into()),
        format: None,
        timeout_ms: None,
    };
    let timeout = action.wait_ms();
    let mut reply = exchange(context, action, timeout).await;
    let resource = reply["value"].take();
    if reply["state"] != "ok" || !valid_resource(uri, &resource) {
        return Err(not_found());
    }
    Ok(resource)
}

fn valid_resource(uri: &str, resource: &Value) -> bool {
    resource["cacheScope"] == "private"
        && resource["ttlMs"].as_u64().is_some_and(|ttl| ttl > 0)
        && resource["contents"].as_array().is_some_and(|items| {
            items.len() == 1
                && items[0]["uri"] == uri
                && items[0]["mimeType"] == "application/json"
                && items[0]["text"].is_string()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_read_marker_accepts_only_exact_canonical_resource_uris() {
        let uri = "cowboy://overflow/00000000-0000-0000-0000-000000000001";
        let code = overflow_read_code(uri).unwrap();
        assert_eq!(overflow_read_uri(&code), Some(uri));
        for bad in [
            format!("{uri}/extra"),
            format!("{uri}?another=1"),
            format!("{uri}#other"),
            "cowboy://overflow/not-a-uuid".into(),
            "file:///tmp/resource".into(),
        ] {
            assert!(overflow_read_code(&bad).is_none());
        }
        assert!(overflow_read_uri(&format!("{code}\nreturn 1")).is_none());
    }
    #[test]
    fn overflow_resource_must_match_requested_uri_and_private_cache_scope() {
        let uri = "cowboy://overflow/00000000-0000-0000-0000-000000000001";
        let mut resource = serde_json::json!({"ttlMs":1000,"cacheScope":"private",
            "contents":[{"uri":uri,"mimeType":"application/json","text":"{}"}]});
        assert!(valid_resource(uri, &resource));
        assert!(!valid_resource(
            "cowboy://overflow/00000000-0000-0000-0000-000000000002",
            &resource
        ));
        resource["cacheScope"] = serde_json::json!("public");
        assert!(!valid_resource(uri, &resource));
        resource["cacheScope"] = serde_json::json!("private");
        resource["ttlMs"] = serde_json::json!(0);
        assert!(!valid_resource(uri, &resource));
    }
}
