use super::super::choice_tests::{self, Case, fill, kept, move_there, start};
use super::*;
use crate::{
    session_rows::SessionTables,
    store::ledger_place::{
        Keep,
        choice_tests::{back_up, put_back},
    },
};

fn context(id: &str, state: &str) -> String {
    json!({"revision":1,"applied_revision":1,"future_field":true,
        "delivery":{"operation":"x","session_id":id,"fingerprint":"f","state":state},
        "injection":{"cmid":"context-x","sources":[]}})
    .to_string()
}

const CASE: Case<ContextTables> = Case {
    main: |store, id| {
        Box::pin(async move {
            let fork = json!({"source_session_id":"source","source_agent_session_id":"thread",
            "operation":id,"state":"forked","extra":2});
            let (_, pool) = store.by_session::<ContextTables>()?;
            let mut db = sql::acquire(pool).await?;
            ContextTables::write_main(
                &mut db,
                id,
                &Stored {
                    fork: Some(fork.to_string()),
                    context: Some(context(id, "unknown")),
                },
            )
            .await
        })
    },
    ends: |store, id| {
        Box::pin(async move {
            let (_, pool) = store.by_session::<ContextTables>()?;
            sql::query("UPDATE settings SET value=$2 WHERE key='session_context:'||$1")
                .bind(id)
                .bind(context(id, "accepted"))
                .execute(pool)
                .await?;
            Ok(())
        })
    },
    later: |tx, id| {
        tx.execute(
            "UPDATE core_session_context_rows SET context=? WHERE session=?",
            params![context(id, "preparing"), id],
        )?;
        Ok(())
    },
    also_reads: &[],
    with: || (),
};

#[tokio::test]
async fn a_session_can_always_be_chosen() {
    choice_tests::a_session_can_always_be_chosen(&CASE).await;
}

#[tokio::test]
async fn either_choice_keeps_a_lost_reply_held() -> Result<()> {
    for keep in [Keep::Main, Keep::Home] {
        for restore_main in [true, false] {
            let tmp = tempfile::tempdir()?;
            let dir = tmp.path();
            let (store, ledger) = start(dir).await;
            fill(&CASE, &store, "s").await;
            assert!(
                move_there::<ContextTables>(&store, dir, "s", true)
                    .await
                    .is_err()
            );
            let before = dir.join("before.sqlite");
            if restore_main {
                back_up(&store, &before).await;
            }
            (CASE.ends)(&store, "s").await?;
            move_there::<ContextTables>(&store, dir, "s", true).await?;
            if !restore_main {
                {
                    let stay = store.sessions_stay().await;
                    let here = stay.side_of::<ContextTables>("s").await?.unwrap();
                    here.change(CASE.later).await?;
                }
                assert!(
                    move_there::<ContextTables>(&store, dir, "s", false)
                        .await
                        .is_err()
                );
                Connection::open(dir.join("home/home.sqlite3"))?
                    .execute("VACUUM INTO ?", [before.to_str().unwrap()])?;
                let stay = store.sessions_stay().await;
                let here = stay.side_of::<ContextTables>("s").await?.unwrap();
                here.change(|tx, id| {
                    tx.execute(
                        "UPDATE core_session_context_rows SET context=? WHERE session=?",
                        params![context(id, "accepted"), id],
                    )?;
                    Ok(())
                })
                .await?;
            }
            drop((store, ledger));
            let file = if restore_main {
                "main.sqlite"
            } else {
                "home/home.sqlite3"
            };
            put_back(&before, &dir.join(file));
            let (store, ledger) = start(dir).await;
            if !restore_main {
                record_restore(&ledger).await?;
            }
            assert_eq!(store.recover_sessions::<ContextTables>().await?.len(), 1);
            let shown = store
                .session_doubt::<ContextTables>("s", &())
                .await?
                .unwrap();
            store
                .choose_session::<ContextTables>("s", keep, shown["accept"].as_str().unwrap(), &())
                .await?;
            let rows = kept::<ContextTables>(&store, "s").await;
            let held = value(rows.context.as_deref())?;
            assert_eq!(held["delivery"]["state"], "unknown");
            assert_eq!(held["delivery"]["operation"], "x");
            assert_eq!(held["future_field"], true);
            assert!(held["injection"].is_null());
            assert_eq!(held["held_injection"]["cmid"], "context-x");
            assert!(ContextTables::is_over(&rows).is_err());
        }
    }
    Ok(())
}

