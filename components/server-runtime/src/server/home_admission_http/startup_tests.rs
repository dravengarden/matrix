use super::super::{VerifiedHomeAdmissionOrigin, routes};
use super::*;
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use cardea_core::kernel_v4::hybrid::{
    MAX_JWS_LEN, ML_PUBLIC_KEY_LEN, SEED_LEN, SigningKey, sign_jws,
};
use serde_json::{Value, json};
use tower::ServiceExt;

const OWNER: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEYMV9VFi39S4cMH4XRVUja1BSVlK3Mbzk8ZDfRkLeLMECyUBdXRVhXRpCu9oKkQY05oA99a4VuwUtGA8M244fVg";
const LEGACY_PIN: &str = "gDk4pmeNCooKFIcBfZXFcfqzeln__JvjKaln8QjJM9I";

fn second_key() -> SigningKey {
    SigningKey::from_seed(&[43; SEED_LEN])
}

fn config(dir: &Path) -> Value {
    json!({"schema": CONFIG_SCHEMA, "home_id":"home", "state_dir":dir.join("state"),
        "daily_budget_cap_minor":10, "owner_keys":[OWNER], "netmap_verifier_keys":[netmap_fixture::pin()]})
}

async fn open(path: &Path) -> Result<Arc<HomeAdmissionHttpService>> {
    Ok(
        open_from_config_json(&fs::read(path)?, Arc::new(|_| Ok(())))
            .await?
            .service,
    )
}

#[tokio::test]
async fn rejects_invalid_config_before_creating_state() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config");
    let pin = netmap_fixture::pin();
    assert_eq!(pin.len(), 2646);
    let first = URL_SAFE_NO_PAD.decode(&pin).unwrap();
    let mut shared_ml = *second_key().public_key();
    shared_ml[..ML_PUBLIC_KEY_LEN].copy_from_slice(&first[..ML_PUBLIC_KEY_LEN]);
    let mut shared_ed = *second_key().public_key();
    shared_ed[ML_PUBLIC_KEY_LEN..].copy_from_slice(&first[ML_PUBLIC_KEY_LEN..]);
    for (field, value) in [
        ("netmap_verifier_keys", json!([LEGACY_PIN])),
        ("netmap_verifier_keys", json!([format!("{pin}=")])),
        (
            "netmap_verifier_keys",
            json!([pin, URL_SAFE_NO_PAD.encode(shared_ml)]),
        ),
        (
            "netmap_verifier_keys",
            json!([pin, URL_SAFE_NO_PAD.encode(shared_ed)]),
        ),
        ("unknown", json!(true)),
        ("schema", json!("v0")),
        ("home_id", json!(" ")),
        ("state_dir", json!("relative")),
        ("daily_budget_cap_minor", json!(0)),
        ("owner_keys", json!([])),
        ("owner_keys", json!([OWNER, OWNER, OWNER])),
        ("owner_keys", json!([OWNER, OWNER])),
        ("owner_keys", json!(["!!!!"])),
        ("owner_keys", json!([netmap_fixture::pin()])),
        ("netmap_verifier_keys", json!([])),
        ("netmap_verifier_keys", json!([pin, pin, pin])),
        ("netmap_verifier_keys", json!([pin, pin])),
        ("netmap_verifier_keys", json!([OWNER])),
        (
            "netmap_verifier_keys",
            json!([URL_SAFE_NO_PAD.encode([0; 32])]),
        ),
    ] {
        let mut cfg = config(tmp.path());
        cfg[field] = value;
        fs::write(&path, cfg.to_string()).unwrap();
        assert!(open(&path).await.is_err(), "{field}");
        assert!(!tmp.path().join("state").exists());
    }
}

