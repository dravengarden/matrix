use actor_contract::EffectClass;
use anyhow::Result;
use pack_host::{Catalog, Directory, Limits, Runtime, Sample};
use serde_json::json;
use std::{fs, path::Path, sync::Arc};

pub(super) async fn catalog_for(provider_id: &str) -> Result<Arc<Catalog>> {
    crate::awaited::chosen();
    let catalog = Arc::new(Catalog::default());
    let directory = Directory::read(Path::new(&std::env::var("SESSION_FIXTURE")?))?;
    let hash = directory.digest().to_owned();
    let mut lines = include_str!("replay.jsonl").lines();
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