#[tokio::test]
async fn either_choice_preserves_cancelled_words_beside_an_uncertain_delivery() -> Result<()> {
    let returned = json!({"source_session_id":"source","text":"My unsent words\n第二行",
        "content":[{"type":"text","text":"My unsent words"},{"type":"image","id":"picture"}]});
    for keep in [Keep::Main, Keep::Home] {
        for cancelled_in_main in [true, false] {
            let tmp = tempfile::tempdir()?;
            let dir = tmp.path();
            let (store, ledger) = start(dir).await;
            fill(&CASE, &store, "s").await;
            let backup = dir.join("before.sqlite");
            if !cancelled_in_main {
                back_up(&store, &backup).await;
            }
            let mut rows = kept::<ContextTables>(&store, "s").await;
            rows.context = Some(
                json!({"revision":2,"applied_revision":2,
                "delivery":{"operation":"cancelled-op","state":"cancelled",
                    "session_id":"s","fingerprint":"old","returned":returned}})
                .to_string(),
            );
            {
                let (_, pool) = store.by_session::<ContextTables>()?;
                let mut db = sql::acquire(pool).await?;
                ContextTables::write_main(&mut db, "s", &rows).await?;
            }
            move_there::<ContextTables>(&store, dir, "s", true).await?;
            if cancelled_in_main {
                let stay = store.sessions_stay().await;
                let here = stay.side_of::<ContextTables>("s").await?.unwrap();
                here.change(CASE.later).await?;
            }
            drop((store, ledger));
            if !cancelled_in_main {
                put_back(&backup, &dir.join("main.sqlite"));
            }
            let (store, ledger) = start(dir).await;
            if cancelled_in_main {
                record_restore(&ledger).await?;
            }
            assert_eq!(store.recover_sessions::<ContextTables>().await?.len(), 1);
            let shown = store
                .session_doubt::<ContextTables>("s", &())
                .await?
                .unwrap();
            let side = if cancelled_in_main { "main" } else { "home" };
            assert_eq!(
                shown[side]["rows"]["returned_handoff"]["operation"],
                "cancelled-op"
            );
            for choice in ["main", "home"] {
                assert!(shown[choice]["loses"].as_array().unwrap().iter().any(
                    |row| row["returned_handoff"]["operation"] == "cancelled-op"
                        && row["returned_handoff"]["source_session_id"] == "source"
                        && row["preserved_as"] == "recovered_handoffs"
                ));
            }
            assert!(!shown.to_string().contains("My unsent words"));
            store
                .choose_session::<ContextTables>("s", keep, shown["accept"].as_str().unwrap(), &())
                .await?;
            drop((store, ledger));
            let (store, _ledger) = start(dir).await;
            assert!(store.recover_sessions::<ContextTables>().await?.is_empty());
            let rows = kept::<ContextTables>(&store, "s").await;
            let held = value(rows.context.as_deref())?;
            assert_eq!(
                held["recovered_handoffs"],
                json!([{"operation":"cancelled-op","returned":returned}])
            );
            assert_eq!(held["delivery"]["operation"], "x");
            assert_eq!(held["delivery"]["state"], "unknown");
            assert!(held["delivery"]["returned"].is_null());
            assert!(held["injection"].is_null());
            assert!(ContextTables::is_over(&rows).is_err());
            let again = ContextTables::join(rows.clone(), Some(&rows), &())?;
            assert_eq!(again, rows);
        }
    }
    Ok(())
}