#[test]
fn cardea_v1_admission_rejects_netmap_reuse_of_either_ed25519_key() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let provider = crate::cardea_fixture::v1_provider(tmp.path(), 1);
    let profile = provider.v4().unwrap();
    let keys = profile.all_public_key_bytes();
    assert_eq!(keys.len(), 2);
    check_cardea_pins(&[decode_pin(&netmap_fixture::pin())?], profile)?;
    for key in keys {
        let mut shared = *second_key().public_key();
        shared[ML_PUBLIC_KEY_LEN..].copy_from_slice(key);
        let pin = decode_pin(&URL_SAFE_NO_PAD.encode(shared))?;
        assert!(check_cardea_pins(&[pin], profile).is_err());
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_cardea_principal_and_receipt_pins_without_pack_runtime() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir()?;
    let base_provider = crate::oidc::cardea_v4::cardea_v4_provider(tmp.path());
    drop(base_provider);
    let mut cfg_doc: Value = serde_json::from_slice(&fs::read(tmp.path().join("config"))?)?;
    let retiring_receipt = SigningKey::from_seed(&[55; SEED_LEN]);
    cfg_doc["receipt_jwks"]["retiring"] = json!({
        "kty": "AKP",
        "alg": cardea_core::kernel_v4::hybrid::JOSE_ALG,
        "pub": URL_SAFE_NO_PAD.encode(retiring_receipt.public_key()),
        "kid": retiring_receipt.key_id(),
        "use": "sig",
    });
    let v4_path = tmp.path().join("config-retiring");
    fs::write(&v4_path, serde_json::to_vec(&cfg_doc)?)?;
    fs::set_permissions(&v4_path, fs::Permissions::from_mode(0o600))?;
    let provider = Arc::new(OidcProvider::load(&v4_path)?);
    let profile = provider.v4().unwrap();
    assert_eq!(profile.all_public_key_bytes().len(), 5);
    check_cardea_pins(&[decode_pin(&netmap_fixture::pin())?], profile)?;

    let unrelated = SigningKey::from_seed(&[77; SEED_LEN]);
    let unrelated_pk = unrelated.public_key();
    let ml_len = cardea_core::kernel_v4::hybrid::ML_PUBLIC_KEY_LEN;
    let mut forbidden_pins = Vec::new();
    for existing in profile.all_public_key_bytes() {
        // Exact reuse of principal, ID, access, active receipt, or retiring receipt key.
        forbidden_pins.push(URL_SAFE_NO_PAD.encode(existing));
        // Sharing only the ML-DSA-65 half.
        let mut shared_ml = existing[..ml_len].to_vec();
        shared_ml.extend_from_slice(&unrelated_pk[ml_len..]);
        forbidden_pins.push(URL_SAFE_NO_PAD.encode(&shared_ml));
        // Sharing only the Ed25519 half.
        let mut shared_ed = unrelated_pk[..ml_len].to_vec();
        shared_ed.extend_from_slice(&existing[ml_len..]);
        forbidden_pins.push(URL_SAFE_NO_PAD.encode(&shared_ed));
    }
    for pin in forbidden_pins {
        let mut cfg = config(tmp.path());
        cfg["netmap_verifier_keys"] = json!([pin]);
        let result = open_config(
            &serde_json::to_vec(&cfg)?,
            Arc::new(|_| Ok(())),
            None,
            Some(profile),
            cardea_auth(None),
            None,
        )
        .await;
        assert!(result.is_err());
        assert!(!tmp.path().join("state").exists());
    }
    Ok(())
}

#[tokio::test]
async fn initialized_store_never_resets_on_missing_or_invalid_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config");
    fs::write(&path, config(tmp.path()).to_string()).unwrap();
    let snapshot = tmp.path().join("state").join(SNAPSHOT);
    let service = open(&path).await.unwrap();
    assert!(open(&path).await.is_err());
    drop(service);
    let saved = fs::read_to_string(&snapshot).unwrap();
    for bad in [
        "{".to_string(),
        saved.replace(FLOOR_SCHEMA, "other"),
        saved.replace("\"highest_seq\":0", "\"highest_seq\":1"),
        saved.replacen('{', "{\"extra\":0,", 1),
        saved.replace("\"highest_seq\":", "\"extra\":0,\"highest_seq\":"),
    ] {
        fs::write(&snapshot, bad).unwrap();
        assert!(open(&path).await.is_err());
    }
    assert!(tmp.path().join("state/home.sqlite3").is_file());
    fs::remove_file(snapshot).unwrap();
    assert!(open(&path).await.is_err());
}

fn app(service: Arc<HomeAdmissionHttpService>) -> Router {
    routes()
        .layer(Extension(service))
        .layer(Extension(VerifiedHomeAdmissionOrigin::LocalLoopback))
}

fn map(seq: u64) -> Value {
    json!({"seq":seq,"not_after_ms":1,"entries":[],
        "revocations":[{"node_id":"peer","revoked_generation":3}]})
}

fn signed(seq: u64) -> String {
    netmap_fixture::sign(map(seq).to_string().as_bytes())
}

async fn update(app: &Router, token: &str) -> StatusCode {
    let body = json!({"signed_netmap":token});
    let response = app
        .clone()
        .oneshot(
            Request::post("/v1/home/netmap/revocations")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let expected = match status {
        StatusCode::FORBIDDEN => "invalid_signature",
        StatusCode::BAD_REQUEST => "invalid_request",
        StatusCode::PAYLOAD_TOO_LARGE => "payload_too_large",
        _ => return status,
    };
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({"error":expected})
    );
    status
}

fn rejected_tokens() -> Vec<String> {
    let key = SigningKey::from_seed(&[42; SEED_LEN]);
    let payload = map(7).to_string();
    let token = signed(7);
    let parts: Vec<_> = token.split('.').collect();
    let mut invalid = vec![
        sign_jws(&key, "cardea-receipt+jwt", payload.as_bytes(), &[0; 32]),
        sign_jws(&second_key(), NETMAP_JWS_TYP, payload.as_bytes(), &[0; 32]),
        format!(
            "{}.{}.{}",
            parts[0],
            URL_SAFE_NO_PAD.encode(map(8).to_string()),
            parts[2]
        ),
    ];
    for (field, value) in [("alg", "EdDSA".to_owned()), ("kid", second_key().key_id())] {
        let mut header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        header[field] = json!(value);
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            parts[1]
        );
        let signature = key.sign(
            cardea_core::kernel_v4::hybrid::Context::Jws,
            input.as_bytes(),
            &[0; 32],
        );
        invalid.push(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)));
    }
    for index in [0, cardea_core::kernel_v4::hybrid::ML_SIGNATURE_LEN] {
        let mut signature = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        signature[index] ^= 1;
        invalid.push(format!(
            "{}.{}.{}",
            parts[0],
            parts[1],
            URL_SAFE_NO_PAD.encode(signature)
        ));
    }
    invalid
}

