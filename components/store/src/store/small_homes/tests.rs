//! Only disposable SQLite databases. A child process dies at a real commit boundary.
use std::{os::unix::process::ExitStatusExt as _, path::Path};

use super::{Assignments, Proofs, Receipts, evidence::return_one};
use crate::{
    actor_ledger::{CoreTables, WriteClass},
    session_rows::SessionTables,
    store::{
        Store,
        by_session::{SessionDomain, choice_tests as part},
        ledger_place::{Back, Domain, DomainPlace, Keep, Settle, choice_tests as whole},
        preferences::faults::KILL_AT,
        session_lineage::worktree_deletions::Evidence,
    },
};

const PROOF: &str = "INSERT INTO worktree_deletions VALUES('gone','r','e','one')";
const RECEIPT: &str = "INSERT INTO session_duplicate_receipts VALUES(
    'owner','source','op','digest','gone',2,'base',0,'ready',1,2)";
const PROOFS: whole::Restored<Proofs> = whole::Restored {
    main: |store| Box::pin(store.execute_for_test(PROOF)),
    later: |tx| {
        tx.execute(
            "UPDATE core_worktree_proofs_rows SET body=json_set(body,'$.incarnation','two')",
            [],
        )?;
        Ok(())
    },
    also_reads: &[],
    with: || (),
};
const RECEIPTS: whole::Restored<Receipts> = whole::Restored {
    main: |store| Box::pin(store.execute_for_test(RECEIPT)),
    later: |tx| {
        tx.execute(
            "UPDATE core_fork_receipts_rows SET body=json_set(body,'$.state','reserved')",
            [],
        )?;
        Ok(())
    },
    also_reads: &[],
    with: || (),
};

