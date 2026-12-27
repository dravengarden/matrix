//! frames.json was recorded with the observation serializer and witness proof
//! from Matrix 68e580ad7ad79c634f211474a3e522253b27a265, synthetic probe values,
//! and a disposable OpenSSH signing key. Each negative fact has its own signature.
use super::*;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::LazyLock};

static FRAMES: LazyLock<BTreeMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("frames.json")).unwrap());
const WALL: i64 = 1_800_000_000_000;
const ONE: u128 = u128::from_be_bytes([1; 16]);
const TWO: u128 = u128::from_be_bytes([0xab; 16]);

fn policy() -> Policy {
    Policy::parse(&FRAMES["policy"], &FRAMES["key"], &FRAMES["digest"]).unwrap()
}
fn issued(now: Instant) -> Core {
    let mut c = Core::new(policy(), &FRAMES["epoch"]).unwrap();
    assert_eq!(c.check(now), Err(Refusal::Waiting));
    let ping = c.issue(now, Ok(ONE)).unwrap();
    assert_eq!(
        ping,
        b"matrix.egress_facts.v1:01010101010101010101010101010101"
    );
    c
}

#[test]
fn real_wire_refresh_is_bound_to_one_boot() {
    let now = Instant::now();
    for (reply, expected) in [("refresh", Ok(())), ("other_boot", Err(Refusal::Boot))] {
        let mut c = issued(now);
        assert!(!c.consume("unrelated", now, WALL));
        assert!(c.consume(&FRAMES["ok"], now, WALL));
        assert_eq!(c.check(now), Ok(()));
        let later = now + REFRESH;
        c.issue(later, Ok(TWO)).unwrap();
        assert!(c.consume(&FRAMES[reply], later, WALL + 30_000));
        assert_eq!(c.check(later), expected);
        assert_eq!(c.check(now + TTL), expected);
    }
}

#[test]
fn signed_but_disallowed_facts_do_not_grant() {
    let now = Instant::now();
    for (case, reason) in [
        ("namespace", Refusal::Signature),
        ("nil_boot", Refusal::Boot),
        ("malformed_boot", Refusal::Boot),
        ("ipv6", Refusal::Ipv6),
        ("address", Refusal::Route),
        ("loopback", Refusal::Route),
        ("google", Refusal::Authorization),
        ("anthropic", Refusal::Authorization),
        ("confinement", Refusal::Confinement),
        ("wrong_digest", Refusal::Digest),
    ] {
        let mut c = issued(now);
        assert!(c.consume(&FRAMES[case], now, WALL));
        assert_eq!(c.check(now), Err(reason), "{case}");
    }
}

#[test]
fn signature_binds_facts_socket_and_nonce() {
    let now = Instant::now();
    let mut c = Core::new(policy(), "other-connection").unwrap();
    c.issue(now, Ok(ONE)).unwrap();
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(now), Err(Refusal::Signature));
    let mut c = issued(now);
    c.consume(
        &FRAMES["ipv6"].replace("route\":true", "route\":false"),
        now,
        WALL,
    );
    assert_eq!(c.check(now), Err(Refusal::Signature));
    let mut c = issued(now);
    c.issue(now, Ok(TWO)).unwrap();
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(now), Err(Refusal::Nonce));
    let mut c = issued(now);
    c.consume(&FRAMES["ok"], now, WALL);
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(now), Err(Refusal::Nonce));
}

#[test]
fn freshness_starts_at_ping_and_boundaries_are_exclusive() {
    let now = Instant::now();
    let mut c = issued(now);
    c.consume(
        &FRAMES["ok"],
        now + Duration::from_millis(29_999),
        WALL + 29_999,
    );
    assert_eq!(c.check(now + Duration::from_millis(89_999)), Ok(()));
    assert_eq!(c.check(now + TTL), Err(Refusal::Stale));
    for (received, wall) in [
        (now + REFRESH, WALL),
        (now, WALL - 30_000),
        (now, WALL + 30_000),
        (now, i64::MIN),
    ] {
        let mut c = issued(now);
        c.consume(&FRAMES["ok"], received, wall);
        assert_eq!(c.check(received), Err(Refusal::Stale));
    }
}