#[tokio::test]
async fn applies_large_signed_netmap_above_24kib_and_rejects_oversize() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    let router = app(open_from_config_json(
        &serde_json::to_vec(&config(tmp.path()))?,
        Arc::new(move |ids| {
            record.lock().extend_from_slice(ids);
            Ok(())
        }),
    )
    .await?
    .service);
    let snapshot_path = tmp.path().join("state").join(SNAPSHOT);
    let before = fs::read(&snapshot_path)?;

    // Exceeds MAX_NETMAP_JWS_LEN (120 KiB) while fitting inside the 128 KiB route body cap.
    let oversize_payload = format!("{}{}", map(7), " ".repeat(90 * 1024));
    let oversize_token = netmap_fixture::sign(oversize_payload.as_bytes());
    assert!(oversize_token.len() > MAX_NETMAP_JWS_LEN);
    assert!(oversize_token.len() + 32 < 128 * 1024);
    assert_eq!(
        update(&router, &oversize_token).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(fs::read(&snapshot_path)?, before);
    assert!(seen.lock().is_empty());

    // Realistic 16-entry map exceeding cardea-core's 24 KiB MAX_JWS_LEN.
    let entries: Vec<Value> = (0..16)
        .map(|i| {
            json!({
                "identity": {
                    "node_id": format!("node-{i:02}"),
                    "role": "machine",
                    "pubkey_p256_spki": vec![0x30u8; 91],
                    "generation": 1
                },
                "owner_assertion": {
                    "authenticator_data": vec![0x05u8; 37],
                    "client_data_json": vec![b'a'; 180],
                    "signature_der": vec![0x30u8; 72]
                },
                "hints": {
                    "lan_ips": ["192.168.1.10"],
                    "tailnet_ip": "100.64.0.1",
                    "edge_hostname": format!("node-{i:02}.stormbird.xyz"),
                    "sealing_pubkey_hint": vec![0x11u8; 32],
                    "issued_at_ms": 1_700_000_000_000i64
                },
                "hints_signature": vec![0x22u8; 64]
            })
        })
        .collect();
    let large_map = json!({
        "seq": 9,
        "not_after_ms": 2,
        "entries": entries,
        "revocations": [{"node_id": "revoked-peer", "revoked_generation": 4}]
    });
    let large_token = netmap_fixture::sign(&serde_json::to_vec(&large_map)?);
    assert!(large_token.len() > MAX_JWS_LEN);
    assert!(large_token.len() <= MAX_NETMAP_JWS_LEN);
    assert_eq!(update(&router, &large_token).await, StatusCode::OK);
    assert_eq!(&*seen.lock(), &["revoked-peer"]);
    let snapshot: Snapshot = serde_json::from_slice(&fs::read(&snapshot_path)?)?;
    assert_eq!(snapshot.floors.highest_seq, 9);
    assert_eq!(snapshot.floors.revoked_generations["revoked-peer"], 4);
    Ok(())
}

#[tokio::test]
async fn rotation_accepts_both_pins() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut cfg = config(tmp.path());
    let second = second_key();
    cfg["netmap_verifier_keys"] = json!([
        netmap_fixture::pin(),
        URL_SAFE_NO_PAD.encode(second.public_key())
    ]);
    let router = app(
        open_from_config_json(&serde_json::to_vec(&cfg)?, Arc::new(|_| Ok(())))
            .await?
            .service,
    );
    assert_eq!(update(&router, &signed(7)).await, StatusCode::OK);
    let next = sign_jws(
        &second,
        NETMAP_JWS_TYP,
        &serde_json::to_vec(&map(8))?,
        &[0; 32],
    );
    assert_eq!(update(&router, &next).await, StatusCode::OK);
    let snapshot: Snapshot =
        serde_json::from_slice(&fs::read(tmp.path().join("state").join(SNAPSHOT))?)?;
    assert_eq!(snapshot.floors.highest_seq, 8);
    Ok(())
}

