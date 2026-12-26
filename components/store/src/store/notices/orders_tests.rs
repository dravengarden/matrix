//! What may go wrong between the two stores, in a forced order and in both directions:
//! another ledger comes back, a row is deleted meanwhile, or the end cannot be noted.
use super::{back::dump, *};

const WAYS: [DomainPlace; 2] = [DomainPlace::Home, DomainPlace::Main];

/// Finished work of every kind, on the other side of `to`.
async fn before(dir: &Path, to: DomainPlace) -> Host {
    let (host, _) = Host::moved(dir).await;
    if to == DomainPlace::Home {
        host.goes(DomainPlace::Main).await;
    }
    host.ask(to).await.unwrap();
    host
}

/// A copy of a database that is in use.
fn copy(file: &Path, to: &Path) {
    let _ = std::fs::remove_file(to);
    let db = Connection::open(file).unwrap();
    db.execute("VACUUM INTO ?", [to.to_str().unwrap()]).unwrap();
}

/// Nobody has it open.
fn put(copy: &Path, file: &Path) {
    for more in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{more}", file.display()));
    }
    std::fs::copy(copy, file).unwrap();
}

async fn has(store: &Store, command: &str) -> Result<bool> {
    let command = store.background_command_by_id(command).await?;
    Ok(command.is_some())
}

const NEWER: &str = "INSERT INTO background_commands(command_id,session_id,owner_user_id,
        provider_account_id,target_machine_id,operation_id,args_hash,clear_generation,
        command_preview,cwd,state,cleanup_state,output_total_bytes,output_truncated,
        created_at_ms,deadline_ms,finished_at_ms,updated_at_ms)
    VALUES('newer','a','o','x','host-a','op-9','h',0,'ls','/tmp','failed','confirmed',0,0,
           1,99,3,3)";

/// The ledger of an earlier move, or a main Store from before the last one, does not
/// answer for the work. The two that belong together do.
#[tokio::test]
async fn a_copy_from_before_another_move_is_not_taken() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (main, home) = (dir.join("main.sqlite"), dir.join("home/home.sqlite3"));
    let (old_main, old_home) = (dir.join("old-main"), dir.join("old-home"));
    let (now_main, now_home) = (dir.join("now-main"), dir.join("now-home"));
    let (host, _) = Host::moved(dir).await;
    copy(&home, &old_home);
    host.goes(DomainPlace::Main).await;
    host.main("DELETE FROM settings WHERE key LIKE 'session_ledger:session:%'");
    host.main(NEWER);
    host.main(MARKED);
    for place in WAYS.into_iter().rev() {
        // First while the work is back, then after it has gone there again.
        if place == DomainPlace::Home {
            copy(&main, &old_main);
            host.goes(DomainPlace::Home).await;
        }
        copy(&main, &now_main);
        copy(&home, &now_home);
        let mut wrong = vec![(&now_main, &old_home)];
        if place == DomainPlace::Home {
            wrong.push((&old_main, &now_home));
        }
        for (a_main, a_home) in wrong {
            let other = tempfile::tempdir().unwrap();
            std::fs::create_dir(other.path().join("home")).unwrap();
            put(a_main, &other.path().join("main.sqlite"));
            put(a_home, &other.path().join("home/home.sqlite3"));
            // Also not by a second start.
            for _ in 0..2 {
                let host = Host::open(other.path()).await;
                let found = host.store.work_place().await;
                assert_eq!(found, DomainPlace::Lost, "{place:?} with {a_home:?}");
                host.store.calls_have_moved().await.unwrap_err();
                has(&host.store, "newer").await.unwrap_err();
                host.ask(DomainPlace::Main).await.unwrap_err();
            }
            put(&now_main, &other.path().join("main.sqlite"));
            put(&now_home, &other.path().join("home/home.sqlite3"));
            let host = Host::open(other.path()).await;
            assert_eq!(host.store.work_place().await, place);
            assert!(has(&host.store, "newer").await.unwrap());
        }
    }
}

/// While both stores have the rows, nothing takes one out of the main Store, also not
/// the deletion of what it belongs to. Otherwise it would come back, or be nowhere.
#[tokio::test]
async fn no_row_is_deleted_during_a_move() {
    let deletions = [
        ("background_commands", "command_id='m1'"),
        ("workflows", "workflow_id='w'"),
        ("managed_agent_calls", "call_id='c'"),
        ("managed_call_approvals", "approval_id='p1'"),
        ("peer_notices", "parent_session_id='b'"),
        ("standalone_browsers", "browser_id='brw-1'"),
    ];
    for to in WAYS {
        let points: &[&str] = match to {
            DomainPlace::Main => &[
                "after the main commit",
                "before the ledger commit",
                "after the ledger commit",
            ],
            _ => &["after the mark", "before the ledger commit"],
        };
        for point in points {
            let dir = tempfile::tempdir().unwrap();
            let host = before(dir.path(), to).await;
            let rows = dump(&host.db);
            let file = dir.path().join("main.sqlite");
            let deleted = Arc::new(Mutex::new(None));
            let seen = Arc::clone(&deleted);
            let delete = move || {
                let db = Connection::open(&file).unwrap();
                db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
                let went = deletions.map(|(table, which)| {
                    let one = format!("DELETE FROM {table} WHERE {which}");
                    db.execute(&one, []).is_ok()
                });
                *seen.lock().unwrap() = Some(went);
            };
            let asked = meanwhile_at(point, delete, host.start()).await.unwrap();
            let deleted = deleted.lock().unwrap().expect("the point was reached");
            assert_eq!(deleted, [false; 6], "{to:?} {point}");
            assert_eq!(asked.step, Step::Done, "{to:?} {point}: {asked:?}");
            assert_eq!(dump(&host.db), rows, "{to:?} {point}");
            // Afterwards a deletion works as before.
            for (table, which) in deletions {
                let one = format!("DELETE FROM {table} WHERE {which}");
                assert!(host.takes(&one), "{to:?} {table}");
            }
        }
    }
}

