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
    assert_eq!(reader.read(&name).await?.unwrap(), b"old");
    let fallback = format!("{}.jpg", hex_sha256(b"legacy"));
    fs::write(old.join(&fallback), b"legacy")?;
    assert_eq!(reader.read(&fallback).await?.unwrap(), b"legacy");
    assert!(reader.put(b"new", "image/png").await.is_err());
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
    assert!(
        reader
            .read(&format!("{}.jpg", secret.digest()))
            .await?
            .is_none()
    );
    assert!(reader.read(&name.replace("png", "jpg")).await?.is_none());
    assert!(reader.read("../main").await?.is_none());
    let bytes = vec![3; 40000];
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let event = crate::agent_model::Event::Update {
        update: serde_json::json!({
            "sessionUpdate":"agent_message_chunk","content":{"type":"image","data":data,"mimeType":"image/jpeg"}
        }),
    };
    let event = crate::transcript::images::prepare_cas(&reader, event).await?;
    let new = format!("{}.jpg", hex_sha256(&bytes));
    let crate::agent_model::Event::Update { update } = event else {
        unreachable!()
    };
    assert_eq!(update["content"]["url"], format!("/api/artifacts/{new}"));
    assert_eq!(reader.read(&new).await?.unwrap(), bytes);
    let mut echo = serde_json::json!({
        "type":"image", "mimeType":"image/jpeg", "artifactSha256":hex_sha256(&bytes)
    });
    reader.prepare(&mut echo).await?;
    assert_eq!(echo["url"], format!("/api/artifacts/{new}"));
    assert_eq!(fs::read_dir(&old)?.count(), 2);
    change(&main, &home, root, false).await?;
    assert!(reader.put(b"stale", "image/png").await.is_err());
    assert!(reader.read(&name).await.is_err());
    let back = ImageReader::open(&main, &home, root).await?;
    assert_ne!(back.main_directory(), Some(old.as_path()));
    assert_eq!(back.read(&new).await?.unwrap(), bytes);
    assert_eq!(back.read(&name).await?.unwrap(), b"old");
    assert_eq!(back.read(&fallback).await?.unwrap(), b"legacy");
    assert_eq!(fs::read(old.join(&name))?, b"old");
    db.execute_batch("UPDATE settings SET value='true' WHERE key='transcript_ledger:in_use'")?;
    change(&main, &home, root, true).await?;
    assert!(reader.read(&name).await.is_err());
    assert!(reader.put(b"stale", "image/png").await.is_err());
    assert!(back.read(&name).await.is_err());
    assert_eq!(
        ImageReader::open(&main, &home, root)
            .await?
            .read(&new)
            .await?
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
    assert!(reader.read(&name).await.is_err());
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

fn kill_at(root: &Path, forward: bool, point: &str) -> Result<()> {
    use std::os::unix::process::ExitStatusExt as _;

    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "store::ledger_images::cas::tests::image_crash_child",
        ])
        .env("IMAGE_CRASH_ROOT", root)
        .env("IMAGE_DIRECTION", forward.to_string())
        .env("MATRIX_TEST_KILL_AT", point)
        .output()?;
    assert!(output.status.signal() == Some(9), "{point}: {output:?}");
    Ok(())
}

