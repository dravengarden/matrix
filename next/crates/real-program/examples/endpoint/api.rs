//! Guest fixtures adapted from service/tests/joined.rs and join/account.rs
//! at 0306707ed657b458a35b39188fa711c6d4807eb7.
use actor_contract::EffectClass;
use anyhow::Result;
use pack_host::{Catalog, Directory, Limits, Runtime, Sample};
use serde_json::{Value, json};
use service::{
    generated::*,
    http::{Caller, router},
    join::Joined,
};
use std::{fs, path::Path, sync::Arc};
pub(super) async fn catalog() -> Result<Arc<Catalog>> {
    catalog_for("fixture").await
}
async fn catalog_for(provider_id: &str) -> Result<Arc<Catalog>> {
    let catalog = Arc::new(Catalog::default());
    let directory = Directory::read(Path::new("/etc/session-fixture"))?;
    let hash = directory.digest().to_owned();
    let mut lines = include_str!("../../../service/tests/join/replay.jsonl").lines();
    let sample = Sample {
        input: lines.next().unwrap().as_bytes().to_vec(),
        answer: lines.next().unwrap().as_bytes().to_vec(),
    };
    let grants = [
        "start_worker",
        "write_prompt",
        "stop",
        "answer_permission",
        "notify",
    ]
    .into_iter()
    .map(|k| {
        (
            k.into(),
            if matches!(k, "start_worker" | "write_prompt") {
                EffectClass::Lookup
            } else {
                EffectClass::NeverRepeat
            },
        )
    })
    .collect();
    catalog
        .install(
            directory,
            &hash,
            None,
            Runtime::pinned().await?.with_rights(grants),
            Limits::default(),
            &[sample],
        )
        .await?;
    let tmp = tempfile::tempdir()?;
    fs::write(tmp.path().join("manifest.json"),json!({"id":provider_id,"version":"1","actors":[],"requested_rights":[],"settings_schema":"{}","machine_program":"fake","contract_version":"1"}).to_string())?;
    let provider = Directory::read(tmp.path())?;
    let hash = provider.digest().to_owned();
    catalog
        .install(
            provider,
            &hash,
            None,
            Runtime::pinned().await?,
            Limits::default(),
            &[],
        )
        .await?;
    Ok(catalog)
}

pub(super) async fn call(service: &Joined, body: Value) -> Result<Value> {
    use tower::ServiceExt;
    let request: Request = serde_json::from_value(body.clone())?;
    let app = router(service.clone()).layer(axum::Extension(Caller::Person {
        subject: "reader".into(),
    }));
    let http = axum::http::Request::post(service::PATH)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))?;
    let response = app.oneshot(http).await?;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), service::MAX_RESPONSE).await?;
    let result: Response = serde_json::from_slice(&bytes)?;
    assert!(status.is_success(), "{result:?}");
    assert!(result.matches_request(&request), "{result:?}");
    Ok(serde_json::to_value(result)?)
}
