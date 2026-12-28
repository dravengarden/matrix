use super::*;
use pack_host::{Cause, Priority, Snapshot, TurnHost};
use std::{sync::mpsc, time::Duration};
use tokio::sync::oneshot;

struct Occupied(Option<oneshot::Sender<()>>, mpsc::Receiver<()>);

impl a::Ledger for Occupied {
    type Error = anyhow::Error;
    fn commit(&mut self, _: a::Turn) -> Result<a::Commit> {
        unreachable!()
    }
}

impl TurnHost for Occupied {
    fn prepare(&mut self, _: &str, _: &str) -> Result<Option<Snapshot>> {
        self.0.take().unwrap().send(()).unwrap();
        self.1.recv_timeout(Duration::from_secs(30))?;
        Ok(None)
    }
    fn set_aside(&mut self, _: &Snapshot, _: Cause, _: &str, _: Option<&[u8]>) -> Result<()> {
        unreachable!()
    }
}

pub(super) async fn replace(catalog: &Catalog, path: &Path) -> Result<()> {
    let directory = Directory::read(path)?;
    let digest = directory.digest().to_owned();
    let old = catalog.pin("session")?;
    let grants = [
        "start_worker",
        "write_prompt",
        "stop",
        "answer_permission",
        "notify",
    ]
    .into_iter()
    .map(|name| {
        let class = match name {
            "start_worker" | "write_prompt" => EffectClass::Lookup,
            _ => EffectClass::NeverRepeat,
        };
        (name.into(), class)
    })
    .collect();
    let mut lines = include_str!("replay.jsonl").lines();
    let sample = Sample {
        input: lines.next().unwrap().as_bytes().to_vec(),
        answer: lines.next().unwrap().as_bytes().to_vec(),
    };
    catalog
        .install(
            directory,
            &digest,
            Some(old.digest()),
            Runtime::pinned().await?.with_rights(grants),
            Limits::default(),
            &[sample],
        )
        .await?;
    assert_eq!(catalog.pin("session")?.digest(), digest);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack via test-join.sh"]
async fn waiting_input_uses_the_version_selected_inside_the_lane() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
    Joined::install_events(&db)?;
    let plugins = catalog().await?;
    let service = fixture_service(db, plugins.clone(), "fixture".into());
    let original = std::path::PathBuf::from(std::env::var("SESSION_FIXTURE")?);
    let candidate = root.path().join("candidate");
    fs::create_dir(&candidate)?;
    for entry in fs::read_dir(&original)? {
        let entry = entry?;
        fs::write(candidate.join(entry.file_name()), fs::read(entry.path())?)?;
    }
    let script = candidate.join("index.js");
    let mut source = fs::read(&script)?;
    source.extend_from_slice(b"\n// compatible replacement\n");
    fs::write(&script, &source)?;
    let (enter, entered) = oneshot::channel();
    let (finish, wait) = mpsc::channel();
    let first = plugins.clone();
    let held = tokio::spawn(async move {
        first
            .run(
                "session",
                "session",
                "session:n-a",
                Priority::Foreground,
                Occupied(Some(enter), wait),
            )
            .await
    });
    entered.await?;
    let create = json!({"tag":"create","provider":"fixture","session":"n-a","operation":"one","first":"queued"});
    let mut pending = Box::pin(call(&service, create.clone()));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut pending)
            .await
            .is_err()
    );
    replace(&plugins, &candidate).await?;
    finish.send(())?;
    held.await??;
    pending.await?;
    let current = plugins.pin("session")?;
    fs::write(script, "export function turn(){return null}")?;
    assert!(replace(&plugins, &candidate).await.is_err());
    assert_eq!(plugins.pin("session")?.digest(), current.digest());
    replace(&plugins, &original).await?;
    call(&service, create).await?;
    let page = history(&service).await?;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["text"], "queued");
    Ok(())
}
