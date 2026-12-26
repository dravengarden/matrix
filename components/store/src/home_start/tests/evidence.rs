use super::*;
use serde_json::{Value, json};

fn disputed(home: &Home<'_>) -> Result<HomeWriter> {
    let mut writer = setup(home)?;
    home.close(&mut writer)?;
    Connection::open(home.main)?.execute_batch(
        "INSERT INTO sessions VALUES('hub'),('missing'),('wrong');
         INSERT INTO settings VALUES('session_ledger:session:hub','unreadable mark'),
         ('session_ledger:session:lone','old mark'),
         ('session_ledger:session:wrong','{\"state\":\"moved\",\"generation\":7}');",
    )?;
    writer.core::<crate::session_rows::SessionTables, _>(|tx| {
        crate::session_rows::take(tx, "wrong")?;
        crate::session_rows::take(tx, "orphan")?;
        crate::session_rows::take(tx, "hub")?;
        crate::session_rows::give_back(tx, "hub")
    })?;
    writer.core::<Proof, _>(|tx| {
        tx.execute(
            "UPDATE core_start_proof SET handled=?",
            [r#"{"main":11,"ledger":22,"auth":33}"#],
        )?;
        Ok(())
    })?;
    writer.core::<Sample, _>(|tx| {
        tx.execute("DELETE FROM core_sample_moved", [])?;
        Ok(())
    })?;
    fs::write(home.dir.join("disputed"), b"")?;
    assert!(matches!(home.decision(), Decision::Stop(_)));
    Ok(writer)
}

fn archived(home: &Home<'_>, digest: &str) -> Result<Value> {
    let db = database(&home.dir.join("home.sqlite3"))?;
    let text: String = db.query_row(
        "SELECT evidence FROM core_start_retired WHERE digest=?",
        [digest],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&text)?)
}

#[test]
fn complete_retirement_evidence_survives_a_fresh_review_after_kill() -> Result<()> {
    for kill in [false, true] {
        let temp = tempfile::tempdir()?;
        let home = fixture!(temp.path());
        drop(disputed(&home)?);
        let pin = fs::read(home.dir.join(PIN))?;
        let witness = fs::read(home.dir.join(WITNESS))?;
        if kill {
            let test = format!(
                "{}::child",
                module_path!()
                    .split_once("::")
                    .unwrap()
                    .1
                    .trim_end_matches("::evidence")
            );
            let status = Command::new(std::env::current_exe()?)
                .args([&test, "--exact", "--ignored"])
                .env(DIR, temp.path())
                .env(KILL_AT, "after retirement pin")
                .status()?;
            assert_eq!(status.signal(), Some(9));
            assert!(matches!(home.decision(), Decision::Stop(_)));
        }
        let staged = kill.then(|| format!("pending:{}", home.pin().unwrap().unwrap().digest));
        if let Some(key) = &staged {
            assert_eq!(archived(&home, key)?["review"]["pin"], json!(pin));
            assert!(record(&database(&home.dir.join("home.sqlite3"))?)?.is_some());
        }
        // No saved request or other external copy is supplied on restart.
        let mut writer = HomeWriter::open_before_start(home.dir, 1024)?;
        let review = home.retirement()?;
        home.retire_as(
            &mut writer,
            &review,
            Keep::Main,
            &acceptance(&review),
            &[HOME_START],
        )?;
        let completed = home.pin()?.unwrap().digest;
        let evidence = archived(&home, staged.as_ref().unwrap_or(&completed))?;
        let saved = &evidence["review"];
        assert_eq!(saved["pin"], json!(pin));
        assert_eq!(saved["witness"], json!(witness));
        assert_eq!(
            saved["main"]["unmatched"],
            json!([
                {"id":"hub","mark":"unreadable mark","owner":{"owner":"hub","generation":1,"deleted":false}},
                {"id":"lone","mark":"old mark","owner":null},
                {"id":"missing","mark":null,"owner":null},
                {"id":"orphan","mark":null,"owner":{"owner":"actor","generation":1,"deleted":false}},
                {"id":"wrong","mark":r#"{"state":"moved","generation":7}"#,"owner":{"owner":"actor","generation":1,"deleted":false}}
            ])
        );
        assert_eq!(
            saved["ledger"]["handled"],
            json!({"main":11,"ledger":22,"auth":33})
        );
        assert!(
            saved["ledger"]["reason"]
                .as_str()
                .unwrap()
                .contains("sample")
        );
        assert!(
            saved["ledger"]["move_errors"]["sample"]
                .as_str()
                .unwrap()
                .contains("no rows")
        );
        let path = evidence["both_sides"].as_str().unwrap();
        let copy: Value = serde_json::from_slice(&fs::read(path)?)?;
        assert_eq!(copy["review"], *saved);
        assert!(record(&database(&home.dir.join("home.sqlite3"))?)?.is_none());
        assert!(matches!(home.decision(), Decision::Stop(_)));
    }
    Ok(())
}

#[test]
fn failed_retirement_evidence_leaves_the_pin_and_proof_untouched() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = fixture!(temp.path());
    let mut writer = disputed(&home)?;
    let review = home.retirement()?;
    let path = home.dir.join("before-choices");
    fs::write(&path, b"blocked")?;
    for ledger_failure in [false, true] {
        if ledger_failure {
            fs::remove_file(&path)?;
            writer.core::<Proof, _>(|tx| {
                tx.execute_batch(
                    "CREATE TRIGGER refuse_archive BEFORE INSERT ON core_start_retired
                    BEGIN SELECT RAISE(ABORT,'archive blocked'); END;",
                )?;
                Ok(())
            })?;
        }
        assert!(
            home.retire_as(
                &mut writer,
                &review,
                Keep::Main,
                &acceptance(&review),
                &[HOME_START]
            )
            .is_err()
        );
        assert_eq!(home.retirement()?, review);
        assert!(matches!(home.decision(), Decision::Stop(_)));
    }
    Ok(())
}