async fn record_restore(ledger: &Ledger) -> Result<()> {
    ledger.install_core::<SessionTables>()?;
    ledger
        .core::<SessionTables, _>(WriteClass::Control, |tx| {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS file_restores(epoch INTEGER PRIMARY KEY);
                          INSERT INTO file_restores VALUES(4);",
            )?;
            Ok(())
        })
        .await?;
    Ok(())
}

#[tokio::test]
async fn doubt_holds_only_fork_keys_of_that_destination_on_either_side() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let (store, _ledger) = start(dir).await;
    for id in ["a", "b"] {
        fill(&CASE, &store, id).await;
        (CASE.ends)(&store, id).await?;
        move_there::<ContextTables>(&store, dir, id, true).await?;
    }
    // Model different receipts on the two sides of a restore. Main
    // still knows operation "a", while Home knows "other" for that ID.
    {
        let stay = store.sessions_stay().await;
        let here = stay.side_of::<ContextTables>("a").await?.unwrap();
        here.change(|tx, id| {
            tx.execute(
                "UPDATE core_session_context_rows SET fork=json_set(fork,'$.operation','other')
                 WHERE session=?",
                [id],
            )?;
            Ok(())
        })
        .await?;
    }
    store.change_mark::<ContextTables>("a", Some(DOUBT)).await?;
    let stay = store.sessions_stay().await;
    let (id, receipt) = stay.moved_fork("source", "b").await?.unwrap();
    assert_eq!(id, "b");
    assert_eq!(value(receipt.fork.as_deref())?["operation"], "b");
    assert!(stay.moved_fork("source", "missing").await?.is_none());
    assert!(stay.moved_fork("another-source", "a").await?.is_none());
    for op in ["a", "other"] {
        assert!(stay.moved_fork("source", op).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn fork_index_finds_only_the_destination_and_checks_its_ownership() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let (store, _ledger) = start(dir).await;
    assert!(
        store
            .sessions_stay()
            .await
            .moved_fork("source", "s")
            .await?
            .is_none()
    );
    fill(&CASE, &store, "s").await;
    (CASE.ends)(&store, "s").await?;
    let before = kept::<ContextTables>(&store, "s").await;
    move_there::<ContextTables>(&store, dir, "s", true).await?;
    {
        let stay = store.sessions_stay().await;
        assert!(stay.moved_fork("other", "s").await?.is_none());
        assert!(stay.moved_fork("source", "other").await?.is_none());
    }
    // A hold with no matching receipt affects neither hits nor misses.
    store.change_mark::<ContextTables>("a", Some(DOUBT)).await?;
    {
        let stay = store.sessions_stay().await;
        assert!(stay.session_context("a").await.is_err());
        assert_eq!(
            stay.moved_fork("source", "s").await?,
            Some(("s".into(), before))
        );
        assert!(stay.moved_fork("source", "missing").await?.is_none());
    }
    store.change_mark::<ContextTables>("s", Some(DOUBT)).await?;
    assert!(
        store
            .sessions_stay()
            .await
            .moved_fork("source", "s")
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_new_session_after_a_restore_can_move_restart_and_return() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let (store, ledger) = start(dir).await;
    record_restore(&ledger).await?;
    fill(&CASE, &store, "s").await;
    (CASE.ends)(&store, "s").await?;
    let before = kept::<ContextTables>(&store, "s").await;
    assert!(
        store
            .move_one_session::<ContextTables>("s", true, &dir.join("floor"), ledger_format::WRITES)
            .await
            .is_err()
    );
    move_there::<ContextTables>(&store, dir, "s", true).await?;
    drop((store, ledger));
    let (store, ledger) = start(dir).await;
    assert!(store.recover_sessions::<ContextTables>().await?.is_empty());
    {
        let stay = store.sessions_stay().await;
        let here = stay.session_context("s").await?.unwrap();
        assert_eq!(here.rows().await?, before);
        assert_eq!(stay.moved_fork("source", "s").await?.unwrap().1, before);
        assert!(stay.session_context("elsewhere").await?.is_none());
        // The copy can change after side_of returned. The handle checks
        // the connection used by each read and by a binding commit.
        let file = Connection::open(dir.join("home/home.sqlite3"))?;
        let live: i64 = file.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        file.pragma_update(None, "application_id", crate::file_origin::SNAPSHOT_ID)?;
        assert!(here.rows().await.is_err());
        assert!(stay.moved_fork("source", "s").await.is_err());
        assert!(stay.moved_fork("source", "missing").await.is_err());
        assert!(here.0.change(|_, _| Ok(())).await.is_err());
        let joined = ledger
            .core::<SessionTables, _>(WriteClass::Control, move |tx| here.within(tx))
            .await;
        assert!(joined.is_err());
        file.pragma_update(None, "application_id", live)?;
        let here = stay.session_context("s").await?.unwrap();
        assert_eq!(here.rows().await?, before);
    }
    assert!(
        store
            .execute_for_test("UPDATE settings SET value='null' WHERE key='session_context:s'")
            .await
            .is_err()
    );
    store
        .execute_for_test("DELETE FROM settings WHERE key='session_fork:s'")
        .await?;
    assert!(
        store
            .execute_for_test("INSERT INTO settings(key,value) VALUES('session_fork:s','null')")
            .await
            .is_err()
    );
    move_there::<ContextTables>(&store, dir, "s", false).await?;
    assert_eq!(kept::<ContextTables>(&store, "s").await, before);
    assert!(
        store
            .sessions_stay()
            .await
            .session_context("s")
            .await?
            .is_none()
    );
    Ok(())
}

#[test]
fn an_open_fork_or_revision_cannot_move() -> Result<()> {
    for state in ["staging", "pending"] {
        let rows=Stored{fork:Some(json!({"operation":"fork","source_session_id":"s","source_agent_session_id":"t","state":state}).to_string()),context:None};
        assert!(ContextTables::is_over(&rows).is_err());
        let joined = ContextTables::join(rows, None, &())?;
        assert_eq!(value(joined.fork.as_deref())?["state"], "refused");
    }
    let rows = Stored {
        fork: Some("null".into()),
        context: Some(json!({"revision":2,"applied_revision":1}).to_string()),
    };
    assert!(ContextTables::is_over(&rows).is_err());
    Ok(())
}

#[tokio::test]
async fn context_kill_child() -> Result<()> {
    let Some(dir) = std::env::var_os("CONTEXT_KILL_DIR") else {
        return Ok(());
    };
    let dir = Path::new(&dir);
    let (store, ledger) = start(dir).await;
    ledger.install_core::<SessionTables>()?;
    match std::env::var("CONTEXT_KILL_ACTION")?.as_str() {
        "move" => move_there::<ContextTables>(&store, dir, "s", true).await?,
        "return" => move_there::<ContextTables>(&store, dir, "s", false).await?,
        "purge" => {
            store.delete_session("s").await?;
            assert_eq!(store.purge_deleted(-1).await?, 1);
            faults::hit("after main session purge")?;
            store.forget_purged_session_rows().await?;
            faults::hit("after context cleanup")?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[tokio::test]
async fn move_return_and_purge_recover_from_each_kill() -> Result<()> {
    use std::os::unix::process::ExitStatusExt as _;
    for (action, points) in [
        (
            "move",
            &[
                "after the move is prepared",
                "after the mark",
                "before the ledger commit",
                "after the ledger commit",
                "after the end is noted",
            ][..],
        ),
        (
            "return",
            &[
                "before the main commit",
                "after the mark",
                "after the ledger commit",
                "before the ledger forgets",
            ][..],
        ),
        (
            "purge",
            &[
                "after main session purge",
                "inside context cleanup",
                "after context cleanup",
            ][..],
        ),
    ] {
        for point in points {
            let tmp = tempfile::tempdir()?;
            let dir = tmp.path();
            let (store, ledger) = start(dir).await;
            fill(&CASE, &store, "s").await;
            (CASE.ends)(&store, "s").await?;
            let before = kept::<ContextTables>(&store, "s").await;
            if action != "move" {
                move_there::<ContextTables>(&store, dir, "s", true).await?;
            }
            drop((store, ledger));
            let module = module_path!().split_once("::").unwrap().1;
            let status = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", &format!("{module}::context_kill_child")])
                .env("CONTEXT_KILL_DIR", dir)
                .env("CONTEXT_KILL_ACTION", action)
                .env(faults::KILL_AT, point)
                .status()?;
            assert_eq!(status.signal(), Some(libc::SIGKILL), "{action} {point}");
            let (store, ledger) = start(dir).await;
            ledger.install_core::<SessionTables>()?;
            assert!(store.recover_sessions::<ContextTables>().await?.is_empty());
            if action == "purge" {
                store.forget_purged_session_rows().await?;
                assert_eq!(store.forget_purged_session_rows().await?, 0);
                assert!(store.marked_sessions(ContextTables::NAME).await?.is_empty());
                assert!(
                    ledger
                        .read(|db| sessions(db, ContextTables::NAME))?
                        .is_empty()
                );
                assert!(ledger.read(|db| ContextTables::read(db, "s")).is_err());
                assert_eq!(kept::<ContextTables>(&store, "s").await, Stored::default());
            } else {
                assert_eq!(kept::<ContextTables>(&store, "s").await, before);
                move_there::<ContextTables>(&store, dir, "s", action == "move").await?;
                assert_eq!(kept::<ContextTables>(&store, "s").await, before);
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn state_receipts_join_the_owners_commit_in_both_directions() -> Result<()> {
    use crate::session_rows;
    use transfer::Settled;
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start(dir.path()).await;
    ledger.install_core::<SessionTables>()?;
    ledger.install_core::<ContextTables>()?;
    fill(&CASE, &store, "s").await;
    let pool = &store.sqlite().pool;
    let mut main = sql::begin(pool).await?;
    assert!(Settled::capture(&mut main, "s", 1).await.is_err());
    sql::rollback(main).await?;
    (CASE.ends)(&store, "s").await?;
    let mut main = sql::begin(pool).await?;
    let before = Arc::new(Settled::capture(&mut main, "s", 1).await?);
    sql::rollback(main).await?;
    for cut in [true, false] {
        let receipt = Arc::clone(&before);
        let result = ledger
            .core::<SessionTables, _>(WriteClass::Control, move |tx| {
                session_rows::take(tx, "s")?;
                receipt.take(tx)?;
                ensure!(!cut, "cut after receipt insert");
                Ok(())
            })
            .await;
        assert_eq!(result.is_err(), cut);
    }
    // A stale projection cannot certify return. Both keys must be rebuilt.
    let mut main = sql::immediate(pool, "stale projection").await?;
    ContextTables::purge_main(&mut main, "s").await?;
    sql::commit(main).await?;
    let export =
        || ledger.core::<SessionTables, _>(WriteClass::Control, |tx| Settled::export(tx, "s", 1));
    assert!(
        ledger
            .core::<SessionTables, _>(WriteClass::Control, |tx| Settled::export(tx, "s", 2))
            .await
            .is_err()
    );
    for cut in [true, false] {
        let copy = export().await?;
        assert_eq!(&copy, before.as_ref());
        let mut main = sql::immediate(pool, "test return").await?;
        copy.stage(&mut main).await?;
        sql::commit(main).await?;
        let mut main = sql::begin(pool).await?;
        let confirmed = copy.confirm(&mut main).await?;
        sql::rollback(main).await?;
        let result = ledger
            .core::<SessionTables, _>(WriteClass::Control, move |tx| {
                confirmed.leave(tx)?;
                session_rows::give_back(tx, "s")?;
                ensure!(!cut, "cut after return");
                Ok(())
            })
            .await;
        assert_eq!(result.is_err(), cut);
    }
    assert!(export().await.is_err());
    let mut main = sql::begin(pool).await?;
    assert_eq!(&Settled::capture(&mut main, "s", 1).await?, before.as_ref());
    Ok(())
}