#[tokio::test]
async fn crash_each_step_in_either_direction() -> Result<()> {
    for forward in [true, false] {
        let points: &[&str] = if forward {
            &[
                "directory table",
                "collector fence",
                "before the mark",
                "between the first marks",
                "after the mark",
                "file-sync",
                "publish",
                "dir-sync",
                "staged image",
                "before the ledger commit",
                "image holders",
                "after the ledger commit",
                "before the end is noted",
                "between the last marks",
                "after the end is noted",
            ]
        } else {
            &[
                "return directory",
                "returned file",
                "return pointer",
                "before the main commit",
                "after the main commit",
                "before the ledger commit",
                "released holders",
                "after the ledger commit",
                "before the end is noted",
                "between the last marks",
                "after the end is noted",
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
                    let mut reader = ImageReader::open(&main, &home, root).await?;
                    reader.writes = &[IMAGES];
                    reader.put(b"new", "image/jpeg").await?;
                }
            }
            kill_at(root, forward, point)?;
            let main = connect(root, "main").await?;
            let home = ledger(root)?;
            let committed = matches!(
                point,
                "after the ledger commit"
                    | "before the end is noted"
                    | "between the last marks"
                    | "after the end is noted"
            );
            let active = forward == committed;
            home.read(|db| {
                let count: i64 = db.query_row(
                    "SELECT count(*) FROM core_objects WHERE domain='images'",
                    [],
                    |r| r.get(0),
                )?;
                assert_eq!(
                    count,
                    if active {
                        if forward { 1 } else { 2 }
                    } else {
                        0
                    }
                );
                assert_eq!(place(db)?.is_some_and(|m| m.starts_with("moved:")), active);
                Ok(())
            })?;
            let opened = ImageReader::open(&main, &home, root).await.context(point)?;
            assert_eq!(opened.in_home(), active, "{point}");
            let new = format!("{}.jpg", hex_sha256(b"new"));
            if !forward {
                assert_eq!(opened.read(&new).await?.unwrap(), b"new");
            }
            change(&main, &home, root, forward).await.context(point)?;
            let retried = ImageReader::open(&main, &home, root).await?;
            assert_eq!(retried.in_home(), forward, "{point}");
            if !forward {
                assert_eq!(retried.read(&new).await?.unwrap(), b"new");
            }
            let name = format!("{}.png", hex_sha256(b"old"));
            assert_eq!(retried.read(&name).await?.unwrap(), b"old");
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
    reader.put(b"only copy", "image/png").await?;
    let name = format!("{}.png", hex_sha256(b"only copy"));
    let id = reader
        .mark
        .as_deref()
        .unwrap()
        .strip_prefix("moved:")
        .unwrap();
    let partial = root.join(format!("images-{id}"));
    fs::create_dir(&partial)?;
    fs::write(partial.join(&name), b"wrong")?;
    assert!(change(&main, &home, root, false).await.is_err());
    let reopened = ImageReader::open(&main, &home, root).await?;
    assert!(reopened.in_home());
    assert_eq!(reopened.read(&name).await?.unwrap(), b"only copy");
    assert_eq!(fs::read(partial.join(&name))?, b"wrong");
    fs::write(partial.join(&name), b"only copy")?;
    let result = crate::store::preferences::faults::failing_at(
        "after the main commit",
        change(&main, &home, root, false),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(
        ImageReader::open(&main, &home, root).await?.mark,
        reader.mark
    );
    change(&main, &home, root, false).await?;
    let back = ImageReader::open(&main, &home, root).await?;
    assert!(!back.in_home());
    assert_eq!(back.read(&name).await?.unwrap(), b"only copy");
    Ok(())
}

#[tokio::test]
async fn moving_rejects_an_older_empty_ledger_before_reconciling() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    {
        let main = setup(root).await?;
        let home = ledger(root)?;
        home.install_core::<Images>()?;
        // The other copy has the schema, but cannot witness the next attempt.
        Connection::open(root.join("home.sqlite3"))?
            .execute("VACUUM INTO ?", [root.join("older").to_str().unwrap()])?;
        drop(main);
    }
    kill_at(root, true, "after the mark")?;
    let main = connect(root, "main").await?;
    let older = tempfile::tempdir()?;
    fs::copy(root.join("older"), older.path().join("home.sqlite3"))?;
    let foreign = ledger(older.path())?;
    assert!(
        ImageReader::open(&main, &foreign, older.path())
            .await
            .is_err()
    );
    assert!(main.moved_mark::<Images>().await?.is_some());
    assert!(ImageReader::doubt(&main).await?.unwrap()["home"].is_null());
    let home = ledger(root)?;
    assert!(!ImageReader::open(&main, &home, root).await?.in_home());
    change(&main, &home, root, true).await
}

#[tokio::test]
async fn session_purge_still_cascades_with_the_image_fence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = setup(root).await?;
    let home = ledger(root)?;
    main.insert_session(&crate::store::fixtures::session("purge-image"))
        .await?;
    let db = Connection::open(root.join("main"))?;
    db.execute(
        "INSERT INTO events(session_id,seq,payload) VALUES('purge-image',0,'{}')",
        [],
    )?;
    change(&main, &home, root, true).await?;
    main.delete_session("purge-image").await?;
    assert_eq!(main.purge_deleted(-1).await?, 1);
    let left: i64 = db.query_row(
        "SELECT count(*) FROM events WHERE session_id='purge-image'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(left, 0);
    assert!(ImageReader::open(&main, &home, root).await?.in_home());
    Ok(())
}

#[tokio::test]
async fn a_dealt_with_restore_does_not_block_later_starts() -> Result<()> {
    use crate::file_origin::DataFile;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    drop(setup(root).await?);
    drop(ledger(root)?);
    for file in ["main", "home.sqlite3"] {
        Connection::open(root.join(file))?.execute_batch(
            "CREATE TABLE snapshot_origin(id TEXT NOT NULL, taken_at_ms INTEGER NOT NULL);
             INSERT INTO snapshot_origin VALUES('prior',1);",
        )?;
    }
    let files = [DataFile::Main, DataFile::Ledger];
    let mut dealt_with = [None; 2];
    for start in 0..3 {
        let main = connect(root, "main").await?;
        let origins = main.origins();
        origins.locate(root.to_owned());
        origins.observe_main(&root.join("main"));
        let home = Ledger::start(HomeWriter::open_observed(
            root,
            10,
            1024,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
            Some(origins),
        )?);
        for (file, epoch) in files.into_iter().zip(&mut dealt_with) {
            if start == 0 {
                *epoch = origins.last_restore(file).unwrap();
                assert!(epoch.is_some());
            }
            assert!(!origins.restored_since(file, *epoch));
        }
        match start {
            0 => change(&main, &home, root, true).await?,
            1 => change(&main, &home, root, false).await?,
            _ => assert!(!ImageReader::open(&main, &home, root).await?.in_home()),
        }
    }
    Ok(())
}

#[tokio::test]
async fn shared_choice_restarts_with_either_image_inventory() {
    use ledger_place::choice_tests::{Restored, a_choice_always_works};
    a_choice_always_works::<Images>(&Restored {
        main: |store| {
            Box::pin(async move {
                movement::install(store).await?;
                store.artifacts().put_bytes(b"main", "image/png")?;
                Ok(())
            })
        },
        later: |tx| tx.release(&format!("{}.png", hex_sha256(b"main"))),
        also_reads: &["agent_api_operations"],
        with: || (),
    })
    .await;
}

#[tokio::test]
async fn older_main_needs_an_exact_choice_and_keeps_a_copy_of_the_bytes() -> Result<()> {
    use ledger_place::Keep;
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let only = format!("{}.jpg", hex_sha256(b"home"));
        {
            let main = setup(root).await?;
            main.artifacts().put_bytes(b"main", "image/png")?;
            Connection::open(root.join("main"))?
                .execute("VACUUM INTO ?", [root.join("older").to_str().unwrap()])?;
            let home = ledger(root)?;
            change(&main, &home, root, true).await?;
            let mut reader = ImageReader::open(&main, &home, root).await?;
            reader.writes = &[IMAGES];
            reader.put(b"home", "image/jpeg").await?;
            let older = connect(root, "older").await?;
            assert!(ImageReader::open(&older, &home, root).await.is_err());
            let shown = ImageReader::doubt(&older).await?.unwrap();
            assert_eq!(shown["main"]["loses"]["images"][0], only);
            reader.put(b"later", "image/png").await?;
            assert!(
                ImageReader::settle(&older, keep, shown["accept"].as_str().unwrap())
                    .await
                    .is_err()
            );
            let current = ImageReader::doubt(&older).await?.unwrap();
            ImageReader::settle(&older, keep, current["accept"].as_str().unwrap()).await?;
            let receipt = older.last_choice::<Images>().await?.unwrap();
            let copy: serde_json::Value =
                serde_json::from_slice(&fs::read(receipt["both_sides"].as_str().unwrap())?)?;
            let folder = Path::new(receipt["both_sides"].as_str().unwrap())
                .parent()
                .unwrap();
            assert_eq!(fs::read(folder.join("home").join(&only))?, b"home");
            assert_eq!(
                fs::read(
                    folder
                        .join("main")
                        .join(format!("{}.png", hex_sha256(b"main")))
                )?,
                b"main"
            );
            let expiry = copy["until_ms"].as_i64().unwrap();
            assert!(
                ledger_place::copies::end_copies(root, expiry - 1)?
                    .1
                    .is_none()
            );
            assert!(folder.exists());
            assert!(ledger_place::copies::end_copies(root, expiry)?.1.is_none());
            assert!(!folder.exists());
        }
        let older = connect(root, "older").await?;
        let home = ledger(root)?;
        let reopened = ImageReader::open(&older, &home, root).await?;
        assert!(ImageReader::doubt(&older).await?.is_none());
        assert_eq!(reopened.in_home(), keep == Keep::Home);
        assert_eq!(reopened.read(&only).await?.is_some(), keep == Keep::Home);
        change(&older, &home, root, keep == Keep::Main).await?;
    }
    Ok(())
}

