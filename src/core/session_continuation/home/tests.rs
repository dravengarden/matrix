use super::{moving::*, *};
use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
use crate::file_origin::{DataFile, Origins};
use crate::session_rows::SessionTables;
use serde_json::json;

mod recovery;

const AT: At<'static> = At {
    session: "s",
    owner: 1,
    generation: "next",
};
const FIRST: At<'static> = At {
    generation: "first",
    ..AT
};

fn writer(dir: &std::path::Path) -> HomeWriter {
    let mut writer = HomeWriter::open(
        dir,
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )
    .unwrap();
    writer.install_core::<SessionTables>().unwrap();
    writer.install_core::<Tables>().unwrap();
    writer
}

fn main_db(path: &std::path::Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL CHECK(json_valid(value)));
        INSERT INTO settings VALUES('session_context:s','{\"revision\":1,\"applied_revision\":1,\"extra\":2}');
        INSERT INTO settings VALUES('session_fork:s','{\"source_session_id\":\"a\",\"source_agent_session_id\":\"thread\",\"operation\":\"fork\",\"state\":\"forked\"}');")?;
    db.execute_batch(
        "CREATE TABLE sessions(id TEXT PRIMARY KEY);
        INSERT INTO sessions VALUES('s');",
    )?;
    db.execute_batch(include_str!(
        "../../../../migrations/sqlite/0132_session_purges.sql"
    ))?;
    Ok(db)
}

fn commit<T>(db: &mut Connection, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
    let tx = db.transaction()?;
    let answer = f(&tx)?;
    tx.commit()?;
    Ok(answer)
}

use rusqlite::Transaction;

fn initialize(w: &mut HomeWriter) -> Result<()> {
    w.core::<SessionTables, _>(|tx| {
        session_rows::take(tx, "s")?;
        seed(tx, FIRST, &observed(None, None))
    })
}

fn recover(w: &mut HomeWriter, main: &mut Connection) -> Result<Place> {
    moving::recover(w, main, &observed(None, None), "s")?.context("unexpected purge")
}

fn observed(main: Option<i64>, ledger: Option<i64>) -> Origins {
    let origins = Origins::default();
    origins.suppose(DataFile::Main, main);
    origins.suppose(DataFile::Ledger, ledger);
    origins
}

#[test]
fn every_commit_of_a_move_and_return_survives_a_restart() -> Result<()> {
    for stop in 0..=8 {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("main.db");
        {
            let mut w = writer(dir.path());
            let mut main = main_db(&path)?;
            initialize(&mut w)?;
            if stop >= 1 {
                commit(&mut main, |tx| {
                    begin(tx, AT, "first", &observed(None, None))
                })?;
            }
            if stop >= 2 {
                w.core::<SessionTables, _>(|tx| import(tx, &main, AT))?;
            }
            if stop >= 3 {
                assert_eq!(recover(&mut w, &mut main)?, Place::Actor);
            }
            if stop >= 4 {
                w.core::<SessionTables, _>(|tx| {
                    let rows = AT.read(tx)?;
                    assert_eq!(rows.fork()?.unwrap().state, ForkState::Forked);
                    assert_eq!(by_operation(tx, "a", "fork")?.unwrap().0, "s");
                    let mut context = rows.context()?;
                    context.revision = 2;
                    context.applied_revision = 2;
                    AT.change(tx, &rows, &context)?;
                    assert!(AT.change(tx, &rows, &context).is_err());
                    Ok(())
                })?;
            }
            if stop >= 5 {
                w.core::<SessionTables, _>(|tx| leave(tx, AT))?;
            }
            if stop >= 6 {
                w.core::<SessionTables, _>(|db| {
                    commit(&mut main, |tx| restore_context_rows(tx, db, AT, "back"))
                })?;
            }
            if stop >= 6 {
                assert!(
                    main.execute("DELETE FROM settings WHERE key='session_context:s'", [])
                        .is_err()
                );
            }
            if stop >= 7 {
                w.core::<SessionTables, _>(|tx| finish_return(tx, &main, AT))?;
            }
            if stop >= 8 {
                assert_eq!(recover(&mut w, &mut main)?, Place::Main);
            }
        }
        let mut main = Connection::open(&path)?;
        let mut w = writer(dir.path());
        for _ in 0..2 {
            let place = recover(&mut w, &mut main)?;
            let expected = if (2..7).contains(&stop) {
                Place::Actor
            } else {
                Place::Main
            };
            assert_eq!(place, expected, "step {stop}");
            let rows = if place == Place::Actor {
                w.core::<SessionTables, _>(|tx| AT.read(tx))?
            } else {
                main_rows(&main, "s")?
            };
            assert_eq!(rows.context()?.revision, if stop >= 4 { 2 } else { 1 });
            assert_eq!(rows.fork()?.unwrap().operation, "fork");
            assert_eq!(
                decode::<Value>(rows.context.as_deref())?.unwrap()["extra"],
                2
            );
        }
    }
    Ok(())
}

