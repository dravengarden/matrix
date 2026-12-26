use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    store::{fixtures::session, preferences::faults::KILL_AT},
};
use serde_json::json;
use std::{os::unix::process::ExitStatusExt as _, path::PathBuf};

struct Host {
    home: PathBuf,
    floor: PathBuf,
    store: Store,
    db: Connection,
    ledger: Ledger,
}

async fn store(file: &Path) -> Result<Store> {
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let store = Store::connect(&url, file.with_extension("artifacts")).await?;
    store.migrate().await?;
    Ok(store)
}

impl Host {
    async fn open(dir: &Path) -> Result<Self> {
        let home = dir.join("home");
        std::fs::create_dir_all(&home)?;
        let floor = dir.join("floor");
        std::fs::write(
            &floor,
            json!({"schema":1,"readerSchema":ledger_format::WIDGETS}).to_string(),
        )?;
        let main = dir.join("main.sqlite");
        let store = store(&main).await?;
        let db = Connection::open(main)?;
        let writer = HomeWriter::open(
            &home,
            10,
            1024,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )?;
        let ledger = Ledger::start(writer);
        ledger.install_core::<crate::session_rows::SessionTables>()?;
        Ok(Self {
            home,
            floor,
            store,
            db,
            ledger,
        })
    }

    async fn seed(&self) -> Result<()> {
        for id in ["a", "b"] {
            self.store.insert_session(&session(id)).await?;
        }
        self.db.execute_batch(
            r#"
            INSERT INTO session_widget_clears VALUES('a',3);
            INSERT INTO session_widgets VALUES
                ('a','one','w1',1,2,0,0,'{}',0,1),
                ('a','old','w2',2,3,1,1,'{}',2,4),
                ('b','old','w1',2,3,1,1,'{}',3,5);
            INSERT INTO session_widget_interactions VALUES
                ('a','one','c',1,'n','g','s','[ "yes" ]','yes',0,1,3,0),
                ('a','old','d',1,'n','g','s','["no"]','no',1,2,NULL,1);
        "#,
        )?;
        self.db.execute(
            "UPDATE session_widgets SET document=? WHERE widget_id='one'",
            [json!("a".repeat(5000)).to_string()],
        )?;
        Ok(())
    }

    async fn start(&self) -> Result<DomainPlace> {
        self.store.locate_widgets(&self.home, &self.ledger).await
    }
    async fn take(&self) -> Result<()> {
        self.store
            .move_widgets_as(
                &self.home,
                &self.ledger,
                &self.floor,
                &[ledger_format::WIDGETS],
            )
            .await
    }
    async fn back(&self) -> Result<()> {
        self.store.return_widgets(&self.ledger).await
    }

    async fn change(&self) -> Result<()> {
        self.ledger
            .core::<WidgetTables, _>(WriteClass::Control, |tx| {
                ensure!(home::settle(tx, "a", "c")?, "click disappeared");
                home::cleared(tx, "a", 4)?;
                home::forget(tx, "b")
            })
            .await
    }
}