#[tokio::test]
async fn earlier_main_after_return_requires_a_recorded_main_choice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    {
        let main = setup(root).await?;
        Connection::open(root.join("main"))?
            .execute("VACUUM INTO ?", [root.join("older").to_str().unwrap()])?;
        let home = ledger(root)?;
        change(&main, &home, root, true).await?;
        change(&main, &home, root, false).await?;
        let older = connect(root, "older").await?;
        assert!(ImageReader::open(&older, &home, root).await.is_err());
        let shown = ImageReader::doubt(&older).await?.unwrap();
        assert!(shown["home"].is_null());
        let token = shown["accept"].as_str().unwrap();
        assert!(
            ImageReader::settle(&older, ledger_place::Keep::Home, token)
                .await
                .is_err()
        );
        ImageReader::settle(&older, ledger_place::Keep::Main, token).await?;
    }
    let older = connect(root, "older").await?;
    let home = ledger(root)?;
    assert!(!ImageReader::open(&older, &home, root).await?.in_home());
    assert!(ImageReader::doubt(&older).await?.is_none());
    change(&older, &home, root, true).await
}

#[tokio::test]
async fn older_empty_home_requires_a_recorded_main_choice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    {
        let main = setup(root).await?;
        main.artifacts().put_bytes(b"main", "image/png")?;
        change(&main, &ledger(root)?, root, true).await?;
    }
    let older = tempfile::tempdir()?;
    let path = older.path();
    let home = ledger(path)?;
    home.install_core::<Images>()?;
    let main = connect(root, "main").await?;
    assert!(ImageReader::open(&main, &home, path).await.is_err());
    let shown = ImageReader::doubt(&main).await?.unwrap();
    assert!(shown["home"].is_null());
    ImageReader::settle(
        &main,
        ledger_place::Keep::Main,
        shown["accept"].as_str().unwrap(),
    )
    .await?;
    let reopened = ImageReader::open(&main, &home, path).await?;
    assert!(!reopened.in_home());
    assert!(
        reopened
            .read(&format!("{}.png", hex_sha256(b"main")))
            .await?
            .is_some()
    );
    assert!(main.last_choice::<Images>().await?.is_some());
    Ok(())
}

