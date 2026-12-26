use super::*;
use crate::store::Keep;

fn acceptance(review: &Retirement) -> String {
    review.shown().unwrap()["accept"].as_str().unwrap().into()
}

use crate::{
    actor_ledger::{RecoveryEvidence, Startup},
    file_origin::{DataFile, Origins, SNAPSHOT_ID, WITNESS, start_witness::Stamp},
    store::preferences::faults::KILL_AT,
};
use std::{os::unix::process::ExitStatusExt as _, process::Command};

struct Sample;
impl CoreTables for Sample {
    const NAME: &'static str = "sample";
    const STEPS: &'static [&'static str] = &["CREATE TABLE core_sample_moved(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),generation TEXT NOT NULL) STRICT;
    INSERT INTO core_sample_moved VALUES(1,'first');"];
}

fn compared() -> BTreeMap<String, String> {
    BTreeMap::from([("sample".into(), "first".into())])
}

fn observe(home: &Home<'_>, initial: bool) -> Result<Origins> {
    let origins = Origins::default();
    origins.locate(home.dir.into());
    if initial {
        origins.observe_main(home.main);
        Connection::open(home.main)?.execute_batch(
            "CREATE TABLE sessions(id TEXT PRIMARY KEY);
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);",
        )?;
    }
    let mut auth = Connection::open(home.auth)?;
    if initial {
        auth.execute_batch(
            "CREATE TABLE auth_file(id INTEGER PRIMARY KEY,format INTEGER,move_id TEXT NOT NULL);
        INSERT INTO auth_file VALUES(1,1,'auth');",
        )?;
    }
    let tx = auth.transaction()?;
    let observation = origins.observe_auth(&tx, initial)?;
    tx.commit()?;
    origins.committed(DataFile::Auth, observation);
    Ok(origins)
}

fn setup(home: &Home<'_>) -> Result<HomeWriter> {
    fs::create_dir(home.dir)?;
    fs::write(
        home.floor,
        format!(r#"{{"schema":1,"readerSchema":{HOME_START}}}"#),
    )?;
    let origins = observe(home, true)?;
    let mut writer = HomeWriter::open_observed(
        home.dir,
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
        Some(&origins),
    )?;
    writer.install_core::<crate::session_rows::SessionTables>()?;
    writer.install_core::<Sample>()?;
    Ok(writer)
}

macro_rules! fixture {
    ($root:expr) => {
        Home {
            dir: &$root.join("home"),
            id: "test",
            floor: &$root.join("floor"),
            auth: &$root.join("auth.sqlite3"),
            main: &$root.join("main.sqlite"),
            domains: &["sample"],
        }
    };
}

impl Home<'_> {
    fn decision(&self) -> Decision {
        self.inspect_as(Some(1), false, HOME_START)
    }
    fn close(&self, writer: &mut HomeWriter) -> Result<()> {
        self.seal_as(writer, 1, "one", &compared(), &[HOME_START])
    }
    fn plan(&self) -> Recovery {
        let Decision::Open(plan) = self.decision() else {
            panic!("admission failed")
        };
        plan
    }
}