#[test]
fn revocation_consumes_pending_challenge_and_erases_previous_grant() {
    let now = Instant::now();
    for (text, why) in [
        (PREFIX.to_string(), Refusal::Revoked),
        (format!("{PREFIX}{{"), Refusal::Malformed),
        (
            FRAMES["refresh"].replace("\"facts\":", "\"extra\":1,\"facts\":"),
            Refusal::Malformed,
        ),
        (
            format!("{:<width$}", FRAMES["refresh"], width = PREFIX.len() + 8192),
            Refusal::Malformed,
        ),
    ] {
        let mut c = issued(now);
        c.consume(&FRAMES["ok"], now, WALL);
        c.issue(now + REFRESH, Ok(TWO)).unwrap();
        assert!(c.consume(&text, now + REFRESH, WALL + 30_000));
        assert_eq!(c.check(now + REFRESH), Err(why));
        c.consume(&FRAMES["refresh"], now + REFRESH, WALL + 30_000);
        assert_eq!(c.check(now + REFRESH), Err(Refusal::Nonce));
    }
}

#[test]
fn retirement_is_final_and_a_missing_policy_fails_closed() {
    let now = Instant::now();
    let mut c = Connection {
        path: "relative".into(),
        target: "relative".into(),
        core: issued(now),
    };
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(now), Err(Refusal::Policy));
    c.core.issue(now + REFRESH, Ok(TWO)).unwrap();
    c.retire();
    c.consume(&FRAMES["refresh"], now + REFRESH, WALL + 30_000);
    assert_eq!(c.check(now + REFRESH), Err(Refusal::Retired));
    assert_eq!(c.ping(now + REFRESH), Err(Refusal::Retired));
    assert!(
        Connection::open(
            Path::new("relative"),
            &FRAMES["digest"],
            &FRAMES["key"],
            &FRAMES["epoch"]
        )
        .is_err()
    );
}

#[test]
fn enrollment_digest_and_network_are_independent_pins() {
    let text = &FRAMES["policy"];
    let key = &FRAMES["key"];
    assert!(matches!(
        Policy::parse(text, key, &"0".repeat(64)),
        Err(Refusal::Digest)
    ));
    let changed = text.replace("enrollment_key_sha256 = \"", "enrollment_key_sha256 = \"0");
    let parse = |s: &str| Policy::parse(s, key, &format!("{:x}", Sha256::digest(s)));
    assert!(matches!(parse(&changed), Err(Refusal::Key)));
    for bad in [
        text.replace("anthropic", "google"),
        text.replace("ipv4_only_v1", "other"),
        text.replace("192.0.2.10", "127.0.0.1"),
        text.replace("version = 1", "version = 2"),
        format!("{text}egress_profile = \"absent\"\n"),
    ] {
        assert!(matches!(parse(&bad), Err(Refusal::Policy)));
    }
    let lan = text.replace("ipv4_egress = \"192.0.2.10\"\n", "");
    assert!(parse(&lan).is_ok());
    assert!(parse(&lan.replace("\"anthropic\"", "")).is_err());
    for ip in [
        "0.0.0.0",
        "127.0.0.1",
        "224.0.0.1",
        "169.254.1.2",
        "255.255.255.255",
    ] {
        assert!(!observation::valid_address(ip.parse().unwrap()));
    }
}

#[test]
fn refresh_cannot_extend_evidence_by_itself() {
    let now = Instant::now();
    let mut c = issued(now);
    c.consume(&FRAMES["ok"], now, WALL);
    c.issue(now + REFRESH, Ok(TWO)).unwrap();
    assert_eq!(c.check(now + TTL), Err(Refusal::Stale));
    assert!(c.issue(now + TTL, Err(Refusal::Challenge)).is_err());
    assert_eq!(c.check(now + TTL), Err(Refusal::Challenge));
    assert!(Core::new(policy(), "").is_err());
}
