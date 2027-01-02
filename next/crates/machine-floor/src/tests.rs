//! frames.json was recorded with the observation serializer and witness proof
//! from Matrix 68e580ad7ad79c634f211474a3e522253b27a265, synthetic probe values,
//! and a disposable OpenSSH signing key. Each negative fact has its own signature.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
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
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Waiting));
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
        assert_eq!(c.check(Vendor::Google, now), Ok(()));
        let later = now + REFRESH;
        c.issue(later, Ok(TWO)).unwrap();
        assert!(c.consume(&FRAMES[reply], later, WALL + 30_000));
        assert_eq!(c.check(Vendor::Google, later), expected);
        assert_eq!(c.check(Vendor::Google, now + TTL), expected);
    }
}

#[test]
fn signed_but_disallowed_facts_do_not_grant() {
    let now = Instant::now();
    for (case, reason) in [
        ("namespace", Refusal::Signature),
        ("nil_boot", Refusal::Boot),
        ("malformed_boot", Refusal::Boot),
        ("address", Refusal::Route),
        ("loopback", Refusal::Route),
        ("google", Refusal::Authorization),
        ("anthropic", Refusal::Authorization),
        ("confinement", Refusal::Confinement),
        ("wrong_digest", Refusal::Digest),
    ] {
        let mut c = issued(now);
        assert!(c.consume(&FRAMES[case], now, WALL));
        assert_eq!(c.check(Vendor::Google, now), Err(reason), "{case}");
    }
}

#[test]
fn signature_binds_facts_socket_and_nonce() {
    let now = Instant::now();
    let mut c = Core::new(policy(), "other-connection").unwrap();
    c.issue(now, Ok(ONE)).unwrap();
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Signature));
    let mut c = issued(now);
    c.consume(
        &FRAMES["ipv6"].replace("route\":true", "route\":false"),
        now,
        WALL,
    );
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Signature));
    let mut c = issued(now);
    c.issue(now, Ok(TWO)).unwrap();
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Nonce));
    let mut c = issued(now);
    c.consume(&FRAMES["ok"], now, WALL);
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Nonce));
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
    assert_eq!(
        c.check(Vendor::Google, now + Duration::from_millis(89_999)),
        Ok(())
    );
    assert_eq!(c.check(Vendor::Google, now + TTL), Err(Refusal::Stale));
    for (received, wall) in [
        (now + REFRESH, WALL),
        (now, WALL - 30_000),
        (now, WALL + 30_000),
        (now, i64::MIN),
    ] {
        let mut c = issued(now);
        c.consume(&FRAMES["ok"], received, wall);
        assert_eq!(c.check(Vendor::Google, received), Err(Refusal::Stale));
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
        assert_eq!(c.check(Vendor::Google, now + REFRESH), Err(why));
        c.consume(&FRAMES["refresh"], now + REFRESH, WALL + 30_000);
        assert_eq!(c.check(Vendor::Google, now + REFRESH), Err(Refusal::Nonce));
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
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Policy));
    c.core.issue(now + REFRESH, Ok(TWO)).unwrap();
    c.retire();
    c.consume(&FRAMES["refresh"], now + REFRESH, WALL + 30_000);
    assert_eq!(
        c.check(Vendor::Google, now + REFRESH),
        Err(Refusal::Retired)
    );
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
        text.replace("anthropic", "unknown"),
        text.replace("ipv4_only_v1", "other"),
        text.replace("192.0.2.10", "127.0.0.1"),
        text.replace("version = 1", "version = 2"),
        format!("{text}egress_profile = \"absent\"\n"),
    ] {
        assert!(matches!(parse(&bad), Err(Refusal::Policy)));
    }
    let lan = text.replace("ipv4_egress = \"192.0.2.10\"\n", "");
    assert!(parse(&lan).is_err());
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

