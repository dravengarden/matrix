use super::*;

/// A run is read together with its session.
fn install(tx: &Transaction<'_>) -> Result<()> {
    super::install(tx)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_sessions(session TEXT PRIMARY KEY, registration BLOB NOT NULL)",
    )?;
    Ok(())
}

/// One look of the dispatcher.
fn tick(tx: &Transaction<'_>, now: u64) -> Result<Vec<String>> {
    let due = timing::due(tx, "one", now)?;
    let due: Vec<_> = due
        .into_iter()
        .map(|row| {
            let step = row.step(now);
            (row, step)
        })
        .collect();
    schedule::tick(tx, &due, now)
}

fn command(value: Value) -> AutomationCommand {
    serde_json::from_value(value).unwrap()
}

fn stage(tx: &Transaction<'_>, id: &str, window: u64) -> Result<()> {
    let q = command(
        json!({"action":"stage","id":id,"expected":0,"operation":"stage","plan":{
        "title":"Morning","account":"one","project":"demo","machine":"local","text":"report",
        "every_ms":3600000,"window_ms":window}}),
    );
    change(tx, "owner", id, &q, 0, false, Some("pin".into()))?;
    let mut challenge = command(json!({"action":"challenge","expected":1,"operation":"accept"}));
    assert!(change(tx, "owner", id, &challenge, 0, false, None).is_err());
    challenge.token = change(tx, "owner", id, &challenge, 0, true, None)?;
    challenge.action = A::Reject;
    assert!(change(tx, "owner", id, &challenge, 1, true, None).is_err());
    challenge.action = A::Approve;
    assert!(change(tx, "owner", id, &challenge, 120000, true, None).is_err());
    change(tx, "owner", id, &challenge, 0, true, None)?;
    assert!(change(tx, "owner", id, &challenge, 1, true, None).is_err());
    assert!(change(tx, "owner", id, &q, 1, true, Some("x".into())).is_err());
    Ok(())
}

#[test]
fn latest_due_once_across_restart_and_clock_steps() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("clock");
    let hour = 3_600_000;
    for now in [
        48 * hour + hour / 2,
        48 * hour + hour / 2,
        42 * hour,
        49 * hour,
        49 * hour,
    ] {
        let mut db = rusqlite::Connection::open(&path)?;
        let tx = db.transaction()?;
        install(&tx)?;
        if tx.query_row("SELECT count(*) FROM automations", [], |r| {
            r.get::<_, usize>(0)
        })? == 0
        {
            stage(&tx, "skip", 0)?;
            stage(&tx, "catch", hour)?;
        }
        tick(&tx, now)?;
        tx.execute("UPDATE automation_runs SET state='completed'", [])?;
        let n = tx.query_row("SELECT count(*) FROM automation_runs", [], |r| {
            r.get::<_, usize>(0)
        })?;
        assert_eq!(n, if now >= 49 * hour { 3 } else { 1 });
        assert_eq!(
            tx.query_row(
                "SELECT due FROM automation_runs WHERE id='catch' ORDER BY due LIMIT 1",
                [],
                |r| r.get::<_, u64>(0)
            )?,
            48 * hour
        );
        assert!(!schedule::enqueue(
            &tx,
            "owner",
            "catch",
            now,
            Some(48 * hour)
        )?);
        tx.commit()?;
    }
    Ok(())
}

#[test]
fn pause_limits_and_overlap_are_per_definition() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    stage(&tx, "one", 0)?;
    stage(&tx, "two", 0)?;
    for _ in 0..24 {
        assert!(schedule::enqueue(&tx, "owner", "one", 10, None)?);
        assert!(!schedule::enqueue(&tx, "owner", "one", 10, None)?);
        tx.execute("UPDATE automation_runs SET state='completed'", [])?;
    }
    assert!(!schedule::enqueue(&tx, "owner", "one", 1, None)?);
    assert!(schedule::enqueue(&tx, "owner", "two", 10, None)?);
    let pause = command(json!({"action":"pause","expected":2}));
    change(&tx, "owner", "one", &pause, 10, false, None)?;
    assert!(!schedule::enqueue(&tx, "owner", "one", 90_000_000, None)?);
    assert!(
        read(
            &tx,
            "foreign",
            &command(json!({"action":"show","id":"one"})),
            false
        )
        .is_err()
    );
    Ok(())
}

