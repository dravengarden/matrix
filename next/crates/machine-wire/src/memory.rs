//! Protocol 81. No backend credential or client-supplied identity crosses the relay.
use serde::{Deserialize, Serialize};
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRequest {
    pub path: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
}
impl MemoryRequest {
    pub fn valid(&self) -> bool {
        (self.path == "/mcp"
            || self.path.strip_prefix("/v1/").is_some_and(|action| {
                !action.is_empty()
                    && action.len() <= 64
                    && action.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            }))
            && self.body.len() <= 1048576
            && self.headers.len() <= 3
            && self.headers.iter().all(|(k, v)| {
                matches!(
                    k.as_str(),
                    "mcp-protocol-version" | "mcp-method" | "mcp-name"
                ) && v.len() <= 1024
                    && !v.contains(['\r', '\n', '\0'])
            })
    }
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryIdentity {
    pub provider: String,
    pub session: String,
    pub machine: String,
    pub workspace: Option<String>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryResponse {
    pub status: u16,
    pub body: String,
}
impl MemoryResponse {
    pub fn unavailable() -> Self {
        Self {
            status: 503,
            body: r#"{"error":"memory_unavailable"}"#.into(),
        }
    }
}

#[test]
fn reject_unbound_memory_paths_and_headers() {
    let mut r = MemoryRequest {
        path: "/mcp".into(),
        headers: vec![],
        body: "{}".into(),
    };
    assert!(r.valid());
    for path in [
        "/v1/../health",
        "/v1/",
        "/mcp/direct",
        "/mcp/blitz",
        "/mcp?session=other",
    ] {
        r.path = path.into();
        assert!(!r.valid());
    }
    r.path = "/mcp".into();
    for (key, value) in [("x-zion-binding", "x"), ("mcp-method", "x\r\nfoo")] {
        r.headers = vec![(key.into(), value.into())];
        assert!(!r.valid());
    }
    r.headers.clear();
    r.body = "x".repeat(1048577);
    assert!(!r.valid());
}
