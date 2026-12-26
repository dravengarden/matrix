use super::*;
use crate::store::preferences::faults;
use std::path::Path;

fn moved(dir: &Path) -> Result<(HomeWriter, Connection)> {
    let mut w = writer(dir);
    let mut main = main_db(&dir.join("main"))?;
    initialize(&mut w)?;
    commit(&mut main, |tx| begin(tx, AT, "first"))?;
    w.core::<SessionTables, _>(|tx| import(tx, &main, AT))?;
    assert_eq!(super::recover(&mut w, &mut main)?, Place::Actor);
    Ok((w, main))
}

#[test]
fn context_purge_child() -> Result<()> {
    let Some(dir) = std::env::var_os("CONTEXT_PURGE_TEST_DIR") else {
        return Ok(());
    };
    let path = Path::new(&dir);
    let mut w = writer(path);
    let mut main = Connection::open(path.join("main"))?;
    purge(&mut w, &mut main, "s")
}

#[test]
fn purge_of_a_moved_session_resumes_after_each_kill() -> Result<()> {
    use std::os::unix::process::ExitStatusExt as _;
    for point in [
        "inside context purge main",
        "after context purge main",
        "inside context purge ledger",
        "after context purge ledger",
    ] {
        let dir = tempfile::tempdir()?;
        {
            let (mut w, mut main) = moved(dir.path())?;
            assert!(purge(&mut w, &mut main, "s").is_err());
            assert!(
                main.execute(
                    "UPDATE settings SET value='null' WHERE key='session_context:s'",
                    []
                )
                .is_err()
            );
            assert_eq!(
                main.execute("DELETE FROM settings WHERE key='session_fork:s'", [])?,
                1
            );
            assert!(
                main.execute("INSERT INTO settings VALUES('session_fork:s','null')", [])
                    .is_err()
            );
            w.core::<SessionTables, _>(|tx| {
                assert!(AT.read(tx)?.fork()?.is_some());
                Ok(())
            })?;
            main.execute("DELETE FROM sessions WHERE id='s'", [])?;
        }
        let module = module_path!().split_once("::").unwrap().1;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", &format!("{module}::context_purge_child")])
            .env("CONTEXT_PURGE_TEST_DIR", dir.path())
            .env(faults::KILL_AT, point)
            .status()?;
        assert_eq!(status.signal(), Some(libc::SIGKILL), "{point}");
        let mut w = writer(dir.path());
        let mut main = Connection::open(dir.path().join("main"))?;
        assert_eq!(
            moving::recover(&mut w, &mut main, &observed(None, None), "s")?,
            None
        );
        purge(&mut w, &mut main, "s")?;
        assert_eq!(main_rows(&main, "s")?, Rows::default());
        w.core::<SessionTables, _>(|tx| {
            assert!(sessions_to_check(&main, tx)?.is_empty());
            assert!(by_operation(tx, "a", "fork")?.is_none());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn an_older_main_needs_a_generation_and_an_explicit_ledger_decision() -> Result<()> {
    use crate::matrix_session_rules::session::Context as Gate;
    let dir = tempfile::tempdir()?;
    let (mut w, _main) = moved(dir.path())?;
    let mut older = main_db(&dir.path().join("older"))?;
    w.core::<SessionTables, _>(|tx| {
        let rows = AT.read(tx)?;
        let mut context = rows.context()?;
        context.delivery = Some(crate::session_context::Delivery {
            operation: "op".into(),
            session_id: "s".into(),
            state: "unknown".into(),
            ..Default::default()
        });
        AT.change(tx, &rows, &context)
    })?;
    let origins = observed(Some(4), None);
    let pair = Epochs {
        main: Some(4),
        ledger: None,
    };
    assert!(moving::recover(&mut w, &mut older, &origins, "s").is_err());
    for (epochs, at) in [
        (
            Epochs {
                main: Some(3),
                ledger: None,
            },
            AT,
        ),
        (pair, FIRST),
    ] {
        assert!(
            acknowledge_restore(
                &mut w,
                &mut older,
                &origins,
                epochs,
                Place::Actor,
                at,
                dir.path()
            )
            .is_err()
        );
    }
    for _ in 0..2 {
        acknowledge_restore(
            &mut w,
            &mut older,
            &origins,
            pair,
            Place::Actor,
            AT,
            dir.path(),
        )?;
    }
    drop(w);
    let mut w = writer(dir.path());
    assert_eq!(
        moving::recover(&mut w, &mut older, &origins, "s")?,
        Some(Place::Actor)
    );
    w.core::<SessionTables, _>(|tx| {
        assert_eq!(
            AT.dispatch_context(tx, false, false)?,
            Gate::Held { except: None }
        );
        assert!(session_rows::all_used(tx, "s")?.is_empty());
        Ok(())
    })?;
    origins.suppose(DataFile::Main, Some(5));
    assert!(moving::recover(&mut w, &mut older, &origins, "s").is_err());
    Ok(())
}

#[test]
fn a_ledger_missing_its_row_requires_an_explicit_main_decision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut w, mut main) = moved(dir.path())?;
    let stored = main_rows(&main, "s")?;
    w.core::<SessionTables, _>(|tx| {
        tx.execute("DELETE FROM core_session_context_rows", [])?;
        Ok(())
    })?;
    let origins = observed(None, Some(7));
    let pair = Epochs {
        main: None,
        ledger: Some(7),
    };
    assert!(moving::recover(&mut w, &mut main, &origins, "s").is_err());
    assert!(
        acknowledge_restore(
            &mut w,
            &mut main,
            &origins,
            pair,
            Place::Actor,
            AT,
            dir.path()
        )
        .is_err()
    );
    assert!(
        acknowledge_restore(
            &mut w,
            &mut main,
            &origins,
            pair,
            Place::Main,
            FIRST,
            dir.path()
        )
        .is_err()
    );
    assert!(
        acknowledge_restore(
            &mut w,
            &mut main,
            &origins,
            pair,
            Place::Main,
            AT,
            dir.path()
        )
        .is_err()
    );
    decide(&mut w, &mut main, &origins, pair, Place::Main, AT, |_| {
        Ok(())
    })?;
    assert_eq!(
        moving::recover(&mut w, &mut main, &origins, "s")?,
        Some(Place::Main)
    );
    assert_eq!(main_rows(&main, "s")?, stored);
    assert!(
        acknowledge_restore(
            &mut w,
            &mut main,
            &origins,
            pair,
            Place::Actor,
            AT,
            dir.path()
        )
        .is_err()
    );
    origins.suppose(DataFile::Ledger, Some(8));
    assert!(moving::recover(&mut w, &mut main, &origins, "s").is_err());
    Ok(())
}