#[tasks::test]
async fn removed_account_keeps_the_run_without_starting_or_repeating() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        stage(tx, "report", 0)?;
        assert!(schedule::enqueue(tx, "owner", "report", 1, None)?);
        Ok(())
    })?;
    let mut service = Joined::new(db.clone(), Arc::default(), "one".into()).with_clock(|| 2);
    let run = command(json!({"action":"run","id":"report","expected":2,"operation":"again"}));
    assert!(service.automation("owner", run.clone(), &|| true).is_err());
    service.offers.automations = true;
    service.automation_tick().await?;
    service.automation_tick().await?;
    let show = command(json!({"action":"show","id":"report"}));
    let result = service.automation("owner", show, &|| false)?;
    assert_eq!(result.runs.len(), 1);
    assert_eq!(result.runs[0].state, "blocked");
    assert!(
        service
            .find_registration(&result.runs[0].session)?
            .is_none()
    );
    assert!(service.automation("owner", run.clone(), &|| false).is_err());
    let sent = service.automation("owner", run.clone(), &|| true)?;
    assert_eq!(sent, service.automation("owner", run, &|| true)?);
    Ok(())
}

#[test]
fn take_over_removes_only_the_list_marker() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    folders::install(&tx)?;
    install(&tx)?;
    stage(&tx, "one", 0)?;
    assert!(schedule::enqueue(&tx, "owner", "one", 1, None)?);
    let query = command(json!({"action":"show","id":"one"}));
    let before = read(&tx, "owner", &query, false)?;
    let session = &before.runs[0].session;
    assert_eq!(listed(&tx, session)?.unwrap().0, "Morning");
    tx.execute("INSERT INTO service_places VALUES(?,'')", [session])?;
    assert_eq!(listed(&tx, session)?, None);
    assert_eq!(read(&tx, "owner", &query, false)?, before);
    assert!(!schedule::enqueue(&tx, "owner", "one", 2, None)?);
    Ok(())
}

#[test]
fn catching_up_just_before_the_next_slot_does_not_start_a_burst() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    let hour = 3_600_000;
    stage(&tx, "late", hour)?;
    for now in [48 * hour - 1, 48 * hour, 48 * hour + 60_000, 49 * hour] {
        tick(&tx, now)?;
        let runs = read(
            &tx,
            "owner",
            &command(json!({"action":"show","id":"late"})),
            false,
        )?
        .runs;
        assert_eq!(runs.len(), if now == 49 * hour { 2 } else { 1 });
        assert_eq!(runs.last().unwrap().due, Some(47 * hour));
        tx.execute("UPDATE automation_runs SET state='completed'", [])?;
    }
    Ok(())
}

#[test]
fn resume_and_archive_require_distinct_recent_confirmation() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    stage(&tx, "job", 0)?;
    let write = |q: &AutomationCommand, fresh| change(&tx, "owner", "job", q, 5, fresh, None);
    write(&command(json!({"action":"pause","expected":2})), false)?;
    let mut q = command(json!({"action":"challenge_resume","expected":3,"operation":"one"}));
    q.token = write(&q, true)?;
    q.action = A::Archive;
    assert!(write(&q, true).is_err());
    q.action = A::Resume;
    assert!(write(&q, false).is_err());
    write(&q, true)?;
    let mut q = command(json!({"action":"challenge_archive","expected":4,"operation":"two"}));
    q.token = write(&q, true)?;
    q.action = A::Archive;
    write(&q, true)?;
    assert!(!schedule::enqueue(&tx, "owner", "job", 6, None)?);
    Ok(())
}

