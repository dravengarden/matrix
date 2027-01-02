//! Short-lived private overflow, after the old agent_api/overflow.rs. The
//! gateway authorizes every request; the store additionally binds each entry
//! to the exact launch that produced it. No persistent data or new credential.
use super::finish::{MAX_RESULT_BYTES, largest_fields};
use aside::Mutex;
use clock::Instant;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::LazyLock,
    time::Duration,
};

const OVERFLOW_ROOT: &str = "cowboy://overflow/";
const READ_PREFIX: &str = "// cowboy:mcp-overflow-read ";
const TTL: Duration = Duration::from_millis(120_000);
const MAX_ENTRIES: usize = 128;
const MAX_STORED_BYTES: usize = 16 * 1024 * 1024;
const MAX_REPLY_BYTES: usize = 256 * 1024;

struct Entry {
    scope: String,
    text: String,
    since: Instant,
}

#[derive(Default)]
struct Store(Mutex<BTreeMap<String, Entry>>);
static STORE: LazyLock<Store> = LazyLock::new(Store::default);

/// The exact launch. A grant of the gateway lives as long as its epoch.
pub(super) fn scope(binding: &machine_link::Session) -> String {
    json!([binding.launch.session_id, binding.epoch]).to_string()
}

fn valid_uri(uri: &str) -> bool {
    uri.strip_prefix(OVERFLOW_ROOT).is_some_and(|id| {
        id.len() == 36
            && id.bytes().enumerate().all(|(at, b)| match at {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
            })
    })
}

/// Only the exact reserved body, never a partial program or arbitrary URI.
pub(super) fn requested(code: &str) -> Option<&str> {
    code.strip_prefix(READ_PREFIX).filter(|uri| valid_uri(uri))
}

pub(super) fn spill(scope: &str, value: &Value) -> Option<Value> {
    STORE.spill(scope, value, Instant::now())
}

pub(super) fn read(scope: &str, uri: &str) -> Option<Value> {
    STORE.read(scope, uri, Instant::now())
}

impl Store {
    fn spill(&self, scope: &str, value: &Value, now: Instant) -> Option<Value> {
        // Unstructured text still requires an explicit projection/window.
        if !value.is_object() && !value.is_array() {
            return None;
        }
        let bytes = serde_json::to_vec(value).ok()?.len();
        if !(MAX_RESULT_BYTES + 1..=MAX_REPLY_BYTES).contains(&bytes) {
            return None;
        }
        let text = json!({"content":[],"structuredContent":value,"isError":false}).to_string();
        let size = text.len();
        let mut random = [0; 16];
        getrandom::fill(&mut random).ok()?;
        // Version 4, variant 1: the shim accepts only a UUID.
        random[6] = random[6] & 0x0f | 0x40;
        random[8] = random[8] & 0x3f | 0x80;
        let hex = format!("{:032x}", u128::from_be_bytes(random));
        let uri = format!(
            "{OVERFLOW_ROOT}{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        );
        let mut entries = self.0.lock().ok()?;
        entries.retain(|_, entry| now.duration_since(entry.since) < TTL);
        let stored: usize = entries.values().map(|entry| entry.text.len()).sum();
        if entries.len() >= MAX_ENTRIES || stored + size > MAX_STORED_BYTES {
            return None;
        }
        entries.insert(
            uri.clone(),
            Entry {
                scope: scope.to_owned(),
                text,
                since: now,
            },
        );
        Some(json!({
            "schema":1, "state":"ok",
            "value":{"overflow":true,"resource_uri":uri,"sizeBytes":bytes,
                "largest":largest_fields(value),"ttlMs":TTL.as_millis() as u64,
                "message":"Read the resource for the full original value in structuredContent."},
            "resource_link":{"type":"resource_link","uri":uri,"name":"Full result","mimeType":"application/json","size":size},
        }))
    }

    fn read(&self, scope: &str, uri: &str, now: Instant) -> Option<Value> {
        let mut entries = self.0.lock().ok()?;
        entries.retain(|_, entry| now.duration_since(entry.since) < TTL);
        let entry = entries.get(uri).filter(|entry| entry.scope == scope)?;
        let left = TTL - now.duration_since(entry.since);
        Some(json!({
            "contents":[{"uri":uri,"mimeType":"application/json","text":entry.text}],
            "ttlMs":left.as_millis() as u64,"cacheScope":"private",
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The old test, with the clock of this process.
    #[test]
    fn structured_overflow_is_private_bounded_expiring_and_lossless() {
        let store = Store::default();
        let now = Instant::now();
        let value = json!({"rows":[{"text":"中".repeat(MAX_RESULT_BYTES)}]});
        let result = store.spill("session/1", &value, now).unwrap();
        let uri = result["value"]["resource_uri"].as_str().unwrap();
        assert_eq!(
            requested(&format!("{READ_PREFIX}{uri}")),
            Some(uri),
            "the shim's reserved body"
        );
        assert_eq!(result["resource_link"]["uri"], uri);
        assert_eq!(result["value"]["overflow"], true);
        assert!(result.to_string().len() < MAX_RESULT_BYTES);
        let resource = store
            .read("session/1", uri, now + Duration::from_millis(1))
            .unwrap();
        assert_eq!(resource["cacheScope"], "private");
        assert_eq!(resource["ttlMs"], 119_999);
        let full: Value =
            serde_json::from_str(resource["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(full["structuredContent"], value);
        for other in ["session/2", "other/1", ""] {
            assert!(store.read(other, uri, now).is_none(), "{other}");
        }
        assert!(store.read("session/1", uri, now + TTL).is_none());
        assert!(store.spill("s", &json!("x".repeat(20_000)), now).is_none());
        assert!(store.spill("s", &json!({"small":1}), now).is_none());
        let large = json!(["x".repeat(300_000)]);
        assert!(store.spill("s", &large, now).is_none());
        let page = json!(["x".repeat(200_000)]);
        let kept = (0..200)
            .filter(|_| store.spill("s", &page, now).is_some())
            .count();
        assert!((80..84).contains(&kept), "16 MiB at most: {kept}");
    }

    #[test]
    fn only_the_exact_reserved_body_is_a_resource() {
        for bad in ["", "x", "00000000-0000-0000-0000-00000000000G"] {
            assert!(requested(&format!("{READ_PREFIX}{OVERFLOW_ROOT}{bad}")).is_none());
        }
        let good = format!("{READ_PREFIX}{OVERFLOW_ROOT}00000000-0000-0000-0000-000000000001");
        assert!(requested(&good).is_some());
        assert!(requested(&format!("{good}\nreturn 1")).is_none());
    }
}
