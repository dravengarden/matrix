use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use matrix_server_auth::netmap::{
    EndpointHints, Netmap, NetmapEntry, OwnerKeyPins, OwnerPasskeyAssertion, StableNodeIdentity,
};
use sha2::{Digest, Sha256};

// Freeze the Home clock within K1's wall-clock retention window. Leave room
// to advance it on replay without moving beyond the writer clock.
pub(super) fn home_now() -> i64 {
    static NOW: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *NOW.get_or_init(|| chrono::Utc::now().timestamp_millis() - 1000)
}

pub(super) const DAY: i64 = 86_400_000;

// Fixed P-256 fixtures exercise the real verifier without a test bypass.
// The owner signed each WebAuthn challenge below. Only the Home needs a route.
const OWNER: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEYMV9VFi39S4cMH4XRVUja1BSVlK3Mbzk8ZDfRkLeLMECyUBdXRVhXRpCu9oKkQY05oA99a4VuwUtGA8M244fVg";
const NODE: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAENTPD-JYbdh1CJyF9Zl6C9_vaVXNZGszlgVc4mPujG_zPTkrHqEOjDYYLMUPxN2bGXGIwrp8DUX-pjU7qGjcq1A";
const ROUTE: &str =
    "tOKN4vEWxIGdfaDUoaZI2FgQnN8bHCa-Q01wvYknbh1mP730VTtAwyXdTejpBKge3eaEmRcY2EDL2UsQgeD6Eg";

fn decode(value: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(value).unwrap()
}

pub(super) fn pins() -> OwnerKeyPins {
    OwnerKeyPins::new("example.com", "https://example.com", vec![decode(OWNER)]).unwrap()
}

fn entry(id: &str, role: &str, generation: u64, signature: &str) -> NetmapEntry {
    let identity = StableNodeIdentity {
        node_id: id.into(),
        role: role.into(),
        pubkey_p256_spki: decode(NODE),
        generation,
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(identity.signing_bytes().unwrap()));
    let client_data_json = format!(
        r#"{{"challenge":"{challenge}","origin":"https://example.com","type":"webauthn.get"}}"#
    )
    .into_bytes();
    let mut authenticator_data = Sha256::digest("example.com").to_vec();
    authenticator_data.extend([5, 0, 0, 0, 1]);
    NetmapEntry {
        identity,
        owner_assertion: OwnerPasskeyAssertion {
            authenticator_data,
            client_data_json,
            signature_der: decode(signature),
        },
        hints: EndpointHints {
            lan_ips: vec!["192.168.0.1".parse().unwrap()],
            tailnet_ip: None,
            edge_hostname: None,
            sealing_pubkey_hint: None,
            issued_at_ms: 1_700_000_000_000,
        },
        hints_signature: decode(ROUTE),
    }
}

pub(super) fn map(seq: u64) -> Netmap {
    Netmap {
        seq,
        not_after_ms: home_now() + DAY,
        entries: vec![
            entry(
                "other",
                "home",
                2,
                "MEQCIG4UCJOYO0ILsfPkg9qunkjHMVtHhJqjxMR5LCp80AujAiBPnie3N4o4mYmGaDt2EOE3nzTtrkbtuGOYHGFjvjSykQ",
            ),
            entry(
                "phone",
                "client",
                3,
                "MEQCIElspQmj0vLhwu_xjZStWXwqHq5UW-sd9LqcArAOUMfBAiBlVcbMB-w4qe8kEdH_9_hdNbZoM1nOcJKnep_IGJJSDQ",
            ),
            entry(
                "worker",
                "runtime-only",
                1,
                "MEUCIDx5xtF_D0LiKMnCSiMq0J9Pkj8E1edA9G5CMePHZ6TKAiEAm9qz1ZaorpDGp7j5tb0ZM8EZyFkl76ppqqNXZbf8CRk",
            ),
            entry(
                "browser",
                "browser",
                1,
                "MEUCIGaA6PJ_pnfxDzUmbdxoR02vwWkSlgzSuvHJ1Xej9kTaAiEA-1Z5_ZmfAGwA07cZocEDrBBIoVzLqQDHIoBA-RaYwkw",
            ),
            entry(
                "unknown-role",
                "other",
                1,
                "MEQCIBcaV70S6mOTIUDHAS53p6phObUfqCZ88ECv_aDxqRwRAiAnFy7eJyrbH9x9EtO8xTPmD51FigqSumL3k_qaWNYh4A",
            ),
        ],
        revocations: vec![],
    }
}