#[test]
fn deleting_a_run_does_not_refund_its_daily_or_due_slot() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    stage(&tx, "job", 0)?;
    for i in 1..=24 {
        assert!(schedule::enqueue(&tx, "owner", "job", i * 60000, Some(i))?);
        let session: String =
            tx.query_row("SELECT session FROM automation_runs", [], |r| r.get(0))?;
        forget(&tx, &session)?;
        tx.execute("DELETE FROM automation_runs", [])?;
    }
    assert!(!schedule::enqueue(
        &tx,
        "owner",
        "job",
        25 * 60000,
        Some(25)
    )?);
    assert!(!schedule::enqueue(
        &tx,
        "owner",
        "job",
        90_000_000,
        Some(24)
    )?);
    assert!(schedule::enqueue(
        &tx,
        "owner",
        "job",
        90_000_000,
        Some(25)
    )?);
    Ok(())
}

#[tasks::test]
async fn lost_intake_releases_next_slot_but_never_replays_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        stage(tx, "lost", 0)?;
        assert!(schedule::enqueue(tx, "owner", "lost", 1, Some(1))?);
        tx.execute("UPDATE automation_runs SET state='starting'", [])?;
        Ok(())
    })?;
    let mut service = Joined::new(db.clone(), Arc::default(), "one".into()).with_clock(|| 2);
    service.offers.automations = true;
    service.automation_tick().await?;
    service.automation_tick().await?;
    db.write_with(|tx| {
        let q = command(json!({"action":"show","id":"lost"}));
        let runs = read(tx, "owner", &q, false)?.runs;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].state, "unknown");
        assert!(!schedule::enqueue(tx, "owner", "lost", 70000, Some(1))?);
        assert!(schedule::enqueue(tx, "owner", "lost", 70000, Some(70000))?);
        Ok(())
    })
}

#[test]
fn prior_run_is_not_a_person_after_reopening() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let session = db.write_with(|tx| {
        stage(tx, "prior", 0)?;
        assert!(schedule::enqueue(tx, "owner", "prior", 1, None)?);
        let s: String = tx.query_row("SELECT session FROM automation_runs", [], |r| r.get(0))?;
        let reg = Registration {
            delegation: None,
            owner: Principal::Person("owner".into()),
            scope: Some("project/one/demo".into()),
            provider: "codex".into(),
            digest: "digest".into(),
            creation: s[2..].into(),
            idle_restart: true,
        };
        tx.execute(
            "INSERT INTO service_sessions VALUES(?,?)",
            (&s, serde_json::to_vec(&reg)?),
        )?;
        tx.execute(
            "INSERT INTO service_ops VALUES(?,?,?,NULL)",
            (
                &s,
                super::super::command(&reg.creation),
                serde_json::to_vec(&reg.owner)?,
            ),
        )?;
        Ok(s)
    })?;
    Joined::install_events(&db)?;
    let service = Joined::new(db, Arc::default(), "one".into());
    let reg = service.registration(&session)?;
    service.check_person(&Principal::Person("owner".into()), &session)?;
    assert!(
        service
            .check_person(&Principal::Person("other".into()), &session)
            .is_err()
    );
    assert!(!reg.owner.signed_in());
    assert!(
        !service
            .command_sender(&session, &super::super::command(&reg.creation), None)?
            .signed_in()
    );
    Ok(())
}

#[tasks::test]
async fn expired_queue_entry_is_skipped_before_intake() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        stage(tx, "old", 0)?;
        assert!(schedule::enqueue(tx, "owner", "old", 1, Some(1))?);
        Ok(())
    })?;
    let mut service = Joined::new(db.clone(), Arc::default(), "one".into()).with_clock(|| 60002);
    service.offers.automations = true;
    service.automation_tick().await?;
    let q = command(json!({"action":"show","id":"old"}));
    let result = service.automation("owner", q, &|| false)?;
    assert_eq!(result.runs[0].state, "skipped");
    assert!(
        service
            .find_registration(&result.runs[0].session)?
            .is_none()
    );
    Ok(())
}

fn finish(db: &Journal, service: &Joined, now: u64, state: &str) -> Result<bool> {
    let session = db.write_with(|tx| {
        if !schedule::enqueue(tx, "owner", "job", now, None)? {
            return Ok(None);
        }
        tx.execute(
            "UPDATE automation_runs SET state='starting' WHERE state='queued'",
            [],
        )?;
        Ok(Some(tx.query_row(
            "SELECT session FROM automation_runs WHERE state='starting'",
            [],
            |r| r.get::<_, String>(0),
        )?))
    })?;
    let Some(session) = session else {
        return Ok(false);
    };
    service.set_run(&session, "starting", state)?;
    Ok(true)
}