#[tokio::test]
async fn pinned_update_fences_synchronously_and_restores_monotonic_floors() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config");
    fs::write(&path, config(tmp.path()).to_string()).unwrap();
    let state = tmp.path().join("state");
    let snapshot = state.join(SNAPSHOT);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    let file = snapshot.clone();
    let router = app(open_from_config_json(
        &fs::read(&path).unwrap(),
        Arc::new(move |ids| {
            let saved: Snapshot = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(saved.floors.revoked_generations["peer"], 3);
            assert!(saved.fenced_generations.is_empty());
            record.lock().extend_from_slice(ids);
            Ok(())
        }),
    )
    .await
    .unwrap()
    .service);
    let before = fs::read(&snapshot).unwrap();
    for token in rejected_tokens() {
        assert_eq!(update(&router, &token).await, StatusCode::FORBIDDEN);
    }
    let mut extra = map(7);
    extra["extra"] = json!(true);
    for payload in [format!("\u{feff}{}", map(7)), extra.to_string()] {
        assert_eq!(
            update(&router, &netmap_fixture::sign(payload.as_bytes())).await,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(fs::read(&snapshot).unwrap(), before);
    assert!(seen.lock().is_empty());
    assert_eq!(update(&router, &signed(7)).await, StatusCode::OK);
    assert_eq!(&*seen.lock(), &["peer"]);
    drop(router);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            snapshot.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let opened = open_from_config_json(
        &fs::read(&path).unwrap(),
        Arc::new(|_| panic!("already fenced")),
    )
    .await
    .unwrap();
    opened.reconcile_pending().await.unwrap();
    let reopened = app(opened.service);
    let response = reopened
        .oneshot(Request::get("/v1/home/status").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let status: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(status["netmap_generation"], 7);
    assert_eq!(status["revoked_floors"]["peer"], 3);
    let mut store = FileNetmapFloorStore::open(&state, "home").unwrap();
    assert_eq!(store.current.fenced_generations["peer"], 3);
    let original = fs::read(&snapshot).unwrap();
    let mut lower = store.current.floors.clone();
    lower.highest_seq = 6;
    assert!(store.persist_floors(&lower).is_err());
    lower.highest_seq = 8;
    lower.revoked_generations.insert("peer".into(), 2);
    assert!(store.persist_floors(&lower).is_err());
    lower.revoked_generations.clear();
    assert!(store.persist_floors(&lower).is_err());
    assert_eq!(fs::read(snapshot).unwrap(), original);
}

#[test]
fn interrupted_first_initialization_recovers_only_lease_and_regular_temps() {
    for stale in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join(LOCK), []).unwrap();
        let temp = dir.join(".netmap-stale.tmp");
        if stale {
            fs::write(&temp, b"partial").unwrap();
        }
        let store = FileNetmapFloorStore::open(dir, "home").unwrap();
        assert_eq!(store.current.floors, NetmapFloorState::default());
        assert!(dir.join(SNAPSHOT).is_file());
        assert!(!temp.exists());
    }
    let tmp = tempfile::tempdir().unwrap();
    let temp = tmp.path().join(".netmap-stale.tmp");
    fs::write(&temp, []).unwrap();
    fs::create_dir(tmp.path().join("cas")).unwrap();
    assert!(FileNetmapFloorStore::open(tmp.path(), "home").is_err());
    assert!(temp.exists());
}

#[cfg(unix)]
#[test]
fn floor_store_refuses_symlinks() {
    use std::os::unix::fs::symlink;
    for name in [LOCK, SNAPSHOT, ".netmap-stale.tmp", file_origin::WITNESS] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        fs::create_dir(&dir).unwrap();
        let file = tmp.path().join("target");
        fs::write(&file, []).unwrap();
        symlink(&file, dir.join(name)).unwrap();
        assert!(FileNetmapFloorStore::open(&dir, "home").is_err());
        assert!(dir.join(name).is_symlink());
    }
}

#[cfg(unix)]
#[test]
fn trusted_config_checks_path_owner_permissions_and_size() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config");
    fs::write(&path, b"config").unwrap();
    let uid = path.metadata().unwrap().uid();
    let owner = Some(uid);
    for mode in [0o600, 0o644] {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(read_trusted_config(&path, owner).unwrap(), b"config");
    }
    assert!(read_trusted_config(&path, Some(if uid == 0 { 1 } else { 0 })).is_err());
    let link = tmp.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(read_trusted_config(&link, None).is_err());
    assert!(read_trusted_config(Path::new("config"), None).is_err());
    fs::create_dir(tmp.path().join("child")).unwrap();
    assert!(read_trusted_config(&tmp.path().join("child/../config"), None).is_err());
    assert!(read_trusted_config(tmp.path(), None).is_err());
    for mode in [0o664, 0o646] {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        assert!(read_trusted_config(&path, None).is_err());
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&path, vec![0; MAX_CONFIG as usize + 1]).unwrap();
    assert!(read_trusted_config(&path, None).is_err());
}

