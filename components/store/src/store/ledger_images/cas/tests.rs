use super::*;
use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
use crate::ledger_format::IMAGES;
use base64::Engine as _;
use std::process::Command;

fn ledger(root: &Path) -> Result<Ledger> {
    Ok(Ledger::start(HomeWriter::open(
        root,
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?))
}

async fn setup(root: &Path) -> Result<Store> {
    fs::create_dir(root.join("artifacts"))?;
    fs::write(
        root.join("floor"),
        format!(r#"{{"schema":1,"readerSchema":{IMAGES}}}"#),
    )?;
    let store = connect(root, "main").await?;
    store.migrate().await?;
    store.expect_ledger_images().await?;
    Ok(store)
}

async fn connect(root: &Path, file: &str) -> Result<Store> {
    Store::connect(
        &format!("sqlite://{}?mode=rwc", root.join(file).display()),
        root.join("artifacts"),
    )
    .await
}

async fn change(main: &Store, home: &Ledger, root: &Path, forward: bool) -> Result<()> {
    ImageReader::change(main, home, root, &root.join("floor"), forward, &[IMAGES]).await
}

#[tokio::test]
async fn round_trip_keeps_old_urls_and_new_transcript_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = setup(root).await?;
    let db = Connection::open(root.join("main"))?;
    let home = ledger(root)?;
    let old = root.join("artifacts");
    let name = format!("{}.png", hex_sha256(b"old"));
    fs::write(old.join(&name), b"old")?;
    assert!(
        ImageReader::move_to_home(&main, &home, root, &root.join("floor"))
            .await
            .is_err()
    );
    assert!(
        ImageReader::change(&main, &home, root, &root.join("missing"), true, &[IMAGES])
            .await
            .is_err()
    );
    change(&main, &home, root, true).await?;
    let mut reader = ImageReader::open(&main, &home, root).await?;
    assert_eq!(reader.read(&name)?.unwrap(), b"old");
    let fallback = format!("{}.jpg", hex_sha256(b"legacy"));
    fs::write(old.join(&fallback), b"legacy")?;
    assert_eq!(reader.read(&fallback)?.unwrap(), b"legacy");
    assert!(reader.put(b"new", "image/png").is_err());
    reader.writes = &[IMAGES];
    for sql in [
        "INSERT OR REPLACE INTO settings VALUES('transcript_ledger:in_use','false',1)",
        "UPDATE settings SET value='false' WHERE key='transcript_ledger:in_use'",
        "DELETE FROM settings WHERE key='transcript_ledger:in_use'",
    ] {
        assert!(db.execute_batch(sql).is_err());
    }
    db.execute_batch(
        "INSERT INTO settings(key,value,updated_at_ms) VALUES('other','true',0);
        UPDATE settings SET value='false' WHERE key='other';
        DELETE FROM settings WHERE key='other'",
    )?;
    let secret = home.cas().stage(b"other domain")?;
    assert!(reader.read(&format!("{}.jpg", secret.digest()))?.is_none());
    assert!(reader.read(&name.replace("png", "jpg"))?.is_none());
    assert!(reader.read("../main")?.is_none());
    let bytes = vec![3; 40000];
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let event = crate::agent_model::Event::Update {
        update: serde_json::json!({
            "sessionUpdate":"agent_message_chunk","content":{"type":"image","data":data,"mimeType":"image/jpeg"}
        }),
    };
    let event = crate::transcript::images::prepare_cas(&reader, event)?;
    let new = format!("{}.jpg", hex_sha256(&bytes));
    let crate::agent_model::Event::Update { update } = event else {
        unreachable!()
    };
    assert_eq!(update["content"]["url"], format!("/api/artifacts/{new}"));
    assert_eq!(reader.read(&new)?.unwrap(), bytes);
    assert_eq!(fs::read_dir(&old)?.count(), 2);
    change(&main, &home, root, false).await?;
    assert!(reader.put(b"stale", "image/png").is_err());
    let back = ImageReader::open(&main, &home, root).await?;
    assert_ne!(back.main_directory(), Some(old.as_path()));
    assert_eq!(back.read(&new)?.unwrap(), bytes);
    assert_eq!(back.read(&name)?.unwrap(), b"old");
    assert_eq!(back.read(&fallback)?.unwrap(), b"legacy");
    assert_eq!(fs::read(old.join(&name))?, b"old");
    db.execute_batch("UPDATE settings SET value='true' WHERE key='transcript_ledger:in_use'")?;
    change(&main, &home, root, true).await?;
    assert_eq!(
        ImageReader::open(&main, &home, root)
            .await?
            .read(&new)?
            .unwrap(),
        bytes
    );
    Ok(())
}

#[tokio::test]
async fn empty_home_rejects_older_main_in_both_directions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = setup(root).await?;
    let db = Connection::open(root.join("main"))?;
    let home = ledger(root)?;
    for (i, forward) in [true, false, true].into_iter().enumerate() {
        let path = root.join(format!("older{i}"));
        db.execute("VACUUM INTO ?", [path.to_str().unwrap()])?;
        change(&main, &home, root, forward).await?;
        assert!(
            ImageReader::open(&connect(root, &format!("older{i}")).await?, &home, root)
                .await
                .is_err()
        );
        assert_eq!(
            ImageReader::open(&main, &home, root).await?.in_home(),
            forward
        );
    }
    assert!(
        ImageReader::open(&connect(root, "older1").await?, &home, root)
            .await
            .is_err()
    );
    let empty = tempfile::tempdir()?;
    assert!(
        ImageReader::open(&main, &ledger(empty.path())?, empty.path())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn wrong_bytes_refuse_move_or_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = setup(root).await?;
    let home = ledger(root)?;
    let old = root.join("artifacts");
    let hash = hex_sha256(b"right");
    let name = format!("{hash}.png");
    fs::write(old.join(&name), b"wrong")?;
    assert!(change(&main, &home, root, true).await.is_err());
    fs::write(old.join(&name), b"right")?;
    change(&main, &home, root, true).await?;
    let reader = ImageReader::open(&main, &home, root).await?;
    fs::write(root.join("objects").join(hash), b"wrong")?;
    assert!(reader.read(&name).is_err());
    assert!(ImageReader::open(&main, &home, root).await.is_err());
    Ok(())
}

#[tokio::test]
async fn image_crash_child() -> Result<()> {
    let Some(path) = std::env::var_os("IMAGE_CRASH_ROOT") else {
        return Ok(());
    };
    let root = PathBuf::from(path);
    let forward = std::env::var("IMAGE_DIRECTION")? == "true";
    let main = connect(&root, "main").await?;
    let home = ledger(&root)?;
    change(&main, &home, &root, forward).await
}

#[tokio::test]
async fn crash_each_step_in_either_direction() -> Result<()> {
    use std::os::unix::process::ExitStatusExt as _;
    for forward in [true, false] {
        let points: &[&str] = if forward {
            &[
                "before the mark",
                "after the mark",
                "file-sync",
                "publish",
                "dir-sync",
                "before the ledger commit",
                "image holders",
                "after the ledger commit",
                "between the last marks",
            ]
        } else {
            &[
                "returned file",
                "before the ledger commit",
                "released holders",
                "after the ledger commit",
            ]
        };
        for &point in points {
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            {
                let main = setup(root).await?;
                fs::write(
                    root.join("artifacts")
                        .join(format!("{}.png", hex_sha256(b"old"))),
                    b"old",
                )?;
                if !forward {
                    let home = ledger(root)?;
                    change(&main, &home, root, true).await?;
                }
            }
            let output = Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "store::ledger_images::cas::tests::image_crash_child",
                ])
                .env("IMAGE_CRASH_ROOT", root)
                .env("IMAGE_DIRECTION", forward.to_string())
                .env("ACTOR_LEDGER_TEST_CRASH", point)
                .env("MATRIX_TEST_KILL_AT", point)
                .output()?;
            assert!(
                output.status.code() == Some(73) || output.status.signal() == Some(9),
                "{point}: {output:?}"
            );
            let main = connect(root, "main").await?;
            let home = ledger(root)?;
            let active =
                forward == matches!(point, "after the ledger commit" | "between the last marks");
            home.read(|db| {
                let count: i64 = db.query_row(
                    "SELECT count(*) FROM core_objects WHERE domain='images'",
                    [],
                    |r| r.get(0),
                )?;
                assert_eq!(count, i64::from(active));
                assert_eq!(place(db)?.is_some_and(|m| m.starts_with("moved:")), active);
                Ok(())
            })?;
            let opened = ImageReader::open(&main, &home, root).await.context(point)?;
            assert_eq!(opened.in_home(), active, "{point}");
            change(&main, &home, root, forward).await.context(point)?;
            let retried = ImageReader::open(&main, &home, root).await?;
            assert_eq!(retried.in_home(), forward, "{point}");
            let name = format!("{}.png", hex_sha256(b"old"));
            assert_eq!(retried.read(&name)?.unwrap(), b"old");
            assert_eq!(fs::read_dir(root.join("artifacts"))?.count(), 1);
        }
    }
    Ok(())
}