// contracts/actor-sdk-v1/automation/runs.ts `settle` and approval.ts
// `resume_circuit` of the old Matrix, with its default of five.
#[test]
fn five_failures_in_a_row_pause_until_a_person_resumes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| stage(tx, "job", 0))?;
    let service = Joined::new(db.clone(), Arc::default(), "one".into()).with_clock(|| 2);
    let row = || {
        let q = command(json!({"action":"list"}));
        Ok::<_, anyhow::Error>(
            db.read_with(|tx| read(tx, "owner", &q, false))?
                .rows
                .remove(0),
        )
    };
    // A success starts the count again. A run that never started does not.
    for state in [
        "failed",
        "failed",
        "failed",
        "failed",
        "completed",
        "failed",
        "failed",
        "skipped",
        "failed",
        "blocked",
        "cancelled",
        "failed",
    ] {
        assert!(finish(&db, &service, 10, state)?);
        assert_eq!(row()?.state, "active", "{state}");
    }
    assert!(finish(&db, &service, 11, "launch_unknown")?);
    let stopped = row()?;
    assert_eq!(
        (stopped.state.as_str(), stopped.due),
        ("circuit_open", None)
    );
    assert_eq!(stopped.revision, 3);
    assert!(!finish(&db, &service, 12, "completed")?);
    db.write_with(|tx| tick(tx, 48 * 3_600_000))?;
    let runs = |tx: &Transaction<'_>| {
        Ok(
            tx.query_row("SELECT count(*) FROM automation_runs", [], |r| {
                r.get::<_, usize>(0)
            })?,
        )
    };
    assert_eq!(db.read_with(runs)?, 13);

    let mut q = command(json!({"action":"challenge_resume","expected":3,"operation":"again"}));
    let write = |q: &AutomationCommand, fresh| {
        db.write_with(|tx| change(tx, "owner", "job", q, 20, fresh, None))
    };
    assert!(write(&q, false).is_err());
    q.token = write(&q, true)?;
    q.action = A::Resume;
    write(&q, true)?;
    let resumed = row()?;
    assert_eq!(resumed.state, "active");
    assert_eq!(resumed.due, Some(20 + 3_600_000));
    // The count starts at zero, and an ordinary pause is still a pause.
    for _ in 0..4 {
        assert!(finish(&db, &service, 21, "failed")?);
    }
    assert_eq!(row()?.state, "active");
    write(&command(json!({"action":"pause","expected":4})), false)?;
    assert_eq!(row()?.state, "paused");
    Ok(())
}

#[test]
fn owner_edit_after_rollback_skips_the_pending_proposal_revision() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    stage(&tx, "job", 0)?;
    tx.execute_batch(include_str!("proposals.sql"))?;
    tx.execute_batch(
        "INSERT INTO automation_revisions
         SELECT owner,id,3,plan,'proposal' FROM automations WHERE owner='owner' AND id='job';
         INSERT INTO automation_proposals VALUES('owner','job',3);",
    )?;
    let edit = command(json!({
        "action":"stage","id":"job","expected":2,"operation":"owner-edit",
        "plan":{"title":"Edited","account":"one","project":"demo","machine":"local",
                "text":"owner edit","every_ms":3600000,"window_ms":0}
    }));
    // Recreate the reader's view. Only the writer knows the proposal pointer.
    tx.execute_batch("ALTER TABLE automation_proposals RENAME TO later_proposals")?;
    change(&tx, "owner", "job", &edit, 10, false, Some("page".into()))?;
    tx.execute_batch("ALTER TABLE later_proposals RENAME TO automation_proposals")?;
    let actual: (u64, String, String, u64, String) = tx.query_row(
        "SELECT a.revision,a.title,a.binding,p.revision,r.binding FROM automations a
         JOIN automation_proposals p USING(owner,id)
         JOIN automation_revisions r ON r.owner=p.owner AND r.id=p.id AND r.revision=p.revision
         WHERE a.owner='owner' AND a.id='job'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    assert_eq!(
        actual,
        (4, "Edited".into(), "page".into(), 3, "proposal".into())
    );
    assert!(change(&tx, "owner", "job", &edit, 11, false, Some("page".into())).is_err());
    // Coming forward must allow confirmation of the newer owner edit.
    let q = command(json!({"action":"show","id":"job"}));
    let view = read(&tx, "owner", &q, true)?;
    assert_eq!(view.rows[0].proposal, None);
    assert_eq!(view.plan.unwrap().text, "owner edit");
    let mut accept = command(json!({"action":"challenge","expected":4,"operation":"accept-edit"}));
    accept.token = change(&tx, "owner", "job", &accept, 20, true, None)?;
    accept.action = A::Approve;
    change(&tx, "owner", "job", &accept, 21, true, None)?;
    assert_eq!(read(&tx, "owner", &q, true)?.rows[0].state, "active");
    Ok(())
}