#[tokio::test]
async fn restored_home_with_the_same_image_generation_needs_a_choice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let name = format!("{}.png", hex_sha256(b"kept"));
    {
        let main = setup(root).await?;
        let home = ledger(root)?;
        change(&main, &home, root, true).await?;
        let mut reader = ImageReader::open(&main, &home, root).await?;
        reader.writes = &[IMAGES];
        reader.put(b"kept", "image/png").await?;
    }
    Connection::open(root.join("home.sqlite3"))?.execute_batch(
        "CREATE TABLE snapshot_origin(id TEXT NOT NULL, taken_at_ms INTEGER NOT NULL);
         INSERT INTO snapshot_origin VALUES('restored',1);",
    )?;
    let main = connect(root, "main").await?;
    main.origins().locate(root.to_owned());
    let home = Ledger::start(HomeWriter::open_observed(
        root,
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
        Some(main.origins()),
    )?);
    assert!(ImageReader::open(&main, &home, root).await.is_err());
    let shown = ImageReader::doubt(&main).await?.unwrap();
    ImageReader::settle(
        &main,
        ledger_place::Keep::Home,
        shown["accept"].as_str().unwrap(),
    )
    .await?;
    let reader = ImageReader::open(&main, &home, root).await?;
    assert_eq!(reader.read(&name).await?.unwrap(), b"kept");
    Ok(())
}

#[tokio::test]
async fn contradictory_return_witness_stops_an_open_image_handle() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = setup(root).await?;
    let home = ledger(root)?;
    change(&main, &home, root, true).await?;
    let mut reader = ImageReader::open(&main, &home, root).await?;
    reader.writes = &[IMAGES];
    reader.put(b"old", "image/png").await?;
    Connection::open(root.join("home.sqlite3"))?.execute(
        "INSERT INTO core_images_returned SELECT singleton,generation FROM core_images_moved",
        [],
    )?;
    assert!(
        reader
            .read(&format!("{}.png", hex_sha256(b"old")))
            .await
            .is_err()
    );
    assert!(reader.put(b"new", "image/png").await.is_err());
    Ok(())
}