#[test]
fn empty_payload_still_needs_a_generation_and_an_old_store_is_refused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut w = writer(dir.path());
    let mut main = main_db(&dir.path().join("main"))?;
    main.execute("DELETE FROM settings", [])?;
    let mut old = main_db(&dir.path().join("old"))?;
    initialize(&mut w)?;
    commit(&mut main, |tx| {
        begin(tx, AT, "first", &observed(None, None))
    })?;
    assert!(
        w.core::<SessionTables, _>(|tx| take(tx, &main, AT, dir.path()))
            .is_err()
    );
    w.core::<SessionTables, _>(|tx| import(tx, &main, AT))?;
    assert!(recover(&mut w, &mut old).is_err());
    assert_eq!(recover(&mut w, &mut main)?, Place::Actor);
    w.core::<SessionTables, _>(|tx| {
        assert_eq!(AT.read(tx)?, Rows::default());
        assert!(FIRST.read(tx).is_err());
        assert!(At { owner: 2, ..AT }.read(tx).is_err());
        leave(tx, AT)
    })?;
    w.core::<SessionTables, _>(|db| {
        commit(&mut main, |tx| restore_context_rows(tx, db, AT, "back"))
    })?;
    w.core::<SessionTables, _>(|tx| finish_return(tx, &main, AT))?;
    let copy = dir.path().join("damaged");
    main.execute("VACUUM INTO ?", [copy.to_str().unwrap()])?;
    let mut damaged = Connection::open(copy)?;
    damaged.execute_batch(
        "DROP TRIGGER session_context_guard_INSERT;
        INSERT INTO settings VALUES('session_context:s','null');",
    )?;
    assert!(recover(&mut w, &mut damaged).is_err());
    assert!(recover(&mut w, &mut old).is_err());
    assert_eq!(recover(&mut w, &mut main)?, Place::Main);
    let again = At {
        generation: "third",
        ..AT
    };
    commit(&mut main, |tx| {
        begin(tx, again, "back", &observed(None, None))
    })?;
    w.core::<SessionTables, _>(|tx| import(tx, &main, again))?;
    assert_eq!(recover(&mut w, &mut main)?, Place::Actor);
    w.core::<SessionTables, _>(|tx| {
        tx.execute("DELETE FROM core_session_context_rows", [])?;
        Ok(())
    })?;
    assert!(recover(&mut w, &mut main).is_err());
    Ok(())
}

#[test]
fn fence_covers_renames_and_unsettled_receipts_never_move() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut w = writer(dir.path());
    let mut main = main_db(&dir.path().join("main"))?;
    initialize(&mut w)?;
    main.execute("DELETE FROM settings WHERE key='session_fork:s'", [])?;
    main.execute("INSERT INTO settings VALUES('other','null')", [])?;
    for value in [
        json!({"revision":1}),
        json!({"revision":0,"delivery":{
        "operation":"op","fingerprint":"x","session_id":"s","state":"unknown"}}),
        json!({}),
    ] {
        main.execute(
            "UPDATE settings SET value=? WHERE key='session_context:s'",
            [value.to_string()],
        )?;
        commit(&mut main, |tx| {
            begin(tx, AT, "first", &observed(None, None))
        })?;
        for sql in [
            "INSERT INTO settings VALUES('session_fork:s','null')",
            "DELETE FROM settings WHERE key='session_context:s'",
            "UPDATE settings SET value='null' WHERE key='session_context:s'",
            "UPDATE settings SET key='session_fork:s' WHERE key='other'",
            "UPDATE settings SET key='out' WHERE key='session_context:s'",
        ] {
            assert!(main.execute(sql, []).is_err(), "{sql}");
        }
        assert!(
            w.core::<SessionTables, _>(|tx| import(tx, &main, AT))
                .is_err()
        );
        assert_eq!(recover(&mut w, &mut main)?, Place::Main);
    }
    Ok(())
}