#[tokio::test]
async fn failed_fence_is_retried_before_acknowledging_a_signed_replay() {
    let tmp = tempfile::tempdir().unwrap();
    let attempts = Arc::new(Mutex::new(0));
    let counter = attempts.clone();
    let opened = open_from_config_json(
        &serde_json::to_vec(&config(tmp.path())).unwrap(),
        Arc::new(move |ids| {
            assert_eq!(ids, ["peer"]);
            let mut count = counter.lock();
            *count += 1;
            ensure!(*count > 1, "interrupted fence");
            Ok(())
        }),
    )
    .await
    .unwrap();
    let router = app(opened.service);
    assert_eq!(
        update(&router, &signed(7)).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(update(&router, &signed(7)).await, StatusCode::OK);
    assert_eq!(update(&router, &signed(7)).await, StatusCode::OK);
    assert_eq!(*attempts.lock(), 2);
}

#[test]
fn fence_acknowledgments_are_monotonic_bounded_and_atomic() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = FileNetmapFloorStore::open(tmp.path(), "home").unwrap();
    let mut floors = store.current.floors.clone();
    floors.revoked_generations.insert("peer".into(), 3);
    floors.revoked_generations.insert("other".into(), 2);
    store.persist_floors(&floors).unwrap();
    let targets = vec![("other".into(), 2), ("peer".into(), 3)];
    assert_eq!(store.unfenced_targets(), targets);
    for invalid in [("peer", 0), ("peer", 4), ("unknown", 1)] {
        assert!(
            store
                .mark_fenced(&[("other".into(), 1), (invalid.0.into(), invalid.1)])
                .is_err()
        );
        assert!(store.current.fenced_generations.is_empty());
    }
    let path = tmp.path().join(SNAPSHOT);
    fs::rename(&path, tmp.path().join("original")).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(store.mark_fenced(&targets).is_err());
    assert_eq!(store.unfenced_targets(), targets);
    fs::remove_dir(&path).unwrap();
    fs::rename(tmp.path().join("original"), &path).unwrap();
    store.mark_fenced(&targets).unwrap();
    assert!(store.mark_fenced(&[("peer".into(), 2)]).is_err());
    drop(store);
    let mut reopened = FileNetmapFloorStore::open(tmp.path(), "home").unwrap();
    assert!(reopened.unfenced_targets().is_empty());
    floors.revoked_generations.insert("peer".into(), 5);
    reopened.persist_floors(&floors).unwrap();
    assert_eq!(reopened.unfenced_targets(), [("peer".into(), 5)]);
}

#[test]
fn rejects_tampered_fence_even_with_recomputed_checksum() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = FileNetmapFloorStore::open(tmp.path(), "home").unwrap();
    let mut floors = store.current.floors.clone();
    floors.revoked_generations.insert("peer".into(), 3);
    store.persist_floors(&floors).unwrap();
    let mut saved = store.current.clone();
    drop(store);
    let path = tmp.path().join(SNAPSHOT);
    saved.fenced_generations.insert("peer".into(), 2);
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    assert!(FileNetmapFloorStore::open(tmp.path(), "home").is_err());
    for (id, generation) in [("peer", 4), ("peer", 0), ("unknown", 1)] {
        saved.fenced_generations = BTreeMap::from([(id.into(), generation)]);
        saved.checksum = saved.checksum().unwrap();
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(FileNetmapFloorStore::open(tmp.path(), "home").is_err());
    }
}

#[tokio::test]
async fn startup_shares_writer_and_shuts_down_without_a_pack() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let bytes = serde_json::to_vec(&config(tmp.path()))?;
    let opened = open_from_config_json(&bytes, Arc::new(|_| Ok(()))).await?;
    opened.reconcile_pending().await?;
    let router = app(opened.service.clone());
    let response = router
        .oneshot(Request::get("/v1/home/diagnostics").body(Body::empty())?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
    let live = opened.runtime()?.diagnostics()?;
    assert_eq!(
        body,
        json!({"home_id":"home","active_generation":null,"lkg_generation":null,
        "in_flight":0,"draining":false,"epoch":live.epoch,"wal_frames":live.wal_frames,"unsettled_effects":0,
        "pending_deliveries":0,"parked_deliveries":0,
        "components":[{"component_id":"default","active_generation":null,"lkg_generation":null,"draining":false}]})
    );
    opened.shutdown().await
}

fn epoch_of(opened: &OpenedHomeAdmission) -> Result<i64> {
    Ok(opened.runtime()?.diagnostics()?.epoch)
}

#[tokio::test]
async fn a_restored_ledger_is_recovered_past_every_epoch_the_home_issued() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let ledger = state.join("home.sqlite3");
    let bytes = serde_json::to_vec(&config(tmp.path()))?;
    // Boxed: a debug build keeps every awaited startup on the test's stack.
    let start = || Box::pin(open_from_config_json(&bytes, Arc::new(|_| Ok(()))));
    let marked = tmp.path().join("marked");
    let raw = tmp.path().join("raw");

    let opened = start().await?;
    assert_eq!(epoch_of(&opened)?, 1);
    let mut backup = opened.runtime()?.backup()?;
    backup.vacuum_into(&marked)?;
    drop(backup);
    drop(opened);
    // The same ledger without the mark, as a plain file copy would leave it.
    let mut copy = fs::read(&marked)?;
    copy[68..72].fill(0); // application_id in SQLite's file header
    fs::write(&raw, copy)?;

    let restore = |from: &Path| -> Result<()> {
        for suffix in ["-wal", "-shm"] {
            let _ = fs::remove_file(state.join(format!("home.sqlite3{suffix}")));
        }
        fs::copy(from, &ledger)?;
        Ok(())
    };
    // A snapshot from the epoch still running is recognized by its mark.
    restore(&marked)?;
    assert_eq!(epoch_of(&start().await?)?, 2);
    assert_eq!(epoch_of(&start().await?)?, 3);
    // An older ledger is recognized by its epoch alone.
    restore(&raw)?;
    assert_eq!(epoch_of(&start().await?)?, 4);
    // Recovery consumed the mark, so the next start is an ordinary one.
    assert_eq!(epoch_of(&start().await?)?, 5);

    // Without the record nothing says how far the original Home got.
    let record = state.join("home-epoch.json");
    let saved = fs::read(&record)?;
    fs::remove_file(&record)?;
    restore(&marked)?;
    assert!(start().await.is_err());
    // A foreign or damaged record is refused, and so is a missing ledger.
    for bad in [
        "{}",
        "",
        &String::from_utf8(saved.clone())?.replace("\"home\"", "\"other\""),
    ] {
        fs::write(&record, bad)?;
        assert!(start().await.is_err(), "{bad}");
    }
    fs::write(&record, saved)?;
    fs::remove_file(&ledger)?;
    assert!(start().await.is_err());
    assert!(!ledger.exists());
    Ok(())
}