#[tokio::test]
async fn streaming_image_child() -> Result<()> {
    let Some(path) = std::env::var_os("STREAMING_IMAGE_ROOT") else {
        return Ok(());
    };
    let root = PathBuf::from(path);
    let home = ledger(&root)?;
    let main = connect(&root, "main").await?;
    assert!(ImageReader::open(&main, &home, &root).await?.in_home());
    let older = connect(&root, "older").await?;
    assert!(ImageReader::open(&older, &home, &root).await.is_err());
    let shown = ImageReader::doubt(&older).await?.unwrap();
    let keep = if std::env::var("STREAMING_CHOICE")? == "home" {
        ledger_place::Keep::Home
    } else {
        ledger_place::Keep::Main
    };
    ImageReader::settle(&older, keep, shown["accept"].as_str().unwrap()).await?;
    let receipt = older.last_choice::<Images>().await?.unwrap();
    let path = Path::new(receipt["both_sides"].as_str().unwrap());
    assert!(path.metadata()?.len() < 4096);
    for side in ["main", "home"] {
        let bytes = vec![17; 131_073];
        let name = format!("{}.png", hex_sha256(&bytes));
        assert_eq!(
            fs::read(path.parent().unwrap().join(side).join(name))?,
            bytes
        );
    }
    Ok(())
}

#[tokio::test]
async fn startup_and_choice_never_load_a_whole_image() -> Result<()> {
    for keep in ["main", "home"] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        {
            let main = setup(root).await?;
            main.artifacts()
                .put_bytes(&vec![17; 131_073], "image/png")?;
            Connection::open(root.join("main"))?
                .execute("VACUUM INTO ?", [root.join("older").to_str().unwrap()])?;
            change(&main, &ledger(root)?, root, true).await?;
        }
        let output = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "store::ledger_images::cas::tests::streaming_image_child",
            ])
            .env("STREAMING_IMAGE_ROOT", root)
            .env("STREAMING_CHOICE", keep)
            .env("MATRIX_TEST_KILL_AT", "whole image read")
            .output()?;
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
    Ok(())
}

async fn choose_with_unavailable_image(damaged: bool) -> Result<()> {
    use ledger_place::Keep;
    for side in ["main", "home"] {
        for keep in [Keep::Main, Keep::Home] {
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            let hash = hex_sha256(b"lost");
            let name = format!("{hash}.png");
            let good = format!("{}.png", hex_sha256(b"good"));
            {
                let main = setup(root).await?;
                main.artifacts().put_bytes(b"lost", "image/png")?;
                main.artifacts().put_bytes(b"good", "image/png")?;
                Connection::open(root.join("main"))?
                    .execute("VACUUM INTO ?", [root.join("older").to_str().unwrap()])?;
                let home = ledger(root)?;
                change(&main, &home, root, true).await?;
                let older = connect(root, "older").await?;
                let file = if side == "main" {
                    root.join("artifacts").join(&name)
                } else {
                    root.join("objects").join(&hash)
                };
                assert!(ImageReader::open(&older, &home, root).await.is_err());
                let before = ImageReader::doubt(&older).await?.unwrap();
                if damaged {
                    fs::write(&file, b"damaged")?;
                } else {
                    fs::remove_file(&file)?;
                }
                assert!(
                    ImageReader::settle(&older, keep, before["accept"].as_str().unwrap())
                        .await
                        .is_err()
                );
                let shown = ImageReader::doubt(&older).await?.unwrap();
                assert_eq!(shown[side]["loses"]["images"][0], name);
                ImageReader::settle(&older, keep, shown["accept"].as_str().unwrap()).await?;
                let receipt = older.last_choice::<Images>().await?.unwrap();
                let folder = Path::new(receipt["both_sides"].as_str().unwrap())
                    .parent()
                    .unwrap();
                let suffix = if damaged { "damaged" } else { "missing" };
                let evidence = fs::read(folder.join(side).join(format!("{name}.{suffix}")))?;
                assert_eq!(evidence, if damaged { b"damaged".as_slice() } else { &[] });
                let other = if side == "main" { "home" } else { "main" };
                assert_eq!(fs::read(folder.join(other).join(&name))?, b"lost");
            }
            let chosen = connect(root, "older").await?;
            let home = ledger(root)?;
            let reader = ImageReader::open(&chosen, &home, root).await?;
            assert_eq!(reader.in_home(), keep == Keep::Home);
            assert_eq!(reader.read(&good).await?.unwrap(), b"good");
            if (keep == Keep::Main) != (side == "main") {
                assert_eq!(reader.read(&name).await?.unwrap(), b"lost");
            } else if keep == Keep::Home {
                fs::write(root.join("objects").join(&hash), b"other damage")?;
                assert!(ImageReader::open(&chosen, &home, root).await.is_err());
                assert!(ImageReader::doubt(&chosen).await?.unwrap()["accept"].is_string());
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_missing_image_on_either_side_allows_both_choices() -> Result<()> {
    choose_with_unavailable_image(false).await
}

#[tokio::test]
async fn a_damaged_image_on_either_side_allows_both_choices() -> Result<()> {
    choose_with_unavailable_image(true).await
}