#[test]
fn agent_proposal_preserves_approved_schedule_until_acceptance() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    stage(&tx, "daily", 0)?;
    let proposal = command(json!({"action":"stage","id":"daily","expected":2,"plan":{
        "title":"Replacement","account":"one","project":"demo","machine":"local","text":"new",
        "every_ms":7200000,"window_ms":0}}));
    change(
        &tx,
        "owner",
        "daily",
        &proposal,
        100,
        false,
        Some("new-pin".into()),
    )?;
    let approved = || {
        tx.query_row(
            "SELECT title,state,revision,due FROM automations WHERE owner='owner' AND id='daily'",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, Option<u64>>(3)?,
                ))
            },
        )
    };
    assert_eq!(
        approved()?,
        ("Morning".into(), "active".into(), 2, Some(3600000))
    );
    tick(&tx, 3600000)?;
    assert_eq!(
        tx.query_row("SELECT title FROM automation_runs", [], |r| r
            .get::<_, String>(0))?,
        "Morning"
    );
    let read_proposal = || read(&tx, "owner", &proposal, false);
    let first = read_proposal()?;
    assert_eq!(first.rows[0].proposal, Some(3));
    assert_eq!(first.plan.unwrap().text, "report");
    assert_eq!(first.proposed_plan.unwrap().text, "new");
    let mut confirm = command(json!({"action":"challenge","expected":3,"operation":"first"}));
    confirm.token = change(&tx, "owner", "daily", &confirm, 3600001, true, None)?;
    confirm.action = A::Approve;
    change(
        &tx,
        "owner",
        "daily",
        &proposal,
        3600002,
        false,
        Some("new-pin".into()),
    )?;
    assert!(change(&tx, "owner", "daily", &confirm, 3600003, true, None).is_err());
    let mut reject =
        command(json!({"action":"challenge_reject","expected":4,"operation":"reject"}));
    reject.token = change(&tx, "owner", "daily", &reject, 3600004, true, None)?;
    reject.action = A::Reject;
    change(&tx, "owner", "daily", &reject, 3600005, true, None)?;
    assert_eq!(
        approved()?,
        ("Morning".into(), "active".into(), 2, Some(7200000))
    );
    assert!(read_proposal()?.proposed_plan.is_none());
    change(
        &tx,
        "owner",
        "daily",
        &proposal,
        3600006,
        false,
        Some("new-pin".into()),
    )?;
    let mut accept = command(json!({"action":"challenge","expected":5,"operation":"accept-new"}));
    accept.token = change(&tx, "owner", "daily", &accept, 3600007, true, None)?;
    accept.action = A::Approve;
    assert!(change(&tx, "owner", "daily", &accept, 3600008, false, None).is_err());
    change(&tx, "owner", "daily", &accept, 3600008, true, None)?;
    assert_eq!(
        approved()?,
        ("Replacement".into(), "active".into(), 6, Some(10800008))
    );
    assert!(change(&tx, "owner", "daily", &accept, 3600009, true, None).is_err());
    Ok(())
}