/// Records only: whatever it finds, the Home opens as it did before.
#[tokio::test]
async fn the_diagnostics_show_a_restored_ledger() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let bytes = serde_json::to_vec(&config(tmp.path()))?;
    let start = async || -> Result<(OpenedHomeAdmission, Value)> {
        let origins = Arc::new(Origins::default());
        origins.locate(state.clone());
        let opened = Box::pin(open_config(
            &bytes,
            Arc::new(|_| Ok(())),
            None,
            None,
            cardea_auth(None),
            Some(origins.clone()),
        ))
        .await?;
        opened.service.show_origins(origins).await;
        let response = app(opened.service.clone())
            .oneshot(Request::get("/v1/home/diagnostics").body(Body::empty())?)
            .await?;
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        let files = serde_json::from_slice::<Value>(&body)?["files"].clone();
        Ok((opened, files))
    };
    let (opened, files) = start().await?;
    assert_eq!(files["ledger"]["status"], "introduced");
    assert_eq!(files["main"], json!({"status": "unobserved"}));
    let mut backup = opened.runtime()?.backup()?;
    backup.vacuum_into(&tmp.path().join("copy"))?;
    drop(backup);
    drop(opened);
    let (opened, files) = start().await?;
    assert_eq!(files["ledger"]["status"], "continued");
    drop(opened);
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(state.join(format!("home.sqlite3{suffix}")));
    }
    fs::copy(tmp.path().join("copy"), state.join("home.sqlite3"))?;
    let (opened, files) = start().await?;
    assert_eq!(files["ledger"]["status"], "restored");
    assert_eq!(files["ledger"]["last_restore"]["cause"], "snapshot");
    drop(opened);
    let (_, files) = start().await?;
    assert_eq!(files["ledger"]["status"], "continued");
    assert_eq!(files["ledger"]["last_restore"]["cause"], "snapshot");
    Ok(())
}

/// A Controller start in its order: the main Store is observed and migrated,
/// then the Home opens.
struct NewHome {
    tmp: tempfile::TempDir,
    config: Vec<u8>,
}

impl NewHome {
    fn new() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        fs::create_dir(tmp.path().join("state"))?;
        let config = serde_json::to_vec(&config(tmp.path()))?;
        Ok(Self { tmp, config })
    }

    fn state(&self) -> PathBuf {
        self.tmp.path().join("state")
    }

    /// Up to the point where the Home opens.
    async fn observe(&self) -> Result<Store> {
        let main = self.tmp.path().join("main.sqlite3");
        let url = format!("sqlite://{}", main.display());
        let store = Store::connect(&url, self.tmp.path().join("artifacts")).await?;
        store.observe_origin(self.state()).await?;
        store.migrate().await?;
        Ok(store)
    }

    async fn start(&self) -> Result<OpenedHomeAdmission> {
        let store = Box::pin(self.observe()).await?;
        Box::pin(open_config(
            &self.config,
            Arc::new(|_| Ok(())),
            None,
            None,
            cardea_auth(None),
            Some(store.origins().clone()),
        ))
        .await
    }

    async fn refused(&self, case: &str) {
        let error = self.start().await.err().expect(case);
        assert!(
            format!("{error:#}").contains("missing Home floors"),
            "{case}: {error:#}"
        );
        assert!(!self.state().join(SNAPSHOT).exists(), "{case}");
    }
}

#[tokio::test]
async fn a_new_home_starts_in_an_empty_directory() -> Result<()> {
    let home = NewHome::new()?;
    assert_eq!(fs::read_dir(home.state())?.count(), 0);
    for epoch in 1..=2 {
        let opened = home.start().await?;
        assert_eq!(epoch_of(&opened)?, epoch);
        opened.shutdown().await?;
    }
    // Starts that ended before the Home opened, one while writing the witness.
    let home = NewHome::new()?;
    let partial = home.state().join(".file-witness-stale.tmp");
    drop(home.observe().await?);
    drop(home.observe().await?);
    fs::write(&partial, b"partial")?;
    assert_eq!(epoch_of(&home.start().await?)?, 1);
    assert!(!partial.exists());
    Ok(())
}