/// The ledger has decided, and the main Store cannot note it. No kind of work then
/// looks empty or old: all are unavailable, and the next start knows where they are.
#[tokio::test]
async fn an_end_that_is_not_noted_leaves_no_half_view() {
    for (to, change) in WAYS.into_iter().zip(["UPDATE", "DELETE"]) {
        let dir = tempfile::tempdir().unwrap();
        let host = before(dir.path(), to).await;
        let rows = dump(&host.db);
        let fails = "OLD.owner_user_id='matrix.moved' AND OLD.operation_id='tasks' \
            AND OLD.request_hash LIKE 'moving%'";
        host.main(&format!(
            "CREATE TRIGGER broken BEFORE {change} ON agent_api_operations WHEN {fails}
             BEGIN SELECT RAISE(ABORT,'the disk is full'); END"
        ));
        let asked = host.start().await.unwrap();
        assert_ne!(asked.step, Step::Done, "{to:?}");
        let reason = asked.reason.unwrap();
        assert!(reason.contains("the disk is full"), "{reason}");
        let places = host.store.notice_places().await;
        for (name, place) in places {
            assert_eq!(place, DomainPlace::Lost, "{to:?} {name}");
        }
        has(&host.store, "m1").await.unwrap_err();
        // Not one of them was noted alone.
        for (name, _) in places {
            let mark = host.store.mark(name).await.unwrap().unwrap();
            assert!(mark.starts_with("moving:"), "{to:?} {name}: {mark}");
        }
        host.main("DROP TRIGGER broken");
        drop(host);

        let host = Host::open(dir.path()).await;
        assert_eq!(host.store.work_place().await, to);
        assert!(has(&host.store, "m1").await.unwrap());
        assert_eq!(host.start().await.unwrap().step, Step::Done, "{to:?}");
        assert_eq!(dump(&host.db), rows, "{to:?}");
    }
}

/// The five are noted in one commit. If one mark or one generation is another one, by
/// damage or by hand, no part of the work is read, and nothing is changed.
#[tokio::test]
async fn one_mark_that_does_not_fit_closes_all_of_the_work() {
    for place in WAYS {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = Host::moved(dir.path()).await;
        if place == DomainPlace::Main {
            host.goes(place).await;
        }
        let names = host.store.notice_places().await.map(|(name, _)| name);
        let right = host.store.mark("tasks").await.unwrap();
        let mut wrong = vec![Some("moved:other".to_owned()), Some("moving:other".into())];
        if let Some(right) = &right {
            wrong.extend([
                None,
                Some("moved".into()),
                Some(right.replace("moved", "moving")),
            ]);
        }
        let mut host = host;
        for mark in wrong {
            let mark = mark.as_deref();
            host.store.set_mark("tasks", mark).await.unwrap();
            // Also not by a second start.
            for _ in 0..2 {
                drop(host);
                host = Host::open(dir.path()).await;
                for (name, found) in host.store.notice_places().await {
                    assert_eq!(found, DomainPlace::Lost, "{place:?} {mark:?}: {name}");
                }
                for name in names {
                    let now = host.store.mark(name).await.unwrap();
                    let was = if name == "tasks" {
                        mark
                    } else {
                        right.as_deref()
                    };
                    assert_eq!(now.as_deref(), was, "{place:?}: {name}");
                }
            }
            host.store
                .set_mark("tasks", right.as_deref())
                .await
                .unwrap();
            drop(host);
            host = Host::open(dir.path()).await;
            assert_eq!(host.store.work_place().await, place);
        }
        if place == DomainPlace::Home {
            // The same in the ledger.
            for name in names {
                let other = format!("UPDATE core_{name}_moved SET generation='other'");
                host.ledger_file().execute(&other, []).unwrap();
                drop(host);
                host = Host::open(dir.path()).await;
                for (found_in, found) in host.store.notice_places().await {
                    assert_eq!(found, DomainPlace::Lost, "{name}: {found_in}");
                }
                let generation = right.as_deref().unwrap().split_once(':').unwrap().1;
                let back = format!("UPDATE core_{name}_moved SET generation='{generation}'");
                host.ledger_file().execute(&back, []).unwrap();
            }
        }
    }
}
