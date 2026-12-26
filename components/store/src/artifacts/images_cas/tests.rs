use super::*;
use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
use crate::ledger_format::IMAGES;
use base64::Engine as _;
use std::process::Command;

fn ledger(root: &Path) -> Result<Ledger> {
    Ok(Ledger::start(HomeWriter::open(root,10,1024,Startup::Live,
        RecoveryEvidence { deleted: &[], revoked: &[] })?))
}

fn setup(root: &Path) -> Result<Connection> {
    fs::create_dir(root.join("artifacts"))?;
    fs::write(root.join("floor"),format!(r#"{{"schema":1,"readerSchema":{IMAGES}}}"#))?;
    let db = Connection::open(root.join("main"))?;
    db.execute_batch(include_str!("../../../../../migrations/sqlite/0035_agent_api_operations.sql"))?;
    db.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL CHECK(json_valid(value)),updated_at_ms INTEGER NOT NULL);
        INSERT INTO settings VALUES('transcript_ledger:in_use','true',0);")?;
    Ok(db)
}

fn change(main: &mut Connection, home: &Ledger, root: &Path, forward: bool) -> Result<()> {
    ImageReader::change(main,home,&root.join("artifacts"),&root.join("floor"),forward,&[IMAGES], |_| Ok(()))
}

#[test]
fn round_trip_keeps_old_urls_and_new_transcript_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut main = setup(root)?;
    let home = ledger(root)?;
    let old = root.join("artifacts");
    let name = format!("{}.png", hex_sha256(b"old"));
    fs::write(old.join(&name),b"old")?;
    assert!(ImageReader::move_to_home(&mut main,&home,&old,&root.join("floor")).is_err());
    assert!(ImageReader::change(&mut main,&home,&old,&root.join("missing"),true,&[IMAGES], |_| Ok(())).is_err());
    change(&mut main,&home,root,true)?;
    let mut reader = ImageReader::open(&main,&home,&old)?;
    assert_eq!(reader.read(&name)?.unwrap(),b"old");
    assert!(reader.put(b"new","image/png").is_err());
    reader.writes = &[IMAGES];
    for sql in [
        "INSERT OR REPLACE INTO settings VALUES('transcript_ledger:in_use','false',1)",
        "UPDATE settings SET value='false' WHERE key='transcript_ledger:in_use'",
        "DELETE FROM settings WHERE key='transcript_ledger:in_use'",
    ] {
        assert!(main.execute_batch(sql).is_err());
    }
    let secret = home.cas().stage(b"other domain")?;
    assert!(reader.read(&format!("{}.jpg",secret.digest()))?.is_none());
    assert!(reader.read(&name.replace("png","jpg"))?.is_none());
    assert!(reader.read("../main")?.is_none());
    let bytes = vec![3;40000];
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let event = crate::agent_model::Event::Update {update: serde_json::json!({
        "sessionUpdate":"agent_message_chunk","content":{"type":"image","data":data,"mimeType":"image/jpeg"}
    })};
    let event = crate::transcript::images::prepare_cas(&reader,event)?;
    let new = format!("{}.jpg",hex_sha256(&bytes));
    let crate::agent_model::Event::Update {update} = event else {unreachable!()};
    assert_eq!(update["content"]["url"],format!("/api/artifacts/{new}"));
    assert_eq!(reader.read(&new)?.unwrap(),bytes);
    assert_eq!(fs::read_dir(&old)?.count(),1);
    change(&mut main,&home,root,false)?;
    assert!(reader.put(b"stale","image/png").is_err());
    let back = ImageReader::open(&main,&home,&old)?;
    assert_ne!(back.main_directory(),Some(old.as_path()));
    assert_eq!(back.read(&new)?.unwrap(),bytes);
    assert_eq!(back.read(&name)?.unwrap(),b"old");
    assert_eq!(fs::read(old.join(&name))?,b"old");
    main.execute_batch("UPDATE settings SET value='true' WHERE key='transcript_ledger:in_use'")?;
    change(&mut main,&home,root,true)?;
    assert_eq!(ImageReader::open(&main,&home,&old)?.read(&new)?.unwrap(),bytes);
    Ok(())
}

#[test]
fn empty_home_rejects_older_main_in_both_directions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut main = setup(root)?;
    let home = ledger(root)?;
    let old = root.join("artifacts");
    for (i,forward) in [true,false,true].into_iter().enumerate() {
        let path = root.join(format!("older{i}"));
        main.execute("VACUUM INTO ?",[path.to_str().unwrap()])?;
        change(&mut main,&home,root,forward)?;
        assert!(ImageReader::open(&Connection::open(path)?,&home,&old).is_err());
        assert_eq!(ImageReader::open(&main,&home,&old)?.in_home(),forward);
    }
    assert!(ImageReader::open(&Connection::open(root.join("older1"))?,&home,&old).is_err());
    let empty = tempfile::tempdir()?;
    assert!(ImageReader::open(&main,&ledger(empty.path())?,&old).is_err());
    Ok(())
}

