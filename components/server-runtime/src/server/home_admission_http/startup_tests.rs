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
    open_from_config_file(path, Arc::new(|_| {})).await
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
    let router = app(open_from_config_file(
        &path,
        Arc::new(move |ids| {
            let saved: Snapshot = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(saved.floors.revoked_generations["peer"], 3);
            record.lock().extend_from_slice(ids);
        }),
    )
    .await
    .unwrap());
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
    let reopened = app(open(&path).await.unwrap());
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