#[test]
fn pause_invalidates_proposal_confirmation_and_approval_does_not_resume() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    stage(&tx, "daily", 0)?;
    let proposal = command(json!({"action":"stage","id":"daily","expected":2,"plan":{
        "title":"Replacement","account":"one","project":"demo","machine":"local","text":"new",
        "every_ms":7200000,"window_ms":0}}));
    change(
        &tx,
        "owner",
        "daily",
        &proposal,
        100,
        false,
        Some("new-pin".into()),
    )?;
    let mut q = command(json!({"action":"challenge","expected":3,"operation":"approval"}));
    q.token = change(&tx, "owner", "daily", &q, 101, true, None)?;
    let pause = command(json!({"action":"pause","expected":2,"operation":"pause"}));
    change(&tx, "owner", "daily", &pause, 102, false, None)?;
    q.action = A::Approve;
    assert!(change(&tx, "owner", "daily", &q, 103, true, None).is_err());
    q.action = A::Challenge;
    q.token = change(&tx, "owner", "daily", &q, 104, true, None)?;
    q.action = A::Approve;
    change(&tx, "owner", "daily", &q, 105, true, None)?;
    let after = read(&tx, "owner", &proposal, true)?;
    assert_eq!(after.rows[0].state, "paused");
    assert_eq!(after.rows[0].due, None);
    assert_eq!(after.plan.unwrap().text, "new");
    assert!(after.proposed_plan.is_none());
    Ok(())
}

#[tasks::test]
async fn a_run_or_a_schedule_that_cannot_be_read_holds_up_no_other_one() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let hour = 3_600_000;
    let mut service =
        Joined::new(db.clone(), Arc::default(), "one".into()).with_clock(move || 49 * hour);
    db.write_with(|tx| {
        for id in ["bad", "good", "odd"] {
            stage(tx, id, hour)?;
        }
        tx.execute("UPDATE automations SET every_ms=0,due=0 WHERE id='odd'", [])?;
        assert!(schedule::enqueue(tx, "owner", "bad", 0, Some(1))?);
        assert!(schedule::enqueue(tx, "owner", "good", 48 * hour, Some(2))?);
        tx.execute(
            "UPDATE automation_runs SET plan=CAST('x' AS BLOB) WHERE id='bad'",
            [],
        )?;
        Ok(())
    })?;
    service.offers.automations = true;
    service.automation_tick().await?;
    let states = db.read_with(|tx| {
        let mut q = tx.prepare("SELECT id,state FROM automation_runs ORDER BY id")?;
        Ok(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(String, String)>>>()?)
    })?;
    assert_eq!(states[0], ("bad".into(), "queued".into()));
    assert!(
        states[1].0 == "good" && states[1].1 != "queued",
        "{states:?}"
    );
    let faults = service.dispatch_faults().context("not shown")?;
    // The run that cannot be read, and the schedule with an impossible interval.
    assert_eq!(faults["sessions"], 2, "{faults}");
    assert_eq!(faults["steps"], json!(["automations"]));
    assert_eq!(faults["whole"], json!([]));
    Ok(())
}