/// What `next/install/floor.nix` writes for a host whose Google traffic has its own exit.
#[test]
fn an_exit_profile_serves_google_only_and_must_be_whole() {
    let text = FRAMES["policy"].clone()
        + r#"egress_profile = "google"

[egress_profiles.google]
kind = "unix_http_netns_v1"
launcher = "/usr/local/libexec/matrix-warp-enter"
proxy_socket = "/run/matrix-warp/http-proxy.sock"
health_file = "/run/matrix-warp/health.json"
max_health_age_secs = 180
"#;
    let parse =
        |s: &str| Policy::parse(s, &FRAMES["key"], &format!("{:x}", Sha256::digest(s))).is_ok();
    assert!(parse(&text));
    for (from, to) in [
        ("profiles.google", "profiles.other"),
        ("\"/usr/", "\"usr/"),
        ("= 180", "= 0"),
        ("unix_http_netns_v1", "none"),
    ] {
        assert!(!parse(&text.replace(from, to)), "{to}");
    }
}

#[test]
fn refresh_cannot_extend_evidence_by_itself() {
    let now = Instant::now();
    let mut c = issued(now);
    c.consume(&FRAMES["ok"], now, WALL);
    c.issue(now + REFRESH, Ok(TWO)).unwrap();
    assert_eq!(c.check(Vendor::Google, now + TTL), Err(Refusal::Stale));
    assert!(c.issue(now + TTL, Err(Refusal::Challenge)).is_err());
    assert_eq!(c.check(Vendor::Google, now + TTL), Err(Refusal::Challenge));
    assert!(Core::new(policy(), "").is_err());
}

#[test]
fn host_ipv6_requires_signed_confinement() {
    let now = Instant::now();
    let mut c = issued(now);
    c.consume(&FRAMES["ipv6"], now, WALL);
    assert_eq!(c.check(Vendor::Google, now), Ok(()));
    let mut c = issued(now);
    c.consume(&FRAMES["confinement"], now, WALL);
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Confinement));
}

#[test]
fn permission_is_specific_to_vendor_policy_and_address() {
    let now = Instant::now();
    let mut c = issued(now);
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(Vendor::Anthropic, now), Err(Refusal::Authorization));
    c.issue(now, Ok(ONE)).unwrap();
    c.consume(&FRAMES["address"], now, WALL);
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Route));

    let mut f = serde_json::from_str::<Reply>(FRAMES["ok"].strip_prefix(PREFIX).unwrap())
        .unwrap()
        .facts;
    f.authorized.anthropic = true;
    f.authorized.google = false;
    let text = FRAMES["policy"]
        .replace("\"anthropic\"", "\"google\"")
        .replace("vendor.google", "vendor.anthropic");
    for source in [
        text.clone(),
        text.replace("\"google\"", ""),
        format!(
            "{text}\n[vendor.google]\nipv4_egress=\"192.0.2.10\"\nrequire_network=\"ipv4_only_v1\"\n"
        ),
    ] {
        f.floor_file_digest = format!("{:x}", Sha256::digest(&source));
        let p = Policy::parse(&source, &FRAMES["key"], &f.floor_file_digest).unwrap();
        c.evidence = Ok((now, p.check(&f).unwrap()));
        assert_eq!(c.check(Vendor::Anthropic, now), Ok(()));
        assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Authorization));
        f.authorized.google = true;
        assert_eq!(p.check(&f), Err(Refusal::Authorization));
        f.authorized.google = false;
    }
}

#[test]
fn connection_address_cannot_switch_between_vendor_pins() {
    let now = Instant::now();
    let mut c = issued(now);
    c.address = Some("192.0.2.11".parse().unwrap());
    c.consume(&FRAMES["ok"], now, WALL);
    assert_eq!(c.check(Vendor::Google, now), Err(Refusal::Route));
}