#[test]
fn wrong_bytes_refuse_move_or_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut main = setup(root)?;
    let home = ledger(root)?;
    let old = root.join("artifacts");
    let hash = hex_sha256(b"right");
    let name = format!("{hash}.png");
    fs::write(old.join(&name),b"wrong")?;
    assert!(change(&mut main,&home,root,true).is_err());
    fs::write(old.join(&name),b"right")?;
    change(&mut main,&home,root,true)?;
    let reader = ImageReader::open(&main,&home,&old)?;
    fs::write(root.join("objects").join(hash),b"wrong")?;
    assert!(reader.read(&name).is_err());
    assert!(ImageReader::open(&main,&home,&old).is_err());
    Ok(())
}

#[test]
fn image_crash_child() -> Result<()> {
    let Some(path) = std::env::var_os("IMAGE_CRASH_ROOT") else {return Ok(())};
    let root = PathBuf::from(path);
    let mut main = setup(&root)?;
    let home = ledger(&root)?;
    let old = root.join("artifacts");
    fs::write(old.join(format!("{}.png",hex_sha256(b"old"))),b"old")?;
    let forward = std::env::var("IMAGE_DIRECTION")? == "true";
    if !forward {
        change(&mut main,&home,&root,true)?;
    }
    let point = std::env::var("IMAGE_CRASH_POINT")?;
    ImageReader::change(&mut main,&home,&old,&root.join("floor"),forward,&[IMAGES], move |step| {
        if step == point {std::process::exit(73);}
        Ok(())
    })
}

#[test]
fn crash_each_step_in_either_direction() -> Result<()> {
    for forward in [true,false] {
        for point in ["installed","file-sync","publish","dir-sync","file","staged","fence","pending","rows","generation","committed","confirm","finished"] {
            if !forward && matches!(point,"file-sync"|"publish"|"dir-sync") {
                continue;
            }
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            let output = Command::new(std::env::current_exe()?)
                .args(["--exact","artifacts::images_cas::tests::image_crash_child"])
                .env("IMAGE_CRASH_ROOT",root)
                .env("IMAGE_DIRECTION",forward.to_string())
                .env("ACTOR_LEDGER_TEST_CRASH",point)
                .env("IMAGE_CRASH_POINT",point).output()?;
            assert_eq!(output.status.code(),Some(73),"{point}: {output:?}");
            let main = Connection::open(root.join("main"))?;
            let home = ledger(root)?;
            let old = root.join("artifacts");
            let committed = matches!(point,"committed"|"confirm"|"finished");
            let active = committed == forward;
            home.read(|db| {
                let count: i64 = db.query_row("SELECT count(*) FROM core_objects WHERE domain='images'",[],|r| r.get(0))?;
                assert_eq!(count,i64::from(active));
                assert_eq!(place(db)?.is_some_and(|m|m.starts_with("home:")),active);
                Ok(())
            })?;
            let opened = ImageReader::open(&main,&home,&old);
            if matches!(point,"pending"|"rows"|"generation"|"committed"|"confirm") {
                assert!(opened.is_err());
            } else {
                assert_eq!(opened?.in_home(),active);
            }
            assert_eq!(fs::read_dir(old)?.count(),1);
        }
    }
    Ok(())
}

#[test]
fn incomplete_transcript_inventory_cannot_move() -> Result<()> {
    use crate::transcript::sqlite::TranscriptTables;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut main = setup(root)?;
    let home = ledger(root)?;
    home.install_core::<TranscriptTables>()?;
    home.write(crate::actor_ledger::WriteClass::Control, |writer| {
        writer.core::<TranscriptTables,_>(|tx| {
            tx.execute_batch("INSERT INTO core_transcript_sessions(session_id,next_seq,projection)
                VALUES('s',1,'{}');
                INSERT INTO core_transcript_inbox(session_id,source,row_seq,decision,created_at_ms)
                VALUES('s','op',0,'{}',1);")?;
            tx.execute("INSERT INTO core_transcript_inbox_images VALUES('s','op',?)",
                [format!("{}.png",hex_sha256(b"missing"))])?;
            Ok(())
        })
    })?;
    assert!(change(&mut main,&home,root,true).is_err());
    assert!(home.read(place)?.is_none());
    Ok(())
}