#[tokio::test]
async fn a_home_that_lost_its_floors_is_refused_whatever_else_it_lost() -> Result<()> {
    let state = [
        SNAPSHOT,
        "home.sqlite3",
        "home-epoch.json",
        file_origin::WITNESS,
    ];
    // Bit by bit which of the other files are lost with the floors.
    for lost in 0..8 {
        let home = NewHome::new()?;
        home.start().await?.shutdown().await?;
        fs::remove_file(home.state().join(SNAPSHOT))?;
        for (bit, name) in state[1..].iter().enumerate() {
            if lost & (1 << bit) != 0 {
                fs::remove_file(home.state().join(name))?;
            }
        }
        home.refused(&format!("lost {lost:03b}")).await;
        home.refused(&format!("lost {lost:03b}, again")).await;
    }
    // Nothing is left: the main Store knows that it had a Home.
    let home = NewHome::new()?;
    home.start().await?.shutdown().await?;
    fs::remove_dir_all(home.state())?;
    fs::create_dir(home.state())?;
    home.refused("emptied").await;
    home.refused("emptied, again").await;
    // The witness alone, which still knows the ledger.
    let home = NewHome::new()?;
    home.start().await?.shutdown().await?;
    let witness = fs::read(home.state().join(file_origin::WITNESS))?;
    fs::remove_dir_all(home.state())?;
    fs::create_dir(home.state())?;
    fs::write(home.state().join(file_origin::WITNESS), witness)?;
    home.refused("only the witness").await;
    // One that cannot be read says nothing about a Home.
    let home = NewHome::new()?;
    fs::write(home.state().join(file_origin::WITNESS), b"{")?;
    home.refused("damaged witness").await;
    Ok(())
}

#[tokio::test]
async fn maintenance_checkpoints_the_serving_ledger_until_shutdown() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let bytes = serde_json::to_vec(&config(tmp.path()))?;
    let opened = open_from_config_json(&bytes, Arc::new(|_| Ok(()))).await?;
    let ledger = tmp.path().join("state/home.sqlite3");
    let before = fs::metadata(&ledger)?.len();
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let task = opened
        .service
        .start_maintenance(std::time::Duration::from_secs(300), shutdown)
        .await?
        .context("no ledger to maintain")?;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while fs::metadata(&ledger).unwrap().len() <= before {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    stop.send(true)?;
    task.await?;
    opened.shutdown().await
}

#[cfg(target_os = "linux")]
#[path = "pack_deploy_tests.rs"]
pub(crate) mod pack_deploy_tests;

#[cfg(target_os = "linux")]
fn pack_config(dir: &Path) -> Value {
    let workerd = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("workerd"))
        .find(|path| path.is_file())
        .expect("pinned workerd");
    let mut cfg = config(dir);
    cfg["pack_runtime"] = json!({"workerd_binary":workerd, "component_id":"test",
        "max_memory_mb":128, "policy_revision":"policy-1"});
    cfg
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn rejects_invalid_pack_runtime_before_opening_state() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let binary = dir.join("binary");
    fs::write(&binary, "")?;
    let writable = dir.join("writable");
    fs::write(&writable, "")?;
    fs::set_permissions(&writable, fs::Permissions::from_mode(0o775))?;
    for (field, value) in [
        ("unknown", json!(true)),
        ("workerd_binary", json!("workerd")),
        ("workerd_binary", json!(dir.join("../workerd"))),
        ("workerd_binary", json!(dir.join("missing"))),
        ("workerd_binary", json!(dir)),
        ("workerd_binary", json!(binary)),
        ("workerd_binary", json!(writable)),
        ("component_id", json!("")),
        ("component_id", json!(".")),
        ("component_id", json!("..")),
        ("component_id", json!("a/b")),
        ("component_id", json!("é")),
        ("max_memory_mb", json!(0)),
        ("max_memory_mb", json!(3585)),
        ("policy_revision", json!("")),
        ("policy_revision", json!(" p")),
        ("policy_revision", json!("p ")),
        ("policy_revision", json!("p\n1")),
        ("first_party_digests", json!(["f".repeat(63)])),
        ("first_party_digests", json!(["A".repeat(64)])),
        ("first_party_digests", json!(["g".repeat(64)])),
        (
            "first_party_digests",
            json!(["f".repeat(64), "f".repeat(64)]),
        ),
    ] {
        let mut cfg = pack_config(dir);
        cfg["pack_runtime"][field] = value;
        let result = open_from_config_json_with_deploy::<CardeaV4DeployConsumeClient>(
            cfg.to_string().as_bytes(),
            Arc::new(|_| Ok(())),
            |_| panic!("invalid {field} reached auth"),
        )
        .await;
        assert!(result.is_err(), "{field}");
        assert!(!dir.join("state").exists());
    }
    let bytes = serde_json::to_vec(&pack_config(dir))?;
    assert!(
        open_from_config_json(&bytes, Arc::new(|_| Ok(())))
            .await
            .is_err()
    );
    for wrong_revision in [true, false] {
        assert!(
            open_from_config_json_with_deploy(&bytes, Arc::new(|_| Ok(())), |_| {
                let mut profile = matrix_server_auth::deploy_approval::fixtures::profile();
                if wrong_revision {
                    profile.policy_revision.push('2');
                } else {
                    profile.account_epoch = 0;
                }
                Ok((profile, pack_deploy_tests::Offline))
            })
            .await
            .is_err()
        );
    }
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    let mut cfg = pack_config(dir);
    cfg["pack_runtime"]["workerd_binary"] = json!(binary);
    assert!(
        open_from_config_json_with_deploy(
            cfg.to_string().as_bytes(),
            Arc::new(|_| Ok(())),
            |_| Ok((
                matrix_server_auth::deploy_approval::fixtures::profile(),
                pack_deploy_tests::Offline
            ))
        )
        .await
        .is_err()
    );
    assert!(!dir.join("state").exists());
    Ok(())
}