const ASSIGNMENTS: part::Case<Assignments> = part::Case {
    main: |store, session| {
        Box::pin(async move {
            store
                .execute_for_test(
                    "INSERT OR IGNORE INTO users(id,username,password_algo,password_hash)
            VALUES('owner','owner','unused','unused')",
                )
                .await?;
            store
                .execute_for_test(
                    "INSERT OR IGNORE INTO experiments
            (id,owner_user_id,name,layer,state,spec_sha256,spec_json,created_at_ms,updated_at_ms)
            VALUES('exp','owner','test','prompt','running',printf('%064d',0),'{}',1,1)",
                )
                .await?;
            store.execute_for_test(&format!("INSERT INTO session_experiment_assignments
            (session_id,session_created_at_ms,experiment_id,experiment_revision,layer,arm_id,
             assignment_prob_bps,assignment_source,exposure_state,resolved_target_json,assigned_at_ms,agent_no)
            VALUES('{session}',1,'exp',2,'prompt','b',5000,'randomized','assigned_pending','{{}}',3,2)")).await
        })
    },
    ends: |store, session| {
        Box::pin(async move {
            store
                .execute_for_test(&format!(
                    "UPDATE session_experiment_assignments
            SET exposure_state='exposed' WHERE session_id='{session}'"
                ))
                .await
        })
    },
    later: |tx, session| {
        tx.execute(
            "UPDATE core_assignments_rows SET body=json_set(body,'$.exposure_state','fenced')
            WHERE session_id=?",
            [session],
        )?;
        Ok(())
    },
    also_reads: &[],
    with: || (),
};

#[tokio::test]
async fn restored_worktree_proofs() {
    whole::a_choice_always_works(&PROOFS).await;
}

#[tokio::test]
async fn restored_fork_receipts() {
    whole::a_choice_always_works(&RECEIPTS).await;
}

#[tokio::test]
async fn restored_assignments() {
    part::a_session_can_always_be_chosen(&ASSIGNMENTS).await;
}

async fn round_trip<D: Back + Settle>(
    case: &whole::Restored<D>,
    earlier: &'static str,
    changes: [&str; 3],
) {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = whole::start::<D>(dir).await;
    (case.main)(&store).await.unwrap();
    let before = D::read_main(&store).await.unwrap();
    whole::move_out::<D>(dir, &store, &ledger).await;
    assert!(before == ledger.read(D::read).unwrap());
    for change in changes {
        let error = store.execute_for_test(change).await.unwrap_err();
        assert!(error.to_string().contains("have moved"), "{error}");
    }
    ledger.core(WriteClass::Control, case.later).await.unwrap();
    // Inserted last, but first in Main's primary key order.
    ledger
        .core::<D, _>(WriteClass::Control, move |tx| {
            tx.execute(earlier, [])?;
            Ok(())
        })
        .await
        .unwrap();
    let later = ledger.read(D::read).unwrap();
    assert!(before != later);
    return_one::<D>(&store, &ledger).await.unwrap();
    assert!(later == D::read_main(&store).await.unwrap());
    assert_eq!(store.place_of::<D>().await, DomainPlace::Main);
}

#[tokio::test]
async fn guard_evidence_and_return_the_latest_rows() {
    round_trip(
        &PROOFS,
        "INSERT INTO core_worktree_proofs_rows(body)
            SELECT json_set(body,'$.session_id','earlier') FROM core_worktree_proofs_rows",
        [
            "INSERT INTO worktree_deletions VALUES('other','r','e','new')",
            "UPDATE worktree_deletions SET runtime='changed'",
            "DELETE FROM worktree_deletions",
        ],
    )
    .await;
    round_trip(
        &RECEIPTS,
        "INSERT INTO core_fork_receipts_rows(body)
            SELECT json_set(body,'$.operation_id','earlier') FROM core_fork_receipts_rows",
        [
            "INSERT INTO session_duplicate_receipts SELECT owner_user_id,source_session_id,'other',
        fingerprint,destination_session_id,before_seq,workspace_base,workspace_include_uncommitted,
        state,created_at_ms,updated_at_ms FROM session_duplicate_receipts",
            "UPDATE session_duplicate_receipts SET state='deleted'",
            "DELETE FROM session_duplicate_receipts",
        ],
    )
    .await;
}

async fn assigned(store: &Store, session: &str) {
    part::fill(&ASSIGNMENTS, store, session).await;
    (ASSIGNMENTS.ends)(store, session).await.unwrap();
}

#[tokio::test]
async fn purge_forgets_only_the_chosen_sessions_assignments() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let (store, ledger) = part::start(dir).await;
    ledger.install_core::<SessionTables>().unwrap();
    for id in ["gone", "kept"] {
        assigned(&store, id).await;
        part::move_there::<Assignments>(&store, dir, id, true)
            .await
            .unwrap();
    }
    let guard = store.sessions_stay().await;
    let rows = guard.read_part::<Assignments>("gone").await.unwrap();
    assert_eq!(rows.len(), 1);
    drop(guard);
    for change in [
        "INSERT INTO session_experiment_assignments SELECT session_id,2,experiment_id,experiment_revision,
            layer,arm_id,assignment_prob_bps,assignment_source,exposure_state,ineligible_reason,
            resolved_target_json,assigned_at_ms,agent_no FROM session_experiment_assignments WHERE session_id='gone'",
        "UPDATE session_experiment_assignments SET exposure_state='fenced' WHERE session_id='gone'",
    ] {
        assert!(store.execute_for_test(change).await.unwrap_err().to_string().contains("have moved"));
    }
    store.delete_session("gone").await.unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    store.forget_purged_session_rows().await.unwrap();
    assert!(
        ledger
            .read(|db| Assignments::read(db, "gone"))
            .unwrap()
            .is_empty()
    );
    let before = ledger.read(|db| Assignments::read(db, "kept")).unwrap();
    assert_eq!(before.len(), 1);
    part::move_there::<Assignments>(&store, dir, "kept", false)
        .await
        .unwrap();
    assert_eq!(
        store
            .sessions_stay()
            .await
            .read_part::<Assignments>("kept")
            .await
            .unwrap(),
        before
    );
}

const ROOT: &str = "MATRIX_TEST_SMALL_HOME_ROOT";
const DOMAIN: &str = "MATRIX_TEST_SMALL_HOME_DOMAIN";
const BACK: &str = "MATRIX_TEST_SMALL_HOME_BACK";

async fn transfer<D: Back>(dir: &Path, back: bool) {
    let (store, ledger) = whole::start::<D>(dir).await;
    if back {
        return_one::<D>(&store, &ledger).await.unwrap();
    } else {
        whole::move_out::<D>(dir, &store, &ledger).await;
    }
}

#[tokio::test]
#[ignore = "started by the crash tests"]
async fn child() {
    let Some(root) = std::env::var_os(ROOT) else {
        return;
    };
    let dir = Path::new(&root);
    let back = std::env::var_os(BACK).is_some();
    match std::env::var(DOMAIN).unwrap().as_str() {
        Proofs::NAME => transfer::<Proofs>(dir, back).await,
        Receipts::NAME => transfer::<Receipts>(dir, back).await,
        Assignments::NAME => {
            let (store, _ledger) = part::start(dir).await;
            part::move_there::<Assignments>(&store, dir, "a", !back)
                .await
                .unwrap();
        }
        _ => unreachable!(),
    }
}

fn kill<D: CoreTables>(dir: &Path, back: bool, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    if back {
        child.env(BACK, "1");
    }
    let status = child
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(ROOT, dir)
        .env(DOMAIN, D::NAME)
        .env(KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(
        status.signal(),
        Some(9),
        "{} {back} {point}: {status}",
        D::NAME
    );
}

async fn crashes<D: Back + Settle>(case: &whole::Restored<D>) {
    for back in [false, true] {
        let first = if back {
            &["before the main commit", "after the main commit"][..]
        } else {
            &[
                "before the mark",
                "between the first marks",
                "after the mark",
            ][..]
        };
        for point in first.iter().copied().chain([
            "before the ledger commit",
            "after the ledger commit",
            "before the end is noted",
            "between the last marks",
            "after the end is noted",
        ]) {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            let (store, ledger) = whole::start::<D>(dir).await;
            (case.main)(&store).await.unwrap();
            let expected = if back {
                whole::move_out::<D>(dir, &store, &ledger).await;
                ledger.core(WriteClass::Control, case.later).await.unwrap();
                ledger.read(D::read).unwrap()
            } else {
                D::read_main(&store).await.unwrap()
            };
            drop((store, ledger));
            kill::<D>(dir, back, point);
            let (store, ledger) = whole::start::<D>(dir).await;
            let there = matches!(
                point,
                "after the ledger commit"
                    | "before the end is noted"
                    | "between the last marks"
                    | "after the end is noted"
            ) != back;
            let found = if there {
                assert_eq!(store.place_of::<D>().await, DomainPlace::Home, "{point}");
                ledger.read(D::read).unwrap()
            } else {
                assert_eq!(store.place_of::<D>().await, DomainPlace::Main, "{point}");
                D::read_main(&store).await.unwrap()
            };
            assert!(expected == found, "{point}");
        }
    }
}

#[tokio::test]
async fn killed_worktree_move() {
    crashes(&PROOFS).await;
}
#[tokio::test]
async fn killed_receipt_move() {
    crashes(&RECEIPTS).await;
}

#[tokio::test]
async fn killed_assignment_move() {
    for (back, points) in [
        (
            false,
            &[
                "after the move is prepared",
                "after the mark",
                "before the ledger commit",
                "after the ledger commit",
                "after the end is noted",
            ][..],
        ),
        (
            true,
            &[
                "before the main commit",
                "after the mark",
                "after the ledger commit",
                "before the ledger forgets",
            ][..],
        ),
    ] {
        for point in points {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            let (store, ledger) = part::start(dir).await;
            assigned(&store, "a").await;
            if back {
                part::move_there::<Assignments>(&store, dir, "a", true)
                    .await
                    .unwrap();
                ledger
                    .core(WriteClass::Control, |tx| (ASSIGNMENTS.later)(tx, "a"))
                    .await
                    .unwrap();
            }
            let expected = store
                .sessions_stay()
                .await
                .read_part::<Assignments>("a")
                .await
                .unwrap();
            drop((store, ledger));
            kill::<Assignments>(dir, back, point);
            let (store, _ledger) = part::start(dir).await;
            assert!(
                store
                    .recover_sessions::<Assignments>()
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                store
                    .sessions_stay()
                    .await
                    .read_part::<Assignments>("a")
                    .await
                    .unwrap(),
                expected,
                "{point}"
            );
        }
    }
}

async fn restored_ledger<D: Back + Settle<With = ()>>(case: &whole::Restored<D>) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let (store, ledger) = whole::start::<D>(dir).await;
    (case.main)(&store).await.unwrap();
    whole::move_out::<D>(dir, &store, &ledger).await;
    // The same move generation, but this file predates later changes.
    let restore = |tx: &crate::actor_ledger::CoreTx<'_, D>| {
        tx.execute(
            "CREATE TABLE IF NOT EXISTS file_restores(epoch INTEGER PRIMARY KEY)",
            [],
        )?;
        tx.execute("INSERT INTO file_restores VALUES(1)", [])?;
        Ok(())
    };
    ledger.core(WriteClass::Control, restore).await.unwrap();
    drop((store, ledger));
    let (store, _ledger) = whole::start::<D>(dir).await;
    assert_eq!(store.place_of::<D>().await, DomainPlace::Lost);
    assert!(store.stay::<D>().await.is_err());
    assert!(store.doubt::<D>(&()).await.unwrap().is_some());
}