#[tokio::test]
async fn incomplete_transcript_inventory_cannot_move() -> Result<()> {
    use crate::transcript::sqlite::TranscriptTables;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = setup(root).await?;
    let home = ledger(root)?;
    home.install_core::<TranscriptTables>()?;
    home.write(crate::actor_ledger::WriteClass::Control, |writer| {
        writer.core::<TranscriptTables, _>(|tx| {
            tx.execute_batch(
                "INSERT INTO core_transcript_sessions(session_id,next_seq,projection)
                VALUES('s',1,'{}');
                INSERT INTO core_transcript_inbox(session_id,source,row_seq,decision,created_at_ms)
                VALUES('s','op',0,'{}',1);",
            )?;
            tx.execute(
                "INSERT INTO core_transcript_inbox_images VALUES('s','op',?)",
                [format!("{}.png", hex_sha256(b"missing"))],
            )?;
            Ok(())
        })
    })?;
    assert!(change(&main, &home, root, true).await.is_err());
    assert!(home.read(place)?.is_none());
    Ok(())
}

#[tokio::test]
async fn failed_return_keeps_its_generation_and_reuses_checked_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = setup(root).await?;
    let home = ledger(root)?;
    change(&main, &home, root, true).await?;
    let mut reader = ImageReader::open(&main, &home, root).await?;
    reader.writes = &[IMAGES];
    reader.put(b"only copy", "image/png")?;
    let name = format!("{}.png", hex_sha256(b"only copy"));
    let id = reader.mark.as_deref().unwrap().strip_prefix("moved:").unwrap();
    let partial = root.join(format!("images-{id}"));
    fs::create_dir(&partial)?;
    fs::write(partial.join(&name), b"wrong")?;
    assert!(change(&main, &home, root, false).await.is_err());
    let reopened = ImageReader::open(&main, &home, root).await?;
    assert!(reopened.in_home());
    assert_eq!(reopened.read(&name)?.unwrap(), b"only copy");
    assert_eq!(fs::read(partial.join(&name))?, b"wrong");
    fs::write(partial.join(&name), b"only copy")?;
    change(&main, &home, root, false).await?;
    let back = ImageReader::open(&main, &home, root).await?;
    assert!(!back.in_home());
    assert_eq!(back.read(&name)?.unwrap(), b"only copy");
    Ok(())
}