#[tokio::test]
async fn widget_round_trip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    assert!(
        h.store
            .move_widgets(&h.home, &h.ledger, &h.floor)
            .await
            .is_err()
    );
    h.take().await?;
    for table in SESSION_TABLES {
        for stmt in [
            format!("UPDATE {table} SET session_id=session_id"),
            format!("INSERT INTO {table} SELECT * FROM {table}"),
        ] {
            let error = h.db.execute(&stmt, []).unwrap_err();
            assert!(
                error.to_string().contains("widgets have moved"),
                "{stmt}: {error}"
            );
        }
    }
    h.ledger.read(|db| {
        assert_eq!(home::undelivered(db, 0)?.len(), 1);
        assert!(home::deliverable(db, "a", 3, "c")?);
        assert!(home::widget(db, h.ledger.cas(), "b", "old")?.is_none());
        assert_eq!(
            home::widget(db, h.ledger.cas(), "a", "one")?
                .unwrap()
                .document,
            json!("a".repeat(5000))
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM core_objects WHERE domain='widgets'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        Ok(())
    })?;
    h.change().await?;
    h.back().await?;
    assert_eq!(h.start().await?, DomainPlace::Main);
    assert_eq!(
        h.db.query_row(
            "SELECT count(*) FROM session_widgets WHERE cleared",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        2
    );
    assert_eq!(
        h.db.query_row(
            "SELECT count(*) FROM session_widget_interactions WHERE delivery_settled",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        2
    );
    assert_eq!(
        h.ledger.read(|db| Ok(db.query_row(
            "SELECT count(*) FROM core_objects WHERE domain='widgets'",
            [],
            |r| r.get::<_, i64>(0)
        )?))?,
        0
    );
    h.take().await?;
    assert!(h.ledger.read(|db| home::undelivered(db, 0))?.is_empty());
    h.back().await
}

#[tokio::test]
async fn older_main_cannot_answer_even_after_an_empty_return() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.take().await?;
    h.back().await?;
    let copy = dir.path().join("old.sqlite");
    h.db.execute("VACUUM INTO ?", [copy.to_str().unwrap()])?;
    let old = store(&copy).await?;
    h.take().await?;
    assert!(old.locate_widgets(&h.home, &h.ledger).await.is_err());
    h.back().await?;
    assert!(old.locate_widgets(&h.home, &h.ledger).await.is_err());
    assert_eq!(old.place_of::<WidgetTables>().await, DomainPlace::Lost);
    Ok(())
}

const DIR: &str = "MATRIX_TEST_WIDGET_DIR";

#[tokio::test]
#[ignore = "killed by the crash test"]
async fn child() -> Result<()> {
    let Some(dir) = std::env::var_os(DIR) else {
        return Ok(());
    };
    let h = Host::open(Path::new(&dir)).await?;
    if h.start().await? == DomainPlace::Main {
        h.take().await
    } else {
        h.back().await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn widget_crashes_on_both_paths() -> Result<()> {
    for back in [false, true] {
        let before = if back {
            vec!["before the main commit", "after the main commit"]
        } else {
            vec![
                "before the mark",
                "between the first marks",
                "after the mark",
            ]
        };
        let points = before
            .into_iter()
            .chain(["before the ledger commit"])
            .map(|p| (p, false))
            .chain(
                [
                    "after the ledger commit",
                    "before the end is noted",
                    "between the last marks",
                    "after the end is noted",
                ]
                .map(|p| (p, true)),
            );
        for (point, committed) in points {
            let dir = tempfile::tempdir()?;
            let h = Host::open(dir.path()).await?;
            h.seed().await?;
            if back {
                h.take().await?;
                h.change().await?;
            }
            drop(h);
            let (_, module) = module_path!().split_once("::").unwrap();
            let status = std::process::Command::new(std::env::current_exe()?)
                .args([&format!("{module}::child"), "--exact", "--ignored"])
                .env(DIR, dir.path())
                .env(KILL_AT, point)
                .status()?;
            assert_eq!(status.signal(), Some(9), "{back} {point} {status}");
            let h = Host::open(dir.path()).await?;
            let there = back != committed;
            assert_eq!(
                h.start().await? == DomainPlace::Home,
                there,
                "{back} {point}"
            );
            if !there {
                h.take().await?;
            }
            h.back().await?;
            let generation: i64 =
                h.db.query_row("SELECT generation FROM session_widget_clears", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(generation, if back { 4 } else { 3 });
        }
    }
    Ok(())
}

#[tokio::test]
async fn purge_after_widget_move_removes_both_copies() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    h.take().await?;
    h.store.delete_session("a").await?;
    assert_eq!(h.store.purge_deleted(-1).await?, 1);
    assert_eq!(h.store.forget_purged_session_rows().await?, 1);
    assert_eq!(h.store.forget_purged_session_rows().await?, 0);
    for table in SESSION_TABLES {
        let sql = format!("SELECT count(*) FROM {table} WHERE session_id='a'");
        assert_eq!(
            h.db.query_row(&sql, [], |r| r.get::<_, i64>(0))?,
            0,
            "{table}"
        );
    }
    h.ledger.read(|db| {
        for table in ["sessions", "documents", "clicks"] {
            let sql = format!("SELECT count(*) FROM core_widgets_{table} WHERE session_id='a'");
            assert_eq!(
                db.query_row(&sql, [], |r| r.get::<_, i64>(0))?,
                0,
                "{table}"
            );
        }
        let held = "SELECT count(*) FROM core_objects WHERE domain='widgets'";
        assert_eq!(db.query_row(held, [], |r| r.get::<_, i64>(0))?, 0);
        Ok(())
    })?;
    h.back().await?;
    let left = "SELECT session_id FROM session_widgets";
    assert_eq!(h.db.query_row(left, [], |r| r.get::<_, String>(0))?, "b");
    Ok(())
}

#[tokio::test]
async fn widget_deletes_are_fenced_during_each_move() -> Result<()> {
    use crate::store::preferences::faults::meanwhile_at;
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    let probe = || {
        let path = dir.path().join("main.sqlite");
        move || {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
            for table in SESSION_TABLES {
                let stmt = format!("DELETE FROM {table} WHERE session_id='a'");
                let error = db.execute(&stmt, []).unwrap_err();
                assert!(
                    error.to_string().contains("widgets are moving"),
                    "{stmt}: {error}"
                );
            }
            let error = db
                .execute("DELETE FROM sessions WHERE id='a'", [])
                .unwrap_err();
            assert!(error.to_string().contains("widgets are moving"), "{error}");
        }
    };
    meanwhile_at("after the mark", probe(), h.take()).await?;
    meanwhile_at("after the main commit", probe(), h.back()).await?;
    Ok(())
}

#[tokio::test]
async fn widget_start_finishes_a_purge_only_with_a_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    h.take().await?;
    // The main commit survived, the ledger cleanup did not. For b simulate
    // the missing session of a restored copy, without evidence of a purge.
    h.db.execute_batch(
        "PRAGMA foreign_keys=ON;
        DELETE FROM sessions WHERE id IN ('a','b');
        DELETE FROM session_purges WHERE session_id='b';",
    )?;
    drop(h);
    let h = Host::open(dir.path()).await?;
    assert_eq!(h.start().await?, DomainPlace::Home);
    h.ledger.read(|db| {
        let sql = "SELECT group_concat(session_id) FROM core_widgets_documents";
        assert_eq!(db.query_row(sql, [], |r| r.get::<_, String>(0))?, "b");
        assert_eq!(home::generation(db, "a")?, 0);
        assert!(home::interaction(db, "a", "c")?.is_none());
        Ok(())
    })
}

#[tokio::test]
async fn old_restore_does_not_block_widget_moves() -> Result<()> {
    use crate::file_origin::{DataFile, SNAPSHOT_ID};
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    h.db.pragma_update(None, "application_id", SNAPSHOT_ID)?;
    h.store.observe_origin(h.home.clone()).await?;
    let epoch: i64 =
        h.db.query_row("SELECT max(epoch) FROM file_restores", [], |r| r.get(0))?;
    drop(h);
    let h = Host::open(dir.path()).await?;
    h.store.observe_origin(h.home.clone()).await?;
    assert!(
        !h.store
            .origins()
            .restored_since(DataFile::Main, Some(epoch))
    );
    h.take().await?;
    assert_eq!(h.start().await?, DomainPlace::Home);
    h.back().await?;
    assert_eq!(h.start().await?, DomainPlace::Main);
    Ok(())
}

/// Exercise the actual writes on a separate connection. Each probe rolls back,
/// including a permitted deletion of a stale session row after the move.
fn probe_widget_writes(db: &Connection, tables: &[&str], moving: bool) -> Result<()> {
    for table in tables {
        let tx = db.unchecked_transaction()?;
        for stmt in [
            format!("INSERT INTO {table} SELECT * FROM {table} LIMIT 1"),
            format!("UPDATE {table} SET session_id=session_id"),
        ] {
            let error = tx.execute(&stmt, []).unwrap_err();
            assert!(
                error.to_string().contains("widgets have moved"),
                "{stmt}: {error}"
            );
        }
        let stmt = format!("DELETE FROM {table}");
        if moving {
            let error = tx.execute(&stmt, []).unwrap_err();
            assert!(
                error.to_string().contains("widgets are moving"),
                "{stmt}: {error}"
            );
        } else {
            assert!(tx.execute(&stmt, [])? > 0, "{stmt}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn every_widget_table_is_fenced_in_both_directions() -> Result<()> {
    use crate::store::preferences::faults::meanwhile_at;
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    let expected = WidgetTables::GUARDED;
    let probe = || {
        let path = dir.path().join("main.sqlite");
        move || {
            let db = Connection::open(&path).unwrap();
            probe_widget_writes(&db, expected, true).unwrap();
        }
    };
    meanwhile_at("after the mark", probe(), h.take()).await?;
    let rows = h.ledger.read(WidgetTables::for_main)?;
    let tables: Vec<_> = WidgetTables::tables(&rows)?
        .into_iter()
        .map(|table| table.name)
        .collect();
    assert_eq!(tables, expected);
    // Catch a table missed by both the transfer and the fence declarations.
    // The retired HTML tables belong to a separate domain.
    let mut schema = h.db.prepare(
        "SELECT name FROM sqlite_schema WHERE type='table'
        AND name GLOB 'session_widget*' AND name NOT GLOB 'session_widget_html_*' ORDER BY name",
    )?;
    let actual = schema
        .query_map([], |r| r.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    let mut owned = tables.clone();
    owned.sort_unstable();
    assert_eq!(actual, owned);
    probe_widget_writes(&h.db, &tables, false)?;
    // A return must install its own guards, even on an older Store without them.
    for table in tables {
        for suffix in [
            "moved_insert",
            "moved_update",
            "moved_delete",
            "moving_delete",
        ] {
            h.db.execute_batch(&format!("DROP TRIGGER IF EXISTS {table}_{suffix}"))?;
        }
    }
    meanwhile_at("after the main commit", probe(), h.back()).await?;
    Ok(())
}

#[tokio::test]
async fn a_person_can_always_choose_widgets() {
    use crate::store::ledger_place::choice_tests::{Restored, a_choice_always_works};

    a_choice_always_works(&Restored::<WidgetTables> {
        main: |store| {
            Box::pin(async move {
                store.insert_session(&session("a")).await?;
                store
                    .execute_for_test("INSERT INTO session_widget_clears VALUES('a',3)")
                    .await?;
                store
                    .execute_for_test(
                        "INSERT INTO session_widgets VALUES
                ('a','one','w1',1,2,0,0,'{}',0,1)",
                    )
                    .await?;
                store
                    .execute_for_test(
                        r#"INSERT INTO session_widget_interactions VALUES
                ('a','one','c',1,'n','g','s','["yes"]','yes',0,1,3,0)"#,
                    )
                    .await?;
                Ok(())
            })
        },
        later: |tx| {
            ensure!(home::settle(tx, "a", "c")?, "click disappeared");
            Ok(())
        },
        also_reads: &[],
        with: || (),
    })
    .await;
}

#[tokio::test]
async fn choosing_home_preserves_large_documents_without_replaying_clicks() -> Result<()> {
    use crate::store::Keep;
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    let copy = dir.path().join("older.sqlite");
    h.db.execute("VACUUM INTO ?", [copy.to_str().unwrap()])?;
    let old = store(&copy).await?;
    h.take().await?;
    assert!(old.locate_widgets(&h.home, &h.ledger).await.is_err());
    let form = old.widgets_doubt().await?.context("no restore choice")?;
    let accept = form["accept"].as_str().context("no acceptance token")?;
    assert_eq!(form["home"]["loses"]["clicks"][0]["cmid"], "c");
    old.settle_widgets(Keep::Home, accept).await?;
    h.ledger.read(|db| {
        assert!(home::undelivered(db, 0)?.is_empty());
        let widget = home::widget(db, h.ledger.cas(), "a", "one")?.context("lost widget")?;
        assert_eq!(widget.document, json!("a".repeat(5000)));
        Ok(())
    })?;
    old.return_widgets(&h.ledger).await?;
    assert_eq!(
        old.widget_interaction("a", "c").await?.unwrap().message,
        "yes"
    );
    Ok(())
}

#[tokio::test]
async fn a_lost_widget_object_does_not_block_either_choice_or_return() -> Result<()> {
    use crate::store::Keep;
    for keep in [Some(Keep::Home), Some(Keep::Main), None] {
        for damaged in [false, true] {
            let dir = tempfile::tempdir()?;
            let h = Host::open(dir.path()).await?;
            h.seed().await?;
            let copy = dir.path().join("older.sqlite");
            h.db.execute("VACUUM INTO ?", [copy.to_str().unwrap()])?;
            let old = store(&copy).await?;
            h.take().await?;
            let digest: String = h.ledger.read(|db| {
                Ok(db.query_row(
                    "SELECT object FROM core_widgets_documents WHERE widget_id='one'",
                    [],
                    |row| row.get(0),
                )?)
            })?;
            let path = h.home.join("objects").join(digest);
            if damaged {
                std::fs::write(&path, b"damaged")?;
            } else {
                std::fs::remove_file(&path)?;
            }
            let Some(keep) = keep else {
                h.back().await?;
                let widget = h.store.session_widget("a", "one").await?.unwrap();
                assert!(widget.closed);
                assert_eq!(widget.document["title"], "Widget document lost");
                continue;
            };
            assert!(old.locate_widgets(&h.home, &h.ledger).await.is_err());
            let form = old.widgets_doubt().await?.context("no restore choice")?;
            let docs = form["home"]["rows"]["documents"].as_array().unwrap();
            assert_eq!(docs.iter().filter(|doc| doc["lost"] == true).count(), 1);
            assert!(
                docs.iter()
                    .any(|doc| doc["widget"] == "one" && doc["lost"] == true)
            );
            assert_eq!(path.exists(), damaged);
            let accept = form["accept"].as_str().context("no acceptance token")?;
            old.settle_widgets(keep, accept).await?;
            if keep == Keep::Home {
                old.return_widgets(&h.ledger).await?;
            }
            let widget = old.session_widget("a", "one").await?.unwrap();
            if keep == Keep::Home {
                assert!(widget.closed);
                assert_eq!(widget.document["title"], "Widget document lost");
            } else {
                assert_eq!(widget.document, json!("a".repeat(5000)));
            }
            assert!(old.widget_interaction("a", "c").await?.is_some());
            assert!(old.widget_interaction("a", "d").await?.is_some());
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "killed after a click is retired in Home"]
async fn retire_child() -> Result<()> {
    let Some(dir) = std::env::var_os(DIR) else {
        return Ok(());
    };
    let h = Host::open(Path::new(&dir)).await?;
    assert_eq!(h.start().await?, DomainPlace::Home);
    h.ledger
        .core::<WidgetTables, _>(WriteClass::Control, |tx| {
            home::retire(tx, "a", "one", &["c".to_owned()])
        })
        .await?;
    crate::store::preferences::faults::hit("after widget retirement")
}

#[tokio::test]
async fn home_recovery_keeps_clicks_past_the_automatic_send_window() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    let since = super::super::interactions::RECOVERY_WINDOW_MS + 2;
    assert!(
        h.store
            .widget_decisions_for_recovery(since)
            .await?
            .is_empty()
    );
    h.take().await?;
    let pending = h.store.widget_decisions_for_recovery(since).await?;
    assert_eq!(pending.len(), 1);
    let (admission, cmid, message) = &pending[0];
    assert!(admission.movement().is_some());
    assert_eq!((cmid.as_str(), message.as_str()), ("c", "yes"));
    Ok(())
}

#[tokio::test]
async fn unreadable_transcript_does_not_block_other_home_clicks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    h.db.execute_batch(
        r#"
        INSERT INTO session_widgets VALUES
            ('b','two','w2',1,2,0,0,'{}',0,1);
        INSERT INTO session_widget_interactions VALUES
            ('b','two','second',1,'n','g','s','["ok"]','ok',0,2,0,0);
        "#,
    )?;
    h.take().await?;

    // The older click belongs to a transcript missing from its ledger.
    h.store.mark_transcript("a", true).await?;
    assert!(h.store.prompt_echoed("a", "c").await.is_err());
    let pending = h.store.undelivered_widget_decisions(0).await?;
    assert_eq!(pending.len(), 1);
    let (admission, cmid, _) = &pending[0];
    assert!(admission.movement().is_some());
    assert_eq!((admission.session_id(), cmid.as_str()), ("b", "second"));

    // Uncertain delivery was neither retried nor settled.
    h.store.unmark_transcript("a").await?;
    let pending = h.store.undelivered_widget_decisions(0).await?;
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].0.session_id(), "a");
    assert_eq!(pending[0].1, "c");
    Ok(())
}

#[tokio::test]
async fn restart_never_offers_a_click_retired_only_in_home() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    h.take().await?;
    let mut before = h.store.undelivered_widget_decisions(0).await?;
    let (admission, cmid, _) = before.pop().context("missing pending click")?;
    assert!(admission.movement().is_some());
    drop(h);
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe()?)
        .args([&format!("{module}::retire_child"), "--exact", "--ignored"])
        .env(DIR, dir.path())
        .env(KILL_AT, "after widget retirement")
        .status()?;
    assert_eq!(status.signal(), Some(9));
    let h = Host::open(dir.path()).await?;
    assert_eq!(h.start().await?, DomainPlace::Home);
    let stale: bool = h.db.query_row(
        "SELECT NOT retired AND NOT delivery_settled FROM session_widget_interactions WHERE cmid='c'",
        [], |row| row.get(0),
    )?;
    assert!(stale);
    assert!(h.store.undelivered_widget_decisions(0).await?.is_empty());
    let write = h.store.order_widget_write(&admission).await;
    assert!(!h.store.widget_prompt_deliverable(&write, &cmid).await?);
    Ok(())
}

#[tokio::test]
async fn notice_delivery_settles_clicks_at_their_owner() -> Result<()> {
    for moved in [false, true] {
        let dir = tempfile::tempdir()?;
        let h = Host::open(dir.path()).await?;
        h.seed().await?;
        h.db.execute(
            "UPDATE session_widget_interactions SET cmid='widget-c' WHERE cmid='c'",
            [],
        )?;
        if moved {
            h.take().await?;
        }
        let queue = [serde_json::from_value(
            json!({"id":"q","cmid":"widget-c","text":"yes"}),
        )?];
        h.store
            .update_pending_with_notice_ops("a", &queue, &[], &[], &[], &[])
            .await?;
        let settled = || {
            h.db.query_row(
                "SELECT delivery_settled FROM session_widget_interactions WHERE cmid='widget-c'",
                [],
                |row| row.get::<_, bool>(0),
            )
        };
        assert_eq!(settled()?, !moved);
        if moved {
            h.ledger.read(|db| {
                assert!(!home::deliverable(db, "a", 3, "widget-c")?);
                Ok(())
            })?;
            h.back().await?;
            assert!(settled()?);
        }
    }
    Ok(())
}

#[tokio::test]
async fn home_images_survive_and_damage_holds_only_one_session() -> Result<()> {
    for damaged in [false, true] {
        let dir = tempfile::tempdir()?;
        let h = Host::open(dir.path()).await?;
        h.seed().await?;
        h.take().await?;
        let name = format!("{}.png", "a".repeat(64));
        let body = json!({"image":format!("/api/artifacts/{name}"),"text":"b".repeat(5000)});
        let cas = h.ledger.cas().clone();
        let object = Body::stage(&cas, body.to_string())?;
        h.ledger
            .core::<WidgetTables, _>(WriteClass::Control, move |tx| {
                home::publish(tx, &cas, ("b", 0), "two", object, 9)?;
                Ok(())
            })
            .await?;
        let mut images = std::collections::HashSet::new();
        h.store.home_widget_images(&mut images).await?;
        assert!(images.contains(&name));
        let digest: String = h.ledger.read(|db| {
            Ok(db.query_row(
                "SELECT object FROM core_widgets_documents WHERE widget_id='one'",
                [],
                |r| r.get(0),
            )?)
        })?;
        let path = h.home.join("objects").join(digest);
        if damaged {
            std::fs::write(path, b"damaged")?;
        } else {
            std::fs::remove_file(path)?;
        }
        h.ledger.read(|db| {
            let cas = h.ledger.cas();
            assert!(home::check_documents(db, cas, "a").is_err());
            home::check_documents(db, cas, "b")?;
            assert!(home::widget(db, cas, "b", "two")?.is_some());
            Ok(())
        })?;
        assert!(h.store.home_widget_images(&mut images).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn unreadable_choice_does_not_block_widget_start_or_return() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    h.take().await?;
    let copies = h.home.join("before-choices");
    std::fs::create_dir_all(&copies)?;
    let file = copies.join("another-domain.json");
    let broken = b"{";
    std::fs::write(&file, broken)?;
    // Only Main committed its purge before the restart.
    h.db.execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions WHERE id='a';")?;
    drop(h);

    let h = Host::open(dir.path()).await?;
    assert_eq!(h.start().await?, DomainPlace::Home);
    let sessions = h.ledger.read(WidgetTables::sessions)?;
    assert_eq!(sessions, ["b"]);
    // The maintenance pass still reports the file and leaves it for a person.
    let error = h.store.forget_purged_session_rows().await.unwrap_err();
    assert!(format!("{error:#}").contains("another-domain.json"));

    // A second purge after locate has to finish during return itself.
    h.db.execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions WHERE id='b';")?;
    assert_eq!(h.ledger.read(WidgetTables::sessions)?, ["b"]);
    h.back().await?;
    assert_eq!(h.start().await?, DomainPlace::Main);
    for table in SESSION_TABLES {
        let sql = format!("SELECT count(*) FROM {table}");
        assert_eq!(h.db.query_row(&sql, [], |r| r.get::<_, i64>(0))?, 0);
    }
    assert_eq!(std::fs::read(file)?, broken);
    Ok(())
}

#[tokio::test]
async fn failed_ledger_purge_stops_widget_start_and_return() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    h.take().await?;
    h.ledger
        .core::<WidgetTables, _>(WriteClass::Control, |tx| {
            tx.execute_batch(
                "CREATE TRIGGER fail_widget_purge BEFORE DELETE ON core_widgets_documents
             BEGIN SELECT RAISE(ABORT, 'widget purge failed'); END;",
            )?;
            Ok(())
        })
        .await?;
    h.db.execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions WHERE id='a';")?;
    drop(h);

    let h = Host::open(dir.path()).await?;
    let start = h.start().await.unwrap_err();
    let back = h.back().await.unwrap_err();
    for error in [start, back] {
        assert!(
            format!("{error:#}").contains("widget purge failed"),
            "{error:#}"
        );
    }
    assert_eq!(h.ledger.read(WidgetTables::sessions)?, ["a", "b"]);
    Ok(())
}

#[tokio::test]
async fn committed_queue_survives_a_failed_widget_acknowledgement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    h.db.execute(
        "UPDATE session_widget_interactions SET cmid='widget-c' WHERE cmid='c'",
        [],
    )?;
    h.take().await?;
    h.ledger
        .core::<WidgetTables, _>(WriteClass::Control, |tx| {
            tx.execute_batch(
                "CREATE TRIGGER fail_ack BEFORE UPDATE OF settled ON core_widgets_clicks
            BEGIN SELECT RAISE(ABORT,'failed click settlement'); END;",
            )?;
            Ok(())
        })
        .await?;
    let queue = [serde_json::from_value(
        json!({"id":"q","cmid":"widget-c","text":"yes"}),
    )?];
    h.store
        .update_pending_with_notice_ops("a", &queue, &[], &[], &[], &[])
        .await?;
    let saved: String = h.db.query_row(
        "SELECT json_extract(queue,'$[0].cmid') FROM sessions WHERE id='a'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(saved, "widget-c");
    assert!(
        h.ledger
            .read(|db| home::deliverable(db, "a", 3, "widget-c"))?
    );
    assert!(h.store.undelivered_widget_decisions(0).await?.is_empty());
    drop(h);
    let h = Host::open(dir.path()).await?;
    h.start().await?;
    h.ledger
        .core::<WidgetTables, _>(WriteClass::Control, |tx| {
            tx.execute_batch("DROP TRIGGER fail_ack")?;
            Ok(())
        })
        .await?;
    assert!(h.store.undelivered_widget_decisions(0).await?.is_empty());
    assert!(
        !h.ledger
            .read(|db| home::deliverable(db, "a", 3, "widget-c"))?
    );
    Ok(())
}

#[tokio::test]
async fn widget_choice_streams_full_rows_and_purges_each_session() -> Result<()> {
    use crate::store::{Keep, ledger_place::copies};
    let dir = tempfile::tempdir()?;
    let h = Host::open(dir.path()).await?;
    h.seed().await?;
    let text = json!("z".repeat(16384)).to_string();
    for i in 3..83 {
        h.db.execute(
            "INSERT INTO session_widgets VALUES('b',?,?,1,1,0,0,?,0,1)",
            params![format!("doc{i}"), format!("w{i}"), text],
        )?;
    }
    let copy = dir.path().join("older.sqlite");
    h.db.execute("VACUUM INTO ?", [copy.to_str().unwrap()])?;
    let old = store(&copy).await?;
    h.take().await?;
    assert!(old.locate_widgets(&h.home, &h.ledger).await.is_err());
    let shown = old.widgets_doubt().await?.context("missing choice")?;
    assert_eq!(shown["home"]["rows"]["more"], true);
    assert_eq!(
        shown["home"]["rows"]["documents"].as_array().unwrap().len(),
        64
    );
    old.settle_widgets(Keep::Home, shown["accept"].as_str().unwrap())
        .await?;
    let receipt = old.last_choice::<WidgetTables>().await?.unwrap();
    let manifest = Path::new(receipt["both_sides"].as_str().unwrap());
    assert!(manifest.metadata()?.len() < 4096);
    let (files, error) = copies::end_copies(&h.home, 0)?;
    assert!(error.is_none());
    assert_eq!(files.len(), 2);
    for (file, sessions) in files {
        assert_eq!(
            sessions,
            ["a".to_owned(), "b".to_owned()].into_iter().collect()
        );
        copies::forget_in_copy(&file, &["a".to_owned()].into_iter().collect())?;
        let mut count = 0;
        for row in std::io::BufRead::lines(std::io::BufReader::new(std::fs::File::open(file)?)) {
            let Row::Document(doc) = serde_json::from_str(&row?)? else {
                bail!("unexpected row")
            };
            assert_eq!(doc.session_id, "b");
            if doc.widget_id.starts_with("doc") {
                assert_eq!(doc.document, text);
                count += 1;
            }
        }
        assert_eq!(count, 80);
    }
    Ok(())
}

#[tokio::test]
async fn damaged_main_document_keeps_its_text_through_move_and_either_choice() -> Result<()> {
    use crate::store::Keep;
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir()?;
        let h = Host::open(dir.path()).await?;
        h.seed().await?;
        let raw = format!("{{broken\n{}", "x".repeat(5000));
        h.db.execute(
            "UPDATE session_widgets SET document=? WHERE widget_id='one'",
            [&raw],
        )?;
        h.db.execute("UPDATE session_widgets SET cleared=0,closed=0,document='{\"ok\":true}' WHERE session_id='b'", [])?;
        let copy = dir.path().join("older.sqlite");
        h.db.execute("VACUUM INTO ?", [copy.to_str().unwrap()])?;
        let old = store(&copy).await?;
        h.take().await?;
        h.ledger.read(|db| {
            let lost = home::widget(db, h.ledger.cas(), "a", "one")?.unwrap();
            assert!(lost.closed);
            assert_eq!(lost.document["original_text"], raw);
            let good = home::widget(db, h.ledger.cas(), "b", "old")?.unwrap();
            assert_eq!(good.document, json!({"ok":true}));
            assert!(!good.closed);
            Ok(())
        })?;
        assert!(old.locate_widgets(&h.home, &h.ledger).await.is_err());
        let form = old.widgets_doubt().await?.unwrap();
        assert!(
            form["main"]["rows"]["documents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["widget"] == "one" && row["lost"] == true)
        );
        old.settle_widgets(keep, form["accept"].as_str().unwrap())
            .await?;
        let receipt = old.last_choice::<WidgetTables>().await?.unwrap();
        let folder = Path::new(receipt["both_sides"].as_str().unwrap())
            .parent()
            .unwrap();
        let lines = std::fs::read_to_string(folder.join("main.jsonl"))?;
        assert!(lines.lines().any(
            |line| serde_json::from_str::<Value>(line).unwrap()["document"]["document"] == raw
        ));
        if keep == Keep::Home {
            old.return_widgets(&h.ledger).await?;
            let lost = old.session_widget("a", "one").await?.unwrap();
            assert!(lost.closed);
            assert_eq!(lost.document["original_text"], raw);
        } else {
            let text: String = Connection::open(&copy)?.query_row(
                "SELECT document FROM session_widgets WHERE widget_id='one'",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(text, raw);
        }
        assert_eq!(
            old.session_widget("b", "old").await?.unwrap().document,
            json!({"ok":true})
        );
    }
    Ok(())
}