#[test]
fn decision_cases() {
    let stamp = Stamp {
        count: 3,
        run: "a".into(),
        restored: 2,
    };
    let files = Files {
        main: stamp.clone(),
        auth: stamp.clone(),
        ledger: stamp,
        auth_move: "auth".into(),
    };
    let valid = Evidence {
        record: Record {
            home: "test".into(),
            generation: "one".into(),
            minimum: HOME_START,
            epoch: 4,
            previous_pin: None,
            sessions: BTreeMap::new(),
            moves: compared(),
            files: files.clone(),
        },
        sessions_match: true,
        pinned: true,
        floor: HOME_START,
        reader: HOME_START,
        ledger_reader: HOME_START,
        epoch: 5,
        recorded_epoch: 5,
        files,
        moved: compared(),
    };
    let decide = |e: &Evidence| rules::decide("test", false, false, Some(e));
    assert!(matches!(decide(&valid), Decision::Open(_)));
    type Change = fn(&mut Evidence);
    let cases: &[(&str, Change)] = &[
        ("identity", |e| e.record.home.clear()),
        ("no generation", |e| e.record.generation.clear()),
        ("missing pin", |e| e.pinned = false),
        ("old host", |e| e.floor -= 1),
        ("old ledger", |e| e.ledger_reader -= 1),
        ("old release", |e| e.reader -= 1),
        ("other generation", |e| {
            e.moved.get_mut("sample").unwrap().push('2')
        }),
        ("incomplete", |e| e.moved.clear()),
        ("empty", |e| {
            e.moved.clear();
            e.record.moves.clear()
        }),
        ("older pair", |e| {
            e.epoch = 1;
            e.recorded_epoch = 1
        }),
        ("older epoch", |e| e.recorded_epoch -= 1),
        ("older file", |e| e.files.ledger.count -= 1),
        ("older restore", |e| e.files.auth.restored -= 1),
        ("same count different run", |e| e.files.ledger.run.push('b')),
        ("other auth", |e| e.files.auth_move.clear()),
        ("Main reopened", |e| e.files.main.count += 1),
    ];
    for (name, change) in cases {
        let mut changed = valid.clone();
        change(&mut changed);
        assert!(matches!(decide(&changed), Decision::Stop(_)), "{name}");
    }
    for (request, empty) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_eq!(
            rules::decide("test", request, empty, None) == Decision::Fresh,
            request && empty
        );
    }
}

#[test]
fn closure_and_return_reject_stale_copies() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = fixture!(temp.path());
    fs::create_dir(home.dir)?;
    assert_eq!(home.inspect_as(None, true, HOME_START), Decision::Fresh);
    assert!(matches!(home.decision(), Decision::Stop(_)));
    fs::remove_dir(home.dir)?;
    let mut writer = setup(&home)?;
    assert!(matches!(
        home.inspect_as(None, true, HOME_START),
        Decision::Stop(_)
    ));
    assert!(home.seal(&mut writer, 1, "one", &compared()).is_err());
    assert!(
        home.seal_as(&mut writer, 1, "one", &BTreeMap::new(), &[HOME_START])
            .is_err()
    );
    let main = home.main;
    let old = temp.path().join("old");
    home.close(&mut writer)?;
    fs::rename(main, &old)?;
    home.plan();
    assert!(!main.exists());
    assert!(matches!(home.inspect(Some(1), false), Decision::Stop(_)));
    assert!(matches!(
        home.inspect_as(None, false, HOME_START),
        Decision::Stop(_)
    ));
    let ledger = home.dir.join("home.sqlite3");
    let snapshot = temp.path().join("snapshot");
    drop(writer);
    fs::copy(&ledger, &snapshot)?;
    let mut writer = HomeWriter::open_before_start(home.dir, 1024)?;
    assert!(
        home.withdraw_as(&mut writer, "wrong", &[HOME_START])
            .is_err()
    );
    fs::copy(&old, main)?;
    home.withdraw_as(&mut writer, "one", &[HOME_START])?;
    assert!(home.close(&mut writer).is_err());
    assert!(matches!(home.decision(), Decision::Stop(_)));
    home.seal_as(&mut writer, 1, "two", &compared(), &[HOME_START])?;
    assert_eq!(home.plan().generation, "two");
    drop(writer);
    fs::copy(old, main)?;
    fs::copy(snapshot, ledger)?;
    assert!(matches!(home.decision(), Decision::Stop(_)));
    Ok(())
}

const JOURNAL: Journal<'static> = Journal {
    controller: &["session:b", "session:a"],
    deleted: &["a", "c"],
    revoked: &[("device", 5)],
};

fn restore(home: &Home<'_>) -> Result<()> {
    Connection::open(home.auth)?.pragma_update(None, "application_id", SNAPSHOT_ID)?;
    assert!(matches!(home.decision(), Decision::Stop(_)));
    observe(home, false)?;
    Ok(())
}