#[test]
fn a_cron_plan_runs_once_a_slot_and_an_older_release_never_starts_it() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    let hour = 3_600_000;
    // Each day at nine in Shanghai is one in the morning in UTC.
    let mut q = command(json!({"action":"stage","id":"daily","expected":0,"plan":{
        "title":"Daily","account":"one","project":"demo","machine":"local","text":"report",
        "every_ms":0,"window_ms":0,"cron":"0 9 * * *","timezone":"Asia/Shanghai","preset":"luna-6-low"}}));
    let asked = q.plan.clone().context("plan")?;
    timing::check(&asked)?;
    let (_, pin) = timing::stored(&asked, "pin".into())?;
    change(&tx, "owner", "daily", &q, 0, false, Some(pin))?;
    q = command(json!({"action":"challenge","expected":1,"operation":"accept"}));
    q.token = change(&tx, "owner", "daily", &q, 0, true, None)?;
    q.action = A::Approve;
    change(&tx, "owner", "daily", &q, 0, true, None)?;

    let show = command(json!({"action":"show","id":"daily"}));
    let shown = read(&tx, "owner", &show, false)?;
    assert_eq!(shown.plan, Some(asked));
    assert_eq!(shown.rows[0].due, Some(hour));
    // The release before this one reads the row and finds a foreign binding.
    let (plan, binding): (String, String) = tx.query_row(
        "SELECT CAST(plan AS TEXT),binding FROM automations",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(
        !["cron", "timezone", "preset"]
            .iter()
            .any(|key| plan.contains(key))
    );
    assert!(binding != "pin" && binding.starts_with("pin "));

    let runs = |now| -> Result<(Vec<u64>, Option<u64>)> {
        assert!(tick(&tx, now)?.is_empty());
        tx.execute("UPDATE automation_runs SET state='completed'", [])?;
        let shown = read(&tx, "owner", &show, false)?;
        let slots = shown.runs.iter().filter_map(|run| run.due).collect();
        Ok((slots, shown.rows[0].due))
    };
    assert_eq!(runs(hour - 1)?, (vec![], Some(hour)));
    assert_eq!(runs(hour)?, (vec![hour], Some(25 * hour)));
    assert_eq!(runs(hour + 1)?, (vec![hour], Some(25 * hour)));
    // Three days away and an hour late: the slot is skipped, not made up.
    assert_eq!(runs(74 * hour)?, (vec![hour], Some(97 * hour)));
    assert_eq!(
        runs(97 * hour + 60_000)?,
        (vec![97 * hour, hour], Some(121 * hour))
    );
    Ok(())
}

/// An interval has the rule of the old Matrix from its next approval on. One
/// that was approved before never runs more often because of an update.
#[test]
fn an_interval_loses_its_daily_count_only_with_a_new_approval() -> Result<()> {
    let plan = json!({"title":"Often","account":"one","project":"demo","machine":"local",
        "text":"report","every_ms":300_000,"window_ms":0});
    for (counted, most, ran) in [(true, 24, 24), (false, 288, 30)] {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        install(&tx)?;
        let mut q = command(json!({"action":"stage","id":"often","expected":0,"plan":plan}));
        let asked = q.plan.clone().context("plan")?;
        // The release before this one stored the digest alone.
        let pin = if counted {
            "pin".into()
        } else {
            timing::stored(&asked, "pin".into())?.1
        };
        assert_eq!(timing::digest_of(&pin), "pin");
        change(&tx, "owner", "often", &q, 0, false, Some(pin))?;
        let show = command(json!({"action":"show","id":"often"}));
        let shown = read(&tx, "owner", &show, false)?;
        assert_eq!((shown.runs_a_day, shown.plan), (Some(most), Some(asked)));
        q = command(json!({"action":"challenge","expected":1,"operation":"accept"}));
        q.token = change(&tx, "owner", "often", &q, 0, true, None)?;
        q.action = A::Approve;
        change(&tx, "owner", "often", &q, 0, true, None)?;
        for slot in 1..=30 {
            tick(&tx, slot * 300_000)?;
            tx.execute("UPDATE automation_runs SET state='completed'", [])?;
        }
        let runs: u64 = tx.query_row("SELECT count(*) FROM automation_runs", [], |r| r.get(0))?;
        assert_eq!(runs, ran);
    }
    Ok(())
}