#[tokio::test]
async fn an_older_ledger_cannot_authorize_cleanup_or_resume_a_fork() {
    restored_ledger(&PROOFS).await;
    restored_ledger(&RECEIPTS).await;
}

#[tokio::test]
async fn a_lost_receipt_is_not_a_new_operation_and_a_lost_proof_keeps_the_tree() {
    let root = tempfile::tempdir().unwrap();
    let (store, _ledger) = whole::start::<Proofs>(root.path()).await;
    (PROOFS.main)(&store).await.unwrap();
    (RECEIPTS.main)(&store).await.unwrap();
    let proofs = Proofs::current(&store).await.unwrap();
    let receipts = Receipts::current(&store).await.unwrap();
    assert_eq!(proofs, Proofs::read_main(&store).await.unwrap());
    assert_eq!(receipts, Receipts::read_main(&store).await.unwrap());
    let held = Proofs::join(vec![], Some(&proofs), &()).unwrap();
    assert_eq!(Proofs::facts(&held)[0]["kept"], true);
    let closed = Receipts::join(vec![], Some(&receipts), &()).unwrap();
    let shown = Receipts::copy(&closed).unwrap();
    assert_eq!(shown[0]["state"], "cleared");
    assert!(!shown.to_string().contains("digest"));
    assert!(shown[0].get("workspace_base").is_none());
}