#[test]
fn renewal_joins_the_binding_commit_and_cannot_repeat_a_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut w = writer(dir.path());
    let mut main = main_db(&dir.path().join("main"))?;
    main.execute("DELETE FROM settings WHERE key='session_fork:s'", [])?;
    initialize(&mut w)?;
    commit(&mut main, |tx| {
        begin(tx, AT, "first", &observed(None, None))
    })?;
    w.core::<SessionTables, _>(|tx| import(tx, &main, AT))?;
    assert_eq!(recover(&mut w, &mut main)?, Place::Actor);
    let before = w.core::<SessionTables, _>(|tx| AT.read(tx))?;
    let mut renewal = Renewal {
        session: "s",
        cmid: "message",
        native: "thread",
        revision: 7,
        at_ms: 100,
        rollover: crate::context_rollover::Rollover {
            before: 10,
            idle_ms: 900,
            context_used: 80000,
            digest: Default::default(),
        },
    };
    let refused = w.core::<SessionTables, _>(|tx| {
        AT.renew(tx, &before, &renewal, |_, _, _| {
            anyhow::bail!("binding changed")
        })
    });
    assert!(refused.is_err());
    let mut marker = None;
    w.core::<SessionTables, _>(|tx| {
        assert_eq!(AT.read(tx)?, before);
        AT.renew(tx, &before, &renewal, |_, expected, row| {
            assert_eq!(expected.revision, 7);
            marker = Some(row);
            Ok(())
        })
    })?;
    drop(w);
    let mut w = writer(dir.path());
    w.core::<SessionTables, _>(|tx| {
        let mut log = vec![marker.unwrap()];
        assert!(AT.preamble(tx, &log, true)?.is_some());
        log.push(Envelope {
            session_id: "s".into(),
            seq: 11,
            cmid: None,
            event: crate::core::Event::Update {
                update: json!({"sessionUpdate":"agent_message_chunk"}),
            },
        });
        assert!(AT.preamble(tx, &log, true)?.is_none());
        let current = AT.read(tx)?;
        assert!(
            AT.renew(tx, &current, &renewal, |_, _, _| panic!(
                "repeated boundary"
            ))
            .is_err()
        );
        session_rows::prompt_leaves(
            tx,
            session_rows::PromptKey {
                session: "s",
                generation: 1,
                epoch: 1,
            },
            &session_rows::NewPrompt {
                item: "item",
                cmid: Some("message"),
                origin: "{}",
                sender: "{}",
                effect_id: "effect",
            },
            100,
        )?;
        renewal.rollover.before = 12;
        assert!(
            AT.renew(tx, &current, &renewal, |_, _, _| panic!(
                "repeated dispatch"
            ))
            .is_err()
        );
        assert_eq!(AT.read(tx)?, current);
        Ok(())
    })
}

#[test]
fn an_uncertain_context_delivery_has_no_dispatch_exception_after_restart() -> Result<()> {
    use crate::matrix_session_rules::session::Context as Gate;
    use crate::session_context::{Delivery, Injection};
    let dir = tempfile::tempdir()?;
    let mut main = main_db(&dir.path().join("main"))?;
    let mut w = writer(dir.path());
    initialize(&mut w)?;
    commit(&mut main, |tx| {
        begin(tx, AT, "first", &observed(None, None))
    })?;
    w.core::<SessionTables, _>(|tx| import(tx, &main, AT))?;
    assert_eq!(recover(&mut w, &mut main)?, Place::Actor);
    w.core::<SessionTables, _>(|tx| {
        let rows = AT.read(tx)?;
        let mut context = rows.context()?;
        context.injection = Some(Injection {
            cmid: "context-op".into(),
            sources: vec![],
            follows_first_prompt: true,
        });
        context.delivery = Some(Delivery {
            operation: "op".into(),
            session_id: "s".into(),
            state: "preparing".into(),
            ..Default::default()
        });
        AT.change(tx, &rows, &context)?;
        assert_eq!(
            AT.dispatch_context(tx, false, false)?,
            Gate::Held {
                except: Some("context-op".into())
            }
        );
        let rows = AT.read(tx)?;
        context.delivery.as_mut().unwrap().state = "unknown".into();
        AT.change(tx, &rows, &context)
    })?;
    drop(w);
    let mut w = writer(dir.path());
    w.core::<SessionTables, _>(|tx| {
        assert!(sessions_to_check(&main, tx)?.contains("s"));
        assert_eq!(
            AT.dispatch_context(tx, false, false)?,
            Gate::Held { except: None }
        );
        assert!(leave(tx, AT).is_err());
        assert!(session_rows::all_used(tx, "s")?.is_empty());
        Ok(())
    })
}