#[cfg(target_os = "linux")]
use matrix_codeact_runtime::bluegreen_pool::SystemWorkerdSpawner;

#[cfg(target_os = "linux")]
pub(super) struct LiveWorker {
    pub(super) pool: Arc<crate::deploy_activator::DeployPool<Arc<SystemWorkerdSpawner>>>,
    pub(super) spawner: Arc<SystemWorkerdSpawner>,
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn invalid_home_pins_never_execute_workerd() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir()?;
    let binary = tmp.path().join("workerd");
    let marker = tmp.path().join("probed");
    fs::write(&binary, "#!/bin/sh\n: > \"${0%/*}/probed\"\nexit 1\n")?;
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    let mut cfg = pack_config(tmp.path());
    cfg["pack_runtime"]["workerd_binary"] = json!(binary);
    cfg["owner_keys"] = json!([]);
    let bytes = serde_json::to_vec(&cfg)?;
    let mut attempted_auth = false;
    let result = open_from_config_json_with_deploy(&bytes, Arc::new(|_| Ok(())), |_| {
        attempted_auth = true;
        Ok((
            matrix_server_auth::deploy_approval::fixtures::profile(),
            pack_deploy_tests::Offline,
        ))
    })
    .await;
    assert!(result.is_err());
    assert!(!attempted_auth);
    assert!(!marker.exists());
    assert!(!tmp.path().join("state").exists());
    Ok(())
}

#[tokio::test]
async fn the_stop_waits_for_effects_but_not_without_a_bound() -> Result<()> {
    use std::time::{Duration, Instant};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("config");
    fs::write(&path, serde_json::to_vec(&config(tmp.path()))?)?;
    let service = open(&path).await?;
    let (ended, end) = tokio::sync::oneshot::channel();
    let (_signal, stopping) = tokio::sync::watch::channel(true);
    let late = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _ = ended.send(());
    });
    *service.effects.lock() = Some((late, stopping.clone()));
    service.shutdown().await?;
    end.await?;
    // One that ignores the signal is given up.
    *service.effects.lock() = Some((tokio::spawn(std::future::pending()), stopping));
    let began = Instant::now();
    service.shutdown().await?;
    let bound = crate::actor_runtime::STOP_WAIT + Duration::from_secs(3);
    assert!(began.elapsed() < bound, "{:?}", began.elapsed());
    Ok(())
}

/// systemd kills the Controller 30 seconds after it asked it to stop
/// (`TimeoutStopSec`). One prompt of a session actor hangs, and the Hub's
/// dispatcher needs all the time after which it is reported as late.
#[tokio::test]
async fn a_late_lane_and_a_late_dispatcher_leave_half_the_time_to_stop() -> Result<()> {
    use crate::server::stop_deadline::{SERVING, TASKS};
    use std::time::{Duration, Instant};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("config");
    fs::write(&path, serde_json::to_vec(&config(tmp.path()))?)?;
    let service = open(&path).await?;
    let fixture = crate::server::peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (signal, stopping, stop) = crate::server::stop_deadline::channel();
    signal.send_replace(true);
    *service.effects.lock() = Some((tokio::spawn(std::future::pending()), stopping));
    let idle = || tokio::spawn(std::future::pending::<()>());
    // In the order of `serve`.
    let began = Instant::now();
    let served = stop.within(SERVING, "serving", service.shutdown()).await;
    served.context("the lane kept its own bound")??;
    let tasks = crate::server::startup_tasks::ControllerTasks {
        hub: state.hub.clone(),
        scheduler_task: idle(),
        automations_task: idle(),
        reset_task: idle(),
        runtime_reconciliation_task: idle(),
        web_push_task: idle(),
        dispatcher_task: tokio::spawn(tokio::time::sleep(Duration::from_millis(5_500))),
        machine_presence_task: Some(idle()),
        telemetry_shutdown: state.observability.clone(),
    };
    tasks.shutdown(&stop).await;
    let took = began.elapsed();
    // Both were late, and the shared deadline cut the dispatcher.
    assert!(
        took > TASKS - Duration::from_millis(100),
        "nothing was late: {took:?}"
    );
    assert!(took < Duration::from_secs(15), "{took:?}");
    Ok(())
}
