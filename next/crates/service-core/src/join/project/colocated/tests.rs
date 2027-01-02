use super::*;
use serde_json::json;

fn fixture(
    dir: &tempfile::TempDir,
) -> Result<(Journal, Attestation, StartSession, serde_json::Value)> {
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    db.write_with(|tx| {
        tx.execute_batch(
            "CREATE TABLE service_sessions(session TEXT PRIMARY KEY, registration BLOB);
        INSERT INTO service_sessions VALUES('n-one',NULL);",
        )?;
        super::super::install(tx)?;
        crate::join::calls::install(tx)?;
        crate::join::control::install(tx)?;
        tx.execute_batch(
            "INSERT INTO service_projects VALUES('n-one','worker','/source','/trees/n-one',NULL);
          INSERT INTO service_worktrees VALUES('n-one','n-one',NULL,'ticket');",
        )?;
        Ok(())
    })?;
    let launch = StartSession {
        session_id: "n-one".into(),
        provider: "antigravity".into(),
        provider_account_id: "00000000-0000-4000-8000-000000000001".parse().unwrap(),
        cwd: "/trees/n-one".into(),
        ..Default::default()
    };
    let request = Attestation {
        cwd: launch.cwd.clone(),
        pending: ColocatedPendingV1 {
            schema: 1,
            phase: "colocated_pending_v1".into(),
            session_id: launch.session_id.clone(),
            preparation_id: "colocated-n-one".into(),
            machine_id: "worker".into(),
            account_id: launch.provider_account_id.clone(),
            source_path: "/source".into(),
            workspace_id: "registered".into(),
        },
    };
    let answer = json!({"schema":1,"phase":"colocated_v1","pending":request.pending,"worktree_incarnation":"first",
    "workspace":{"id":"registered","worktree_id":"n-one","cwd":launch.cwd,"source_path":"/source"}});
    Ok((db, request, launch, answer))
}

#[test]
fn colocated_selection_survives_restart_and_cannot_be_replaced() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, request, mut launch, mut answer) = fixture(&dir)?;
    assert!(db.read_with(|tx| selection(tx, "worker", &launch)).is_err());
    request.finish(&db, Ok(&answer))?;
    drop(db);
    let db = Journal::open(&dir.path().join("db"), &dir.path().join("witness"))?;
    answer["worktree_incarnation"] = "replacement".into();
    assert!(request.finish(&db, Ok(&answer)).is_err());
    let selected = db.read_with(|tx| selection(tx, "worker", &launch))?;
    assert_eq!(
        serde_json::to_value(selected)?["worktree_incarnation"],
        "first"
    );
    assert!(db.read_with(|tx| selection(tx, "other", &launch)).is_err());
    launch.provider_account_id = Default::default();
    assert!(db.read_with(|tx| selection(tx, "worker", &launch)).is_err());
    Ok(())
}

#[test]
fn colocated_foreign_reply_holds_the_start() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, request, launch, mut answer) = fixture(&dir)?;
    answer["pending"]["session_id"] = "n-other".into();
    request.finish(&db, Ok(&answer))?;
    assert!(db.read_with(|tx| selection(tx, "worker", &launch)).is_err());
    db.read_with(|tx| {
        let why: String = tx.query_row(
            "SELECT failure FROM service_projects WHERE session='n-one' AND cwd IS NULL",
            [],
            |r| r.get(0),
        )?;
        assert!(why.contains("attestation failed"));
        Ok(())
    })
}

#[test]
fn deleted_checkout_attestation_is_obsolete() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, request, _, answer) = fixture(&dir)?;
    db.write_with(|tx| {
        tx.execute_batch("INSERT INTO service_tree_names VALUES('n-one'); DELETE FROM service_worktrees; DELETE FROM service_projects; DELETE FROM service_sessions;")?;
        Ok(())
    })?;
    request.finish(&db, Ok(&answer))?;
    db.read_with(|tx| {
        assert!(stored(tx, "n-one")?.is_none());
        Ok(())
    })
}

#[test]
fn colocated_retry_prepares_the_session_name_without_adopting_the_directory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, _, _, _) = fixture(&dir)?;
    db.write_with(|tx| {
        tx.execute_batch("
          UPDATE service_projects SET cwd=NULL,failure='check the directory';
          UPDATE service_worktrees SET candidate='/trees/n-one';")?;
        let reg=json!({"owner":{"Person":"owner"},"provider":"antigravity","digest":"fixture","creation":"create","scope":"project/account/demo"});
        tx.execute("UPDATE service_sessions SET registration=?",[serde_json::to_vec(&reg)?])?;
        Joined::choose_tree(tx,"n-one","retry","ticket")?;
        assert!(matches!(Joined::checkout_in(tx,"n-one")?, Checkout::Prepare(_,name,_) if name=="n-one"));
        Ok(())
    })
}