/// Every five minutes is 288 times a day, and its approval says so. One that
/// an older release made active without a time waits for a person, visibly.
#[test]
fn a_cron_plan_has_no_daily_limit_and_never_stands_still() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    let q = command(json!({"action":"stage","id":"often","expected":0,"plan":{
        "title":"Often","account":"one","project":"demo","machine":"local","text":"report",
        "every_ms":0,"window_ms":0,"cron":"*/5 * * * *","timezone":"UTC"}}));
    let asked = q.plan.clone().context("plan")?;
    let (_, pin) = timing::stored(&asked, "pin".into())?;
    assert_eq!(timing::a_day(&asked, &pin), Some(288));
    change(&tx, "owner", "often", &q, 0, false, Some(pin))?;
    let decide = |ask: &str, act: A, expected: u64, now: u64| -> Result<()> {
        let mut q = command(json!({"action":ask,"expected":expected,"operation":"accept"}));
        q.token = change(&tx, "owner", "often", &q, now, true, None)?;
        q.action = act;
        change(&tx, "owner", "often", &q, now, true, None)?;
        Ok(())
    };
    decide("challenge", A::Approve, 1, 0)?;
    let row = || -> Result<(u64, String, Option<u64>)> {
        Ok(
            tx.query_row("SELECT revision,state,due FROM automations", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?,
        )
    };
    let step = 300_000;
    for slot in 1..=30 {
        tick(&tx, slot * step)?;
        tx.execute("UPDATE automation_runs SET state='completed'", [])?;
    }
    let runs: u64 = tx.query_row("SELECT count(*) FROM automation_runs", [], |r| r.get(0))?;
    assert_eq!(runs, 30);
    timing::stop_unseen(&tx)?;
    assert_eq!(row()?, (2, "active".into(), Some(31 * step)));
    tx.execute("UPDATE automations SET due=NULL", [])?;
    timing::stop_unseen(&tx)?;
    assert_eq!(row()?, (3, "paused".into(), None));
    decide("challenge_resume", A::Resume, 3, 40 * step)?;
    assert_eq!(row()?, (4, "active".into(), Some(41 * step)));
    Ok(())
}

/// Staged here, approved by the release before, which shows neither the preset
/// nor the limit and copies the binding unread, and then opened here again.
#[test]
fn an_approval_on_the_older_release_starts_nothing_until_it_is_seen_here() -> Result<()> {
    for every in [0, 3_600_000] {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        install(&tx)?;
        let q = command(json!({"action":"stage","id":"job","expected":0,"plan":{
            "title":"Job","account":"one","project":"demo","machine":"local","text":"report",
            "every_ms":every,"window_ms":0,"preset":"luna-6-low"}}));
        let (_, pin) = timing::stored(q.plan.as_ref().context("plan")?, "pin".into())?;
        change(&tx, "owner", "job", &q, 0, false, Some(pin))?;
        // What an approval there writes.
        let due = (every > 0).then_some(every);
        tx.execute(
            "UPDATE automations SET state='active',revision=2,due=?",
            [due],
        )?;
        timing::stop_unseen(&tx)?;
        let show = command(json!({"action":"show","id":"job"}));
        let shown = read(&tx, "owner", &show, false)?;
        let row = &shown.rows[0];
        assert_eq!((row.state.as_str(), row.due), ("paused", None));
        assert!(shown.paused_why.is_some_and(|why| why.contains("older")));
        assert!(shown.runs_with.is_some_and(|runs| runs.contains("low")));
        assert!(!schedule::enqueue(&tx, "owner", "job", 1, None)?);

        let mut q = command(json!({"action":"challenge_resume","expected":3,"operation":"seen"}));
        q.token = change(&tx, "owner", "job", &q, 10, true, None)?;
        q.action = A::Resume;
        change(&tx, "owner", "job", &q, 10, true, None)?;
        timing::stop_unseen(&tx)?;
        let shown = read(&tx, "owner", &show, false)?;
        assert_eq!(shown.rows[0].state, "active");
        assert_eq!(shown.rows[0].due, due.map(|at| at + 10));
        assert!(schedule::enqueue(&tx, "owner", "job", 20, None)?);
    }
    Ok(())
}

#[test]
fn a_pause_between_the_calculation_and_the_write_starts_nothing() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    stage(&tx, "report", 0)?;
    let hour = 3_600_000;
    let due: Vec<_> = timing::due(&tx, "one", hour)?
        .into_iter()
        .map(|row| {
            let step = row.step(hour);
            (row, step)
        })
        .collect();
    assert_eq!(due.len(), 1);
    let pause = command(json!({"action":"pause","expected":2}));
    change(&tx, "owner", "report", &pause, hour, false, None)?;
    schedule::tick(&tx, &due, hour)?;
    let show = command(json!({"action":"show","id":"report"}));
    let shown = read(&tx, "owner", &show, false)?;
    assert!(shown.runs.is_empty() && shown.rows[0].due.is_none());
    Ok(())
}
