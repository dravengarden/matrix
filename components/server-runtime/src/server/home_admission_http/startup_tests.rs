use super::super::{VerifiedHomeAdmissionOrigin, routes};
use super::*;
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use tower::ServiceExt;

const OWNER: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEYMV9VFi39S4cMH4XRVUja1BSVlK3Mbzk8ZDfRkLeLMECyUBdXRVhXRpCu9oKkQY05oA99a4VuwUtGA8M244fVg";
const PIN: &str = "gDk4pmeNCooKFIcBfZXFcfqzeln__JvjKaln8QjJM9I";
// OpenSSL Ed25519 signatures of the compact typed map, from distinct keys.
const SIGNED: &str =
    "585VBtcchRY25dM6OlxlMxLxfj9qsgkGtYK5XnWW3-_V7FEqyQ-ZilUut69tmGkKtpMLXveqwWBujmmRRiPICQ";
const WRONG: &str =
    "NXlFfI2nm1RxaoPxlYd7obetFXAN8aq6PnGXzx_kKDkfO_uBy28s-qtkR_EF5dgYC9iMfjOY8THSvqJOt-sbAQ";

fn config(dir: &Path) -> Value {
    json!({"schema": CONFIG_SCHEMA, "home_id":"home", "state_dir":dir.join("state"),
        "daily_budget_cap_minor":10, "owner_keys":[OWNER], "netmap_verifier_keys":[PIN]})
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
    for (field, value) in [
        ("unknown", json!(true)),
        ("schema", json!("v0")),
        ("home_id", json!(" ")),
        ("state_dir", json!("relative")),
        ("daily_budget_cap_minor", json!(0)),
        ("owner_keys", json!([])),
        ("owner_keys", json!([OWNER, OWNER, OWNER])),
        ("owner_keys", json!([OWNER, OWNER])),
        ("owner_keys", json!(["!!!!"])),
        ("owner_keys", json!([PIN])),
        ("netmap_verifier_keys", json!([])),
        ("netmap_verifier_keys", json!([PIN, PIN, PIN])),
        ("netmap_verifier_keys", json!([PIN, PIN])),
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

async fn update(app: &Router, signature: &str, seq: u64) -> StatusCode {
    let body = json!({"netmap":{"seq":seq,"not_after_ms":1,"entries":[],
        "revocations":[{"node_id":"peer","revoked_generation":3}]},
        "signature":URL_SAFE_NO_PAD.decode(signature).unwrap()});
    app.clone()
        .oneshot(
            Request::post("/v1/home/netmap/revocations")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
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
    for (signature, seq) in [(WRONG, 7), (SIGNED, 8), ("AA", 7)] {
        assert_eq!(update(&router, signature, seq).await, StatusCode::FORBIDDEN);
    }
    assert_eq!(fs::read(&snapshot).unwrap(), before);
    assert!(seen.lock().is_empty());
    assert_eq!(update(&router, SIGNED, 7).await, StatusCode::OK);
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
    for name in [LOCK, SNAPSHOT, ".netmap-stale.tmp"] {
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
        update(&router, SIGNED, 7).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(update(&router, SIGNED, 7).await, StatusCode::OK);
    assert_eq!(update(&router, SIGNED, 7).await, StatusCode::OK);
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
        "in_flight":0,"draining":false,"epoch":live.epoch,"wal_frames":live.wal_frames,"unsettled_effects":0})
    );
    opened.shutdown().await
}

#[cfg(target_os = "linux")]
#[path = "pack_deploy_tests.rs"]
mod pack_deploy_tests;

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