#[test]
fn restored_access_and_machine_history_precede_jobs() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = fixture!(temp.path());
    let mut writer = setup(&home)?;
    home.close(&mut writer)?;
    let stale = home.plan();
    restore(&home)?;
    assert!(
        stale
            .before_jobs(&home, &mut writer, &JOURNAL, |_| panic!())
            .is_err()
    );
    let plan = home.plan();
    let epochs = plan.epochs;
    assert!(epochs.auth > 0);
    assert!(
        plan.before_jobs(&home, &mut writer, &JOURNAL, |step| {
            ensure!(step != Step::ReconcileRestores(epochs), "interrupted");
            Ok(())
        })
        .is_err()
    );
    for expected in [
        vec![
            Step::HoldRemoteSessions,
            Step::EndAdminAccess(epochs),
            Step::ReconcileRestores(epochs),
        ],
        vec![Step::HoldRemoteSessions],
    ] {
        let mut seen = vec![];
        plan.before_jobs(&home, &mut writer, &JOURNAL, |step| {
            seen.push(step);
            Ok(())
        })?;
        assert_eq!(seen, expected);
    }
    let db = database(&home.dir.join("home.sqlite3"))?;
    let ids: String = db.query_row(
        "SELECT group_concat(actor,',' ORDER BY actor) FROM deleted",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(ids, "session:a,session:b,session:c");
    assert_eq!(
        db.query_row(
            "SELECT generation FROM revoked WHERE device='device'",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        5
    );
    fs::remove_file(home.dir.join(WITNESS))?;
    assert!(matches!(home.decision(), Decision::Stop(_)));
    Ok(())
}

const DIR: &str = "MATRIX_TEST_PROOF_DIR";

#[test]
#[ignore = "subprocess of kill_boundaries"]
fn child() -> Result<()> {
    let Some(root) = std::env::var_os(DIR) else {
        return Ok(());
    };
    let home = fixture!(Path::new(&root));
    if home.dir.join("disputed").exists() {
        let mut writer = HomeWriter::open_before_start(home.dir, 1024)?;
        let review = home.retirement()?;
        return home.retire_as(
            &mut writer,
            &review,
            Keep::Main,
            &acceptance(&review),
            &[HOME_START],
        );
    }
    let mut writer = setup(&home)?;
    home.close(&mut writer)?;
    restore(&home)?;
    home.plan()
        .before_jobs(&home, &mut writer, &JOURNAL, |_| Ok(()))?;
    if std::env::var(KILL_AT)?.contains("retirement") {
        let review = home.retirement()?;
        fs::write(home.dir.join("review"), serde_json::to_vec(&review)?)?;
        return home.retire_as(
            &mut writer,
            &review,
            Keep::Home,
            &acceptance(&review),
            &[HOME_START],
        );
    }
    home.withdraw_as(&mut writer, "one", &[HOME_START])
}

#[test]
fn kill_boundaries() -> Result<()> {
    for (stage, points) in [
        (
            "retire",
            &[
                "before retirement pin",
                "after retirement pin",
                "before retirement commit",
                "after retirement commit",
            ][..],
        ),
        (
            "seal",
            &[
                "proof installed",
                "before proof commit",
                "after proof commit",
                "proof published",
            ][..],
        ),
        (
            "recovery",
            &[
                "sessions held",
                "journals replayed",
                "admin access ended",
                "restores reconciled",
                "before recovery commit",
                "after recovery commit",
            ][..],
        ),
        (
            "return",
            &[
                "before withdrawing pin",
                "after withdrawing pin",
                "before withdrawal commit",
                "after withdrawal commit",
            ][..],
        ),
    ] {
        for &point in points {
            let temp = tempfile::tempdir()?;
            let home = fixture!(temp.path());
            let test = format!("{}::child", module_path!().split_once("::").unwrap().1);
            let status = Command::new(std::env::current_exe()?)
                .args([&test, "--exact", "--ignored"])
                .env(DIR, temp.path())
                .env(KILL_AT, point)
                .status()?;
            assert_eq!(status.signal(), Some(9), "{point}");
            let open = point == "before retirement pin"
                || stage == "recovery"
                || matches!(point, "proof published" | "before withdrawing pin");
            assert_eq!(
                matches!(home.decision(), Decision::Open(_)),
                open,
                "{point}"
            );
            let mut writer = HomeWriter::open_before_start(home.dir, 1024)?;
            if stage == "retire" {
                let review = serde_json::from_slice(&fs::read(home.dir.join("review"))?)?;
                if !open {
                    assert!(home.close(&mut writer).is_err());
                }
                home.retire_as(
                    &mut writer,
                    &review,
                    Keep::Home,
                    &acceptance(&review),
                    &[HOME_START],
                )?;
                assert!(matches!(home.decision(), Decision::Stop(_)));
                home.seal_as(&mut writer, 1, "two", &compared(), &[HOME_START])?;
                assert_eq!(home.plan().generation, "two");
            } else if stage == "return" {
                if !open {
                    assert!(home.close(&mut writer).is_err());
                }
                home.withdraw_as(&mut writer, "one", &[HOME_START])?;
                assert!(matches!(home.decision(), Decision::Stop(_)));
            } else {
                home.close(&mut writer)?;
                let mut ended = false;
                home.plan()
                    .before_jobs(&home, &mut writer, &JOURNAL, |step| {
                        ended |= matches!(step, Step::EndAdminAccess(_));
                        Ok(())
                    })?;
                if stage == "recovery" {
                    assert_eq!(ended, point != "after recovery commit", "{point}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn lost_witness_and_preclosure_restore_require_review_and_recomparison() -> Result<()> {
    for lost in [false, true] {
        let temp = tempfile::tempdir()?;
        let home = fixture!(temp.path());
        let ledger = home.dir.join("home.sqlite3");
        let before = temp.path().join("before");
        drop(setup(&home)?);
        fs::copy(&ledger, &before)?;
        let mut writer = HomeWriter::open_before_start(home.dir, 1024)?;
        home.close(&mut writer)?;
        let stale = home.retirement()?;
        drop(writer);
        if lost {
            fs::remove_file(home.dir.join(WITNESS))?;
        } else {
            fs::copy(before, &ledger)?;
        }
        assert!(matches!(home.decision(), Decision::Stop(_)));
        let mut writer = HomeWriter::open_before_start(home.dir, 1024)?;
        assert!(
            home.retire_as(
                &mut writer,
                &stale,
                Keep::Main,
                &acceptance(&stale),
                &[HOME_START]
            )
            .is_err()
        );
        let review = home.retirement()?;
        let shown = review.shown()?;
        assert_eq!(shown["main"]["rows"]["remaining"], 0);
        assert_eq!(shown["home"]["rows"]["moves"]["sample"], "first");
        assert_eq!(shown["home"]["refused"].is_string(), !lost);
        let accept = acceptance(&review);
        assert!(
            home.retire_as(
                &mut writer,
                &review,
                Keep::Main,
                &acceptance(&stale),
                &[HOME_START]
            )
            .is_err()
        );
        if !lost {
            assert!(
                home.retire_as(&mut writer, &review, Keep::Home, &accept, &[HOME_START])
                    .is_err()
            );
        }
        let keep = if lost { Keep::Home } else { Keep::Main };
        home.retire_as(&mut writer, &review, keep, &accept, &[HOME_START])?;
        home.retire_as(&mut writer, &review, keep, &accept, &[HOME_START])?;
        assert!(matches!(home.decision(), Decision::Stop(_)));
        if lost {
            assert!(
                home.seal_as(&mut writer, 1, "two", &compared(), &[HOME_START])
                    .is_err()
            );
        }
        drop(writer);
        // Rehearse on the controlled recovery copy with the normal origin protocol.
        let origins = observe(&home, false)?;
        origins.observe_main(home.main);
        Connection::open(&ledger)?.pragma_update(None, "application_id", SNAPSHOT_ID)?;
        let mut writer = HomeWriter::open_observed(
            home.dir,
            10,
            1024,
            Startup::Restore { epoch_floor: 1 },
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
            Some(&origins),
        )?;
        assert!(matches!(
            home.inspect_as(Some(2), false, HOME_START),
            Decision::Stop(_)
        ));
        if lost {
            writer.core::<Sample, _>(|tx| {
                tx.execute("UPDATE core_sample_moved SET generation='other'", [])?;
                Ok(())
            })?;
            let changed = home.move_generations()?;
            assert!(
                home.seal_as(&mut writer, 2, "two", &changed, &[HOME_START])
                    .is_err()
            );
            writer.core::<Sample, _>(|tx| {
                tx.execute("UPDATE core_sample_moved SET generation='first'", [])?;
                Ok(())
            })?;
        }
        home.seal_as(&mut writer, 2, "two", &compared(), &[HOME_START])?;
        let Decision::Open(plan) = home.inspect_as(Some(2), false, HOME_START) else {
            panic!("refused new closure")
        };
        assert!(plan.epochs.ledger > 0);
    }
    Ok(())
}

struct Legacy;
impl CoreTables for Legacy {
    const NAME: &'static str = "receipts";
    const STEPS: &'static [&'static str] = &["CREATE TABLE core_receipts_moved(
    singleton INTEGER PRIMARY KEY, receipts INTEGER, left_receipts INTEGER, at_ms INTEGER);
    INSERT INTO core_receipts_moved VALUES(1,1,0,123);"];
}

#[test]
fn single_move_and_every_session_must_be_proven() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut home = fixture!(temp.path());
    let mut writer = setup(&home)?;
    writer.install_core::<Legacy>()?;
    assert!(home.close(&mut writer).is_err());
    home.domains = &["sample", "receipts"];
    let moves = home.move_generations()?;
    assert_eq!(moves["receipts"], "installed:123");
    let main = Connection::open(home.main)?;
    main.execute("INSERT INTO sessions VALUES('test'),('second')", [])?;
    main.execute(
        "INSERT INTO settings VALUES('session_ledger:session:second','broken')",
        [],
    )?;
    let seal = |writer: &mut HomeWriter| home.seal_as(writer, 1, "one", &moves, &[HOME_START]);
    assert!(
        seal(&mut writer)
            .unwrap_err()
            .to_string()
            .contains("matching actor (2)")
    );
    main.execute("DELETE FROM sessions WHERE id='second'", [])?;
    main.execute("DELETE FROM settings", [])?;
    assert!(
        seal(&mut writer)
            .unwrap_err()
            .to_string()
            .contains("matching actor (1)")
    );
    writer.core::<crate::session_rows::SessionTables, _>(|tx| {
        crate::session_rows::take(tx, "test")
    })?;
    assert!(seal(&mut writer).is_err());
    main.execute(
        "INSERT INTO settings VALUES('session_ledger:session:test',?)",
        [r#"{"state":"moved","generation":2}"#],
    )?;
    assert!(seal(&mut writer).is_err());
    main.execute(
        "UPDATE settings SET value=?",
        [r#"{"state":"moved","generation":1}"#],
    )?;
    seal(&mut writer)?;
    seal(&mut writer)?;
    home.plan();
    let ledger = database(&home.dir.join("home.sqlite3"))?;
    let generation: String = ledger.query_row(
        "SELECT generation FROM core_start_legacy WHERE domain='receipts' AND at_ms=123",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(generation.len(), 32);
    assert_eq!(
        record(&ledger)?.unwrap().0.moves["receipts"],
        format!("123:{generation}")
    );
    writer.core::<Proof, _>(|tx| {
        tx.execute("UPDATE core_start_legacy SET generation='different'", [])?;
        Ok(())
    })?;
    assert!(matches!(home.decision(), Decision::Stop(_)));
    writer.core::<Proof, _>(|tx| {
        tx.execute("UPDATE core_start_legacy SET generation=?", [generation])?;
        Ok(())
    })?;
    home.plan();
    writer.core::<Legacy, _>(|tx| {
        tx.execute("UPDATE core_receipts_moved SET at_ms=124", [])?;
        Ok(())
    })?;
    assert!(matches!(home.decision(), Decision::Stop(_)));
    writer.core::<Legacy, _>(|tx| {
        tx.execute("UPDATE core_receipts_moved SET at_ms=123", [])?;
        Ok(())
    })?;
    writer.core::<crate::session_rows::SessionTables, _>(|tx| {
        crate::session_rows::give_back(tx, "test")
    })?;
    assert!(matches!(home.decision(), Decision::Stop(_)));
    Ok(())
}

mod evidence;