/// A disposable host with its own key. The signature is made here, so every
/// observation below is genuine for the host that sends it.
struct Host(ed25519_dalek::SigningKey);
impl Host {
    fn new(seed: u8) -> Self {
        Self(ed25519_dalek::SigningKey::from_bytes(&[seed; 32]))
    }
    fn blob(&self) -> Vec<u8> {
        let mut blob = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
        blob.extend_from_slice(self.0.verifying_key().as_bytes());
        blob
    }
    fn key(&self) -> String {
        format!("ssh-ed25519 {}", STANDARD.encode(self.blob()))
    }
    fn floor(&self, exit: &str) -> String {
        format!(
            "version = 1\nenrollment_key_sha256 = \"{:x}\"\ndeny_vendors = []\n[vendor.anthropic]\nipv4_egress = \"{exit}\"\nrequire_network = \"ipv4_only_v1\"\n",
            Sha256::digest(self.blob())
        )
    }
    fn reply(&self, exit: &str, digest: &str, epoch: &str, nonce: u128) -> String {
        use ed25519_dalek::Signer;
        let facts = observation::Facts {
            authorized: observation::Authorization {
                anthropic: true,
                google: false,
            },
            ipv4_egress: exit.parse().unwrap(),
            global_ipv6_route: false,
            floor_file_digest: digest.into(),
            confinement_capable: true,
            boot_id: "e2c77538-2aa4-46df-9642-540c4782d297".into(),
            observed_at_ms: WALL,
        };
        let challenge = format!("{nonce:032x}");
        let mut field = Vec::new();
        let mut put = |data: &[u8]| {
            field.extend_from_slice(&(data.len() as u32).to_be_bytes());
            field.extend_from_slice(data);
        };
        for data in [&b"cowboy-machine-v1"[..], b"", b"sha512"] {
            put(data);
        }
        let hash = sha2::Sha512::digest(facts.proof(epoch, &challenge).unwrap());
        let mut signed = [&b"SSHSIG"[..], &field].concat();
        signed.extend_from_slice(&64u32.to_be_bytes());
        signed.extend_from_slice(&hash);
        let mut armor = [&b"SSHSIG\0\0\0\x01\0\0\0\x33"[..], &self.blob(), &field].concat();
        armor.extend_from_slice(b"\0\0\0\x53\0\0\0\x0bssh-ed25519\0\0\0\x40");
        armor.extend_from_slice(&self.0.sign(&signed).to_bytes());
        let signature = format!(
            "-----BEGIN SSH SIGNATURE-----\n{}\n-----END SSH SIGNATURE-----\n",
            STANDARD.encode(armor)
        );
        let reply = Reply {
            challenge,
            facts,
            signature,
        };
        format!("{PREFIX}{}", serde_json::to_string(&reply).unwrap())
    }
}

/// The host that may serve Anthropic is one key with one exit, in one reviewed
/// file. A second host fails on each of them, also with a copied configuration.
#[test]
fn a_second_host_never_serves_anthropic() {
    const EXIT: &str = "192.0.2.10";
    let (first, second) = (Host::new(1), Host::new(2));
    let floor = first.floor(EXIT);
    let digest = format!("{:x}", Sha256::digest(&floor));
    // The key that connected, the host that signs, the exit it really has.
    let ask = |file: &str, key: &Host, signer: &Host, exit: &str| {
        let now = Instant::now();
        let mut line = Core::new(Policy::parse(file, &key.key(), &digest)?, "line")?;
        line.issue(now, Ok(ONE))?;
        // An honest host names the file it really has.
        let own = format!("{:x}", Sha256::digest(file));
        assert!(line.consume(&signer.reply(exit, &own, "line", ONE), now, WALL));
        line.check(Vendor::Anthropic, now)
    };
    assert_eq!(ask(&floor, &first, &first, EXIT), Ok(()));
    for (name, result, why) in [
        (
            "copied file, own key",
            ask(&floor, &second, &second, EXIT),
            Refusal::Key,
        ),
        (
            "own file in its place",
            ask(&second.floor("192.0.2.11"), &second, &second, "192.0.2.11"),
            Refusal::Digest,
        ),
        (
            "answer on the line of the first",
            ask(&floor, &first, &second, EXIT),
            Refusal::Signature,
        ),
        (
            "copied file and key, own exit",
            ask(&floor, &first, &first, "192.0.2.11"),
            Refusal::Route,
        ),
        (
            "an exit that only begins alike",
            ask(&floor, &first, &first, "192.0.2.1"),
            Refusal::Route,
        ),
    ] {
        assert_eq!(result, Err(why), "{name}");
    }
}
