use super::*;
use crate::store::preferences::faults;
use std::path::Path;

fn moved(dir: &Path) -> Result<(HomeWriter, Connection)> {
    let mut w = writer(dir);
    let mut main = main_db(&dir.join("main"))?;
    initialize(&mut w)?;
    commit(&mut main, |tx| {
        begin(tx, AT, "first", &observed(None, None))
    })?;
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
fn a_restore_on_either_side_stays_closed_even_with_matching_marks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut w, mut main) = moved(dir.path())?;
    for origins in [
        Origins::default(),
        observed(Some(4), None),
        observed(None, Some(7)),
    ] {
        assert!(moving::recover(&mut w, &mut main, &origins, "s").is_err());
    }
    w.core::<SessionTables, _>(|tx| {
        assert!(AT.read(tx)?.fork()?.is_some());
        assert!(session_rows::all_used(tx, "s")?.is_empty());
        Ok(())
    })
}

#[test]
fn recovery_replaces_the_old_delete_guard() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut w, mut main) = moved(dir.path())?;
    main.execute_batch(
        "CREATE TRIGGER session_context_guard_DELETE BEFORE DELETE ON settings
         BEGIN SELECT RAISE(ABORT,'old guard'); END;",
    )?;
    assert!(main.execute("DELETE FROM settings", []).is_err());
    assert_eq!(super::recover(&mut w, &mut main)?, Place::Actor);
    assert_eq!(main.execute("DELETE FROM settings", [])?, 2);
    Ok(())
}

#[test]
fn move_after_restore_survives_restart_but_a_later_restore_requires_review() -> Result<()> {
    for (main_epoch, ledger_epoch) in [(Some(4), None), (None, Some(7)), (Some(4), Some(7))] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("main");
        let origins = observed(main_epoch, ledger_epoch);
        {
            let mut w = writer(dir.path());
            let mut main = main_db(&path)?;
            w.core::<SessionTables, _>(|tx| {
                session_rows::take(tx, "s")?;
                seed(tx, FIRST, &origins)
            })?;
            assert_eq!(
                moving::recover(&mut w, &mut main, &origins, "s")?,
                Some(Place::Main)
            );
            commit(&mut main, |tx| begin(tx, AT, "first", &origins))?;
            w.core::<SessionTables, _>(|tx| import(tx, &main, AT))?;
            assert_eq!(
                moving::recover(&mut w, &mut main, &origins, "s")?,
                Some(Place::Actor)
            );
        }
        let mut w = writer(dir.path());
        let mut main = Connection::open(&path)?;
        let restart = observed(main_epoch, ledger_epoch);
        assert_eq!(
            moving::recover(&mut w, &mut main, &restart, "s")?,
            Some(Place::Actor)
        );
        for later in [
            observed(Some(5), ledger_epoch),
            observed(main_epoch, Some(8)),
        ] {
            assert!(moving::recover(&mut w, &mut main, &later, "s").is_err());
        }
        w.core::<SessionTables, _>(|tx| leave(tx, AT))?;
        w.core::<SessionTables, _>(|home| {
            commit(&mut main, |tx| restore_context_rows(tx, home, AT, "back"))
        })?;
        w.core::<SessionTables, _>(|tx| finish_return(tx, &main, AT))?;
        assert_eq!(
            moving::recover(&mut w, &mut main, &restart, "s")?,
            Some(Place::Main)
        );
        let again = At {
            generation: "again",
            ..AT
        };
        assert!(
            commit(&mut main, |tx| begin(
                tx,
                again,
                "back",
                &observed(Some(5), ledger_epoch)
            ))
            .is_err()
        );
        commit(&mut main, |tx| begin(tx, again, "back", &restart))?;
        w.core::<SessionTables, _>(|tx| import(tx, &main, again))?;
        assert_eq!(
            moving::recover(&mut w, &mut main, &restart, "s")?,
            Some(Place::Actor)
        );
    }
    Ok(())
}

#[test]
fn a_restore_between_witness_and_first_mark_cannot_be_adopted() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut w = writer(dir.path());
    let mut main = main_db(&dir.path().join("main"))?;
    initialize(&mut w)?;
    let later = observed(Some(4), None);
    commit(&mut main, |tx| begin(tx, AT, "first", &later))?;
    assert!(
        w.core::<SessionTables, _>(|tx| import(tx, &main, AT))
            .is_err()
    );
    assert!(moving::recover(&mut w, &mut main, &later, "s").is_err());
    assert!(super::recover(&mut w, &mut main).is_err());
    Ok(())
}