#[tokio::test]
async fn pending_exposure_survives_both_directions() {
    let root = tempfile::tempdir().unwrap();
    let (store, _ledger) = part::start(root.path()).await;
    part::fill(&ASSIGNMENTS, &store, "a").await;
    let rows = store
        .sessions_stay()
        .await
        .read_part::<Assignments>("a")
        .await
        .unwrap();
    for there in [true, false] {
        part::move_there::<Assignments>(&store, root.path(), "a", there)
            .await
            .unwrap();
        let found = store
            .sessions_stay()
            .await
            .read_part::<Assignments>("a")
            .await
            .unwrap();
        assert_eq!(found, rows);
    }
    let shown = Assignments::copy(&rows).unwrap();
    assert_eq!(shown[0]["exposure_state"], "assigned_pending");
    assert!(shown[0].get("resolved_target_json").is_none());
}

#[tokio::test]
async fn a_disputed_fork_is_never_evidence_of_purge() {
    for keep in [Keep::Main, Keep::Home] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let old = dir.join("before.sqlite");
        let (store, ledger) = whole::start::<Receipts>(dir).await;
        whole::back_up(&store, &old).await;
        (RECEIPTS.main)(&store).await.unwrap();
        store
            .execute_for_test(
                "INSERT INTO session_duplicate_receipts VALUES(
            'owner','source','second','other','pending',2,NULL,NULL,'reserved',1,2)",
            )
            .await
            .unwrap();
        whole::move_out::<Receipts>(dir, &store, &ledger).await;
        drop((store, ledger));
        whole::put_back(&old, &dir.join("main.sqlite"));
        let (store, ledger) = whole::start::<Receipts>(dir).await;
        for id in ["gone", "pending"] {
            assert_eq!(
                store.worktree_deletion(id).await.unwrap(),
                Evidence::Missing
            );
        }
        whole::settle::<Receipts>(&store, keep, &()).await.unwrap();
        for id in ["gone", "pending"] {
            assert_eq!(
                store.worktree_deletion(id).await.unwrap(),
                Evidence::Missing
            );
        }
        let current = Receipts::current(&store).await.unwrap();
        let shown = Receipts::facts(&current);
        assert_eq!(current.len(), 2);
        for i in 0..2 {
            assert_eq!(shown[i]["state"], "cleared");
        }
        if keep == Keep::Home {
            return_one::<Receipts>(&store, &ledger).await.unwrap();
            for id in ["gone", "pending"] {
                assert_eq!(
                    store.worktree_deletion(id).await.unwrap(),
                    Evidence::Missing
                );
            }
        }
    }
}

#[tokio::test]
async fn the_proof_copy_keeps_the_original_placement() {
    let root = tempfile::tempdir().unwrap();
    let (store, _ledger) = whole::start::<Proofs>(root.path()).await;
    (PROOFS.main)(&store).await.unwrap();
    let rows = Proofs::read_main(&store).await.unwrap();
    let copy = Proofs::copy(&rows).unwrap();
    assert_eq!(copy[0]["runtime"], "r");
    assert_eq!(copy[0]["execution"], "e");
    assert_eq!(copy[0]["incarnation"], "one");
}

#[tokio::test]
async fn assignment_reads_refuse_a_restored_file_of_the_same_generation() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let (store, _ledger) = part::start(dir).await;
    assigned(&store, "a").await;
    part::move_there::<Assignments>(&store, dir, "a", true)
        .await
        .unwrap();

    let stay = store.sessions_stay().await;
    let expected = stay.read_part::<Assignments>("a").await.unwrap();
    assert_eq!(expected.len(), 1);

    // The marks still agree. Only the file in the reader's transaction
    // says it was restored, before startup has recorded a new epoch.
    let file = rusqlite::Connection::open(dir.join("home/home.sqlite3")).unwrap();
    let live: i64 = file
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .unwrap();
    file.pragma_update(None, "application_id", crate::file_origin::SNAPSHOT_ID)
        .unwrap();
    let refused = stay.read_part::<Assignments>("a").await.unwrap_err();
    assert!(
        refused
            .to_string()
            .contains(crate::store::ledger_place::OLDER_COPY),
        "{refused:#}"
    );

    file.pragma_update(None, "application_id", live).unwrap();
    assert_eq!(stay.read_part::<Assignments>("a").await.unwrap(), expected);
}
