//! Offline predecessor check. Only the disposable directory supplied by the
//! release gate is opened. Never start a listener, Pack, provider or Machine.
#[allow(dead_code)]
mod generated;
#[cfg(test)]
mod live;
use super::{Joined, Principal, Registration};
use actor_contract as a;
use anyhow::{Context, Result, bail, ensure};
use ledger::Journal;
use rusqlite::{Connection, Row};
use std::{fs, path::Path};

/// The gate supplies a stopped copy and the corresponding witness pair.
/// Journal::open can reconcile the copy and recover reserved attempts.
pub fn check(root: &Path) -> Result<()> {
    let _: crate::host::Config = serde_json::from_slice(&fs::read(root.join("config"))?)
        .context("predecessor cannot decode settings")?;
    let ledger = root.join("ledger");
    let path = ledger.join("ledger.sqlite");
    ensure!(
        path.is_file() && !path.is_symlink() && !ledger.is_symlink(),
        "missing stopped copy"
    );
    let db = Connection::open_with_flags(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; BEGIN")?;
    ensure!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 3,
        "unknown ledger format"
    );
    schema(&db)?;
    contents(&db)?;
    drop(db);
    let journal = Journal::open(&ledger, &root.join("generation"))?;
    ensure!(!journal.needs_review(), "ledger witness needs review");
    Joined::install_events(&journal)?;
    println!("project-ledger-v2 readable");
    Ok(())
}

/// A ledger with every table that any configuration of this service installs.
pub(super) fn reference() -> Result<(tempfile::TempDir, Connection)> {
    // Derive the native table shapes from the predecessor's own installers.
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("empty");
    let fresh = Journal::create(&dir, &tmp.path().join("generation"))?;
    Joined::install_events(&fresh)?;
    // The host installs these lazily when their offers are configured.
    // Install them only on this disposable reference ledger.
    fresh.write_with(super::control::routes::install)?;
    fresh.write_with(super::transfer::install)?;
    fresh.write_with(super::renewal::install)?;
    fresh.write_with(super::project::install_cleanup)?;
    fresh.write_with(crate::host::install_reader_schema)?;
    fresh.backup(tmp.path())?;
    drop(fresh);
    let expected = Connection::open(dir.join("ledger.sqlite"))?;
    expected.execute_batch(include_str!("../../host/login/schema.sql"))?;
    for installer in [
        include_str!("../../host/login/resets.sql"),
        include_str!("../automations/proposals.sql"),
        include_str!("../image_cleanup.sql"),
        session_push::SCHEMA,
        crate::execution::SCHEMA,
        crate::host::ROUTES_SCHEMA,
        crate::host::extension::SCHEMA,
        crate::host::UPGRADE_SCHEMA,
    ] {
        expected.execute_batch(installer)?;
    }
    Ok((tmp, expected))
}

#[cfg(test)]
pub(super) fn sources() -> Result<Vec<std::path::PathBuf>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = std::process::Command::new(root.join("tools/workspace-sources")).output()?;
    ensure!(output.status.success(), "cannot list workspace sources");
    Ok(String::from_utf8(output.stdout)?
        .lines()
        .map(|dir| root.join(dir))
        .collect())
}

/// Every ledger table that the sources of this service create, also one that only
/// some configurations or older releases install, and whether its rows have numbers.
#[cfg(test)]
pub(super) fn written() -> Result<std::collections::BTreeMap<String, bool>> {
    let mut left = sources()?;
    let mut written = std::collections::BTreeMap::new();
    while let Some(path) = left.pop() {
        let name = path
            .file_name()
            .context("name")?
            .to_string_lossy()
            .into_owned();
        if ["tests", "tests.rs"].contains(&name.as_str())
            || path.ends_with("service-core/src/join/return_check")
            || path.ends_with("service-core/src/join/purge.rs")
        {
            continue;
        }
        if path.is_dir() {
            for entry in fs::read_dir(&path)? {
                left.push(entry?.path());
            }
        } else if name.ends_with(".rs") || name.ends_with(".sql") {
            let text = fs::read_to_string(&path)?;
            for part in text.split("CREATE TABLE ").skip(1) {
                let part = part.strip_prefix("IF NOT EXISTS ").unwrap_or(part);
                let end = part.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
                let table = &part[..end.unwrap_or(part.len())];
                // Cache::open creates this table on ui-history.sqlite only.
                // Keep checking every other declaration, including any table
                // called ui that appears in the reference ledger itself.
                if table == "ui" && path.ends_with("service-core/src/host/storage/ui_history.rs") {
                    continue;
                }
                // Store::open creates these on node.sqlite of a node only. A
                // node has no release to go back to: its copy is made anew.
                if ["facts", "answers", "stands"].contains(&table)
                    && path.ends_with("service-core/src/join/facts.rs")
                {
                    continue;
                }
                let whole = part.split(';').next().unwrap_or(part);
                *written.entry(table.to_owned()).or_insert(true) &=
                    !whole.contains("WITHOUT ROWID");
            }
        }
    }
    Ok(written)
}

/// An unfamiliar structure left behind by a newer service matters only
/// when there is state this reader would overlook.
pub(super) fn unknown_has_rows(db: &Connection, name: &str) -> Result<bool> {
    let quoted = name.replace('"', "\"\"");
    let query = format!(r#"SELECT EXISTS(SELECT 1 FROM main."{quoted}")"#);
    Ok(db.query_row(&query, [], |r| r.get(0))?)
}

/// List recognized tables on a stopped copy. Unknown empty structures can
/// be left behind on return, but they must not count as recognized.
pub fn schema(db: &Connection) -> Result<std::collections::BTreeSet<String>> {
    let (_tmp, expected) = reference()?;
    schema_against(db, &expected)
}
fn schema_against(
    db: &Connection,
    expected: &Connection,
) -> Result<std::collections::BTreeSet<String>> {
    let mut recognized = std::collections::BTreeSet::new();
    let mut stmt = db.prepare("SELECT name FROM sqlite_schema WHERE type='table'")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let columns = |db: &Connection| -> Result<std::collections::BTreeSet<String>> {
            let mut cols = db.prepare("SELECT name FROM pragma_table_xinfo(?1)")?;
            Ok(cols
                .query_map([&name], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let known = columns(expected)?;
        if known.is_empty() || !columns(db)?.is_subset(&known) {
            ensure!(
                !unknown_has_rows(db, &name)?,
                "unknown table or column in {name}"
            );
        } else {
            recognized.insert(name);
        }
    }
    Ok(recognized)
}

fn scan(db: &Connection, query: &str, check: impl Fn(&Row<'_>) -> Result<()>) -> Result<()> {
    let mut stmt = db.prepare(query)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        check(row).with_context(|| {
            format!(
                "{} in {}",
                row.get::<_, String>(0).unwrap_or_default(),
                query.split(" FROM ").nth(1).unwrap_or("ledger")
            )
        })?;
    }
    Ok(())
}

fn control(kind: &str, payload: &str) -> Result<()> {
    match kind {
        "end" | "end_worker" | "end_cancel" => {
            if serde_json::from_str::<crate::generated::EndWorker>(payload).is_err() {
                let mut value: serde_json::Value = serde_json::from_str(payload)?;
                // Native recovery derives a namespaced operation from the
                // original public ID. Validate that ID and every other field
                // against the public contract without changing the ledger.
                if let Some(op) = value["operation"].as_str()
                    && let Some(id) = op
                        .strip_prefix("again-end/")
                        .or_else(|| op.strip_prefix("trash-end/"))
                {
                    value["operation"] = id.into();
                    serde_json::from_value::<crate::generated::EndWorker>(value)?;
                    return Ok(());
                }
                ensure!(
                    value.as_object().is_some_and(|v| v.len() == 2)
                        && value["session"].is_string()
                        && value["worker"].is_string(),
                    "unknown end"
                );
            }
        }
        "steer" => {
            serde_json::from_str::<crate::generated::Steer>(payload)?;
        }
        "aside" => {
            serde_json::from_str::<crate::generated::SideAsk>(payload)?;
        }
        _ => bail!("unknown actor {kind}"),
    }
    Ok(())
}

fn effect(e: &a::Effect) -> Result<()> {
    let raw = &e.payload;
    match e.kind.as_str() {
        "start_worker" => {
            serde_json::from_str::<generated::StartPayload>(raw)?;
        }
        "write_prompt" => {
            serde_json::from_str::<generated::WritePayload>(raw)?;
        }
        "stop" => {
            serde_json::from_str::<generated::StopPayload>(raw)?;
        }
        "answer_permission" => {
            serde_json::from_str::<a::AnswerIntent>(raw)?;
        }
        ledger::ERASED if raw.is_empty() => {}
        kind => control(kind, raw)?,
    }
    Ok(())
}

fn input(actor: &str, payload: &[u8]) -> Result<()> {
    let (kind, _) = actor.split_once(':').context("unknown actor")?;
    ensure!(
        matches!(kind, "session" | "end" | "steer" | "aside"),
        "unknown actor"
    );
    match serde_json::from_slice::<a::Input>(payload)? {
        a::Input::Message(m) if kind != "session" => control(kind, &m.payload)?,
        a::Input::Message(m) => {
            if serde_json::from_str::<generated::Command>(&m.payload).is_err() {
                serde_json::from_str::<generated::NativeCommand>(&m.payload)?;
            }
        }
        a::Input::WorkerEvent(m) => {
            serde_json::from_str::<generated::Worker>(&m.payload)?;
        }
        a::Input::EffectResult(_) => {}
        a::Input::Timer(_) => {}
    }
    Ok(())
}

/// Read every actor record, including paired commands that bypass the Pack.
/// The host test harness also checks the stopped ledgers of individual scenarios.
pub fn actor_records(db: &Connection) -> Result<()> {
    scan(db, "SELECT actor,body FROM log", |r| {
        let turn: a::Turn = serde_json::from_slice(r.get_ref(1)?.as_blob()?)?;
        ensure!(
            turn.actor == r.get::<_, String>(0)? && turn.proposal.messages.is_empty(),
            "unknown actor or output"
        );
        let (kind, session) = turn.actor.split_once(':').context("unknown actor")?;
        // What is left of a session that was deleted for good.
        if turn.proposal.state.is_empty() && turn.proposal.effects.is_empty() {
            ensure!(
                matches!(kind, "session" | "end" | "steer" | "aside"),
                "unknown actor"
            );
        } else if kind == "session" {
            let state: generated::State = serde_json::from_str(&turn.proposal.state)?;
            ensure!(state.session == session, "session mismatch");
        } else {
            ensure!(
                matches!(kind, "end" | "steer" | "aside") && turn.proposal.state == "{}",
                "unknown control state"
            );
        }
        turn.proposal.effects.iter().try_for_each(effect)
    })?;
    scan(db, "SELECT recipient,payload,answer FROM deliveries", |r| {
        input(r.get_ref(0)?.as_str()?, r.get_ref(1)?.as_blob()?)?;
        if let Some(body) = r.get_ref(2)?.as_blob_or_null()? {
            serde_json::from_slice::<a::CommandAnswer>(body)?;
        }
        Ok(())
    })?;
    scan(
        db,
        "SELECT actor,payload FROM effects JOIN log USING(receipt)",
        |r| effect(&serde_json::from_slice(r.get_ref(1)?.as_blob()?)?),
    )?;
    scan(
        db,
        "SELECT destination,outcome FROM attempts WHERE outcome IS NOT NULL",
        |r| {
            serde_json::from_slice::<a::Outcome>(r.get_ref(1)?.as_blob()?)?;
            Ok(())
        },
    )?;
    Ok(())
}

fn has(db: &Connection, table: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [table],
        |r| r.get(0),
    )?)
}

/// Exercise the same decoders on stopped host fixtures as on a return copy.
/// Older ledgers can predate any of the optional tables.
pub fn records(db: &Connection) -> Result<()> {
    actor_records(db)?;
    // A stopped copy from before close has no such table. When present
    // every key must still decode as a public close, even before Create.
    if db.table_exists(None, "service_closed")? {
        scan(db, "SELECT session,operation FROM service_closed", |r| {
            serde_json::from_value::<crate::generated::Close>(serde_json::json!({
                "tag":"close", "session":r.get_ref(0)?.as_str()?, "operation":r.get_ref(1)?.as_str()?
            }))?;
            Ok(())
        })?;
    }
    for table in ["automations", "automation_runs", "automation_revisions"] {
        if has(db, table)? {
            scan(db, &format!("SELECT id,plan,binding FROM {table}"), |r| {
                let plan = r.get_ref(1)?.as_blob()?;
                super::automations::timing::plan(plan, r.get_ref(2)?.as_str()?)?;
                Ok(())
            })?;
        }
    }
    if has(db, "automation_ops")? {
        scan(db, "SELECT operation,result FROM automation_ops", |r| {
            serde_json::from_slice::<crate::generated::AutomationResult>(r.get_ref(1)?.as_blob()?)?;
            Ok(())
        })?;
    }
    for (table, column, kinds) in [
        (
            "automations",
            "state",
            &["pending", "active", "paused", "rejected", "archived"][..],
        ),
        (
            "automation_runs",
            "state",
            &[
                "queued",
                "starting",
                "running",
                "unknown",
                "ended",
                "completed",
                "cancelled",
                "skipped",
                "blocked",
                "failed",
                "launch_unknown",
            ],
        ),
        ("service_trash_waits", "kind", &["last", "draft", "folder"]),
    ] {
        if has(db, table)? {
            scan(db, &format!("SELECT DISTINCT {column} FROM {table}"), |r| {
                ensure!(kinds.contains(&r.get_ref(0)?.as_str()?), "unknown {column}");
                Ok(())
            })?;
        }
    }
    Ok(())
}

/// An event that was stored as undecodable on purpose, for example one that an
/// agent nested too deeply. Everything around its body must still be whole.
fn marked(session: &str, epoch: &str, seq: u64, raw: &str) -> Result<()> {
    use machine_wire::{Frame, MachineFrame};
    let frame = machine_wire::decode_report(raw)
        .map_err(|_| anyhow::anyhow!("damaged undecodable event"))?;
    ensure!(
        matches!(frame, MachineFrame::Runtime { frame: Frame::WorkerEvent {
            session_id, worker_epoch, runtime_seq, .. } }
            if session_id == session && worker_epoch == epoch && runtime_seq == seq),
        "foreign undecodable event"
    );
    Ok(())
}

pub(super) fn contents(db: &Connection) -> Result<()> {
    records(db)?;
    scan(db, "SELECT scope,state FROM snapshots", |r| {
        account_authority::State::read(r.get_ref(1)?.as_blob()?).map_err(anyhow::Error::msg)?;
        Ok(())
    })?;
    scan(
        db,
        "SELECT session,epoch,frame,seq,o.seq IS NOT NULL FROM transcript_events
         LEFT JOIN transcript_opaque o USING(session,epoch,seq)",
        |r| {
            let (session, epoch) = (r.get_ref(0)?.as_str()?, r.get_ref(1)?.as_str()?);
            if r.get(4)? {
                return marked(session, epoch, r.get(3)?, r.get_ref(2)?.as_str()?);
            }
            transcript::Stream::new(session, epoch)?.decode(r.get(2)?)?;
            Ok(())
        },
    )?;
    scan(db, "SELECT session,principal FROM service_reviews", |r| {
        super::receipt::decode(r.get_ref(1)?.as_blob()?)
    })?;
    for query in [
        "SELECT session,name,initial,desired FROM service_options",
        "SELECT session,name,initial,desired FROM service_modes",
        "SELECT session,name,NULL,value FROM service_changes",
    ] {
        scan(db, query, |r| {
            let name = r.get_ref(1)?.as_str()?;
            for index in [2, 3] {
                if let Some(s) = r.get_ref(index)?.as_str_or_null()? {
                    let value = super::options::stored(name, s)?;
                    if name == super::modes::OPTION {
                        super::modes::rank(&value)?;
                    }
                }
            }
            Ok(())
        })?;
    }
    macro_rules! decode {
        ($query:literal,$ty:ty) => {
            scan(db, $query, |r| {
                serde_json::from_slice::<$ty>(r.get_ref(1)?.as_bytes()?)?;
                Ok(())
            })?
        };
    }
    decode!(
        "SELECT session,body FROM service_past_workers",
        machine_link::View
    );
    decode!(
        "SELECT scope,body FROM link_reports",
        account_authority::Report
    );
    decode!(
        "SELECT session,metadata FROM message_pins",
        crate::generated::PinMeta
    );
    decode!(
        "SELECT session,binding FROM service_colocated",
        machine_wire::execution::ColocatedBindingV1
    );
    extra(db)?;
    decode!(
        "SELECT session,registration FROM service_sessions",
        Registration
    );
    decode!("SELECT session,principal FROM service_ops", Principal);
    decode!("SELECT session,caller FROM service_again", Principal);
    decode!("SELECT session,body FROM link_views", machine_link::View);
    decode!(
        "SELECT destination,action FROM link_targets JOIN attempts ON id=attempt_id",
        machine_link::Action
    );
    decode!(
        "SELECT session,body FROM service_drafts WHERE body IS NOT NULL",
        super::uploads::More
    );
    decode!(
        "SELECT session,body FROM service_prompt_more",
        super::uploads::More
    );
    decode!(
        "SELECT scope,reading FROM settings_turn",
        crate::account_contract::TurnReading
    );
    decode!(
        "SELECT scope,binding FROM native_logins",
        crate::host::Binding
    );
    if has(db, "push_devices")? {
        decode!(
            "SELECT generation,keys FROM push_devices",
            session_push::Keys
        );
    }
    if has(db, "push_queue")? {
        decode!(
            "SELECT generation,body FROM push_queue",
            session_push::Notice
        );
    }
    if has(db, "execution_sessions")? {
        decode!(
            "SELECT session,state FROM execution_sessions",
            crate::execution::State
        );
    }
    Ok(())
}

fn extra(db: &Connection) -> Result<()> {
    decode_state_columns(db)?;
    scan(
        db,
        "SELECT caller,purpose,state,notice FROM agent_calls",
        |r| {
            use crate::generated::{CallNotice, CallPurpose, CallState};
            ensure!(
                CallPurpose::try_from(r.get::<_, String>(1)?).is_ok()
                    && CallState::try_from(r.get::<_, String>(2)?).is_ok()
                    && CallNotice::try_from(r.get::<_, String>(3)?).is_ok(),
                "unknown call"
            );
            Ok(())
        },
    )?;
    // The workspace upgrade looks only for recognized refusal ACKs.
    // All other private frames are opaque history, including older wire versions.
    scan(db, "SELECT 'machine',raw FROM link_private", |r| {
        r.get_ref(1)?.as_str()?;
        Ok(())
    })
}

fn decode_state_columns(db: &Connection) -> Result<()> {
    scan(db, "SELECT session,state FROM service_steers", |r| {
        crate::generated::SteerState::try_from(r.get::<_, String>(1)?)
            .map_err(anyhow::Error::msg)?;
        Ok(())
    })?;
    // side_read maps unrecognized outcomes (including "unknown" after a
    // disconnect) to Unclear. It needs a string and an unsigned timestamp.
    scan(
        db,
        "SELECT session,state,created FROM side_questions",
        |r| {
            r.get_ref(1)?.as_str()?;
            r.get::<_, u64>(2)?;
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_recognizes_pending_and_retired_images_without_changing_debts() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../image_cleanup.sql"))?;
        db.execute_batch(
            "INSERT INTO service_image_cleanup VALUES ('child','one','gone',0),
                                                      ('retired','two',NULL,1)",
        )?;
        let before = db.total_changes();
        assert!(schema(&db)?.contains("service_image_cleanup"));
        assert_eq!(db.total_changes(), before);
        Ok(())
    }

    #[test]
    fn return_checks_automation_and_trash_records_even_when_off() -> Result<()> {
        let (_tmp, db) = reference()?;
        let plan = br#"{"account":"fixture","machine":"fixture","title":"Daily","project":"demo","text":"report","every_ms":3600000,"window_ms":0}"#;
        db.execute("INSERT INTO automations(owner,id,title,revision,state,account,plan,every_ms,window_ms,binding)
            VALUES('u','job','Daily',1,'active','fixture',?,3600000,0,'binding')", [plan.as_slice()])?;
        db.execute("INSERT INTO automation_runs(owner,id,session,title,account,revision,created,state,plan,binding)
            VALUES('u','job','n-run','Daily','fixture',1,0,'launch_unknown',?,'binding')", [plan.as_slice()])?;
        db.execute(
            "INSERT INTO automation_revisions VALUES('u','job',1,?,'binding')",
            [plan.as_slice()],
        )?;
        db.execute(
            "INSERT INTO automation_revisions VALUES('u','job',2,?,'new')",
            [plan.as_slice()],
        )?;
        db.execute("INSERT INTO automation_proposals VALUES('u','job',2)", [])?;
        assert!(schema(&db)?.contains("automation_proposals"));
        db.execute_batch(r#"INSERT INTO automation_ops VALUES('u','op','digest',CAST('{"rows":[{"id":"job","title":"Daily","revision":1,"state":"active","proposal":2}],"runs":[],"fresh":true}' AS BLOB));
            INSERT INTO service_trash_waits VALUES('folder','u','id','f','m',1)"#)?;
        contents(&db)?;
        for (table, change) in [
            ("automations", "state='future'"),
            ("automation_runs", "state='future'"),
            ("service_trash_waits", "kind='future'"),
            ("automations", "plan=x'00'"),
            ("automation_runs", "plan=x'00'"),
            ("automation_revisions", "plan=x'00'"),
            ("automation_ops", "result=x'00'"),
        ] {
            let tx = db.unchecked_transaction()?;
            tx.execute(&format!("UPDATE {table} SET {change}"), [])?;
            let err = contents(&tx).expect_err(table);
            assert!(err.to_string().contains(table), "{err:#}");
            tx.rollback()?;
        }
        Ok(())
    }

    #[test]
    fn native_inputs_still_require_a_known_shape() -> Result<()> {
        use serde_json::json;
        let read = |body: serde_json::Value| {
            input(
                "session:n-a",
                &serde_json::to_vec(&json!({"tag":"message","payload":body.to_string()}))?,
            )
        };
        read(json!({"tag":"reserve_steer","by":"person","prompt":"p"}))?;
        for invalid in [
            json!({"tag":"future","by":"person","prompt":"p"}),
            json!({"tag":"reserve_steer","by":"agent","prompt":"p"}),
            json!({"tag":"reserve_steer","by":"person"}),
            json!({"tag":"reserve_steer","by":"person","prompt":"p","extra":1}),
        ] {
            assert!(read(invalid).is_err());
        }
        let end = |operation: &str| {
            control(
                "end_worker",
                &json!({"tag":"end_worker","operation":operation,
                "session":"n-a","attempt_id":"a"})
                .to_string(),
            )
        };
        end("again-end/again")?;
        end("trash-end/trash")?;
        for invalid in ["future/id", "again-end/", "trash-end/bad/id"] {
            assert!(end(invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn closed_receipts_have_valid_keys() -> Result<()> {
        let (_tmp, current) = reference()?;
        current.execute(
            "INSERT INTO service_closed VALUES('n-one','invalid/operation')",
            [],
        )?;
        assert!(contents(&current).is_err());
        Ok(())
    }

    #[test]
    fn rollback_floor_is_the_first_closed_number() -> Result<()> {
        let (_old, previous) = reference()?;
        previous.execute("DROP TABLE service_closed", [])?;
        let (_new, mut current) = reference()?;
        let tx = current.transaction()?;
        super::super::delivery::bind(
            &tx,
            "n-test",
            "msg",
            "hash",
            &Principal::Person("reader".into()),
        )?;
        tx.commit()?;
        schema_against(&current, &previous)?;
        contents(&current)?;
        current.execute("INSERT INTO service_closed VALUES('n-test','gone')", [])?;
        assert!(
            schema_against(&current, &previous)
                .unwrap_err()
                .to_string()
                .contains("service_closed")
        );
        schema(&current)?;
        contents(&current)?;
        Ok(())
    }
    #[test]
    fn return_reads_real_commits_and_refuses_unknown_actions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("test");
        let journal = Journal::create(&dir, &tmp.path().join("witness"))?;
        Joined::install_events(&journal)?;
        journal.write_with(|tx|{
            tx.execute_batch(include_str!("../../host/login/schema.sql"))?;
            tx.execute_batch(session_push::SCHEMA)?;
            tx.execute_batch(crate::execution::SCHEMA)?;
            tx.execute("INSERT INTO push_scope VALUES(1, x'00')",[])?;
            let person = super::super::Principal::Person("user".into());
            let dismiss = super::super::receipt::Control::Dismiss.encode(&person)?;
            tx.execute("INSERT INTO service_reviews VALUES('n-test','d','input',?)",[dismiss])?;
            let resume = super::super::receipt::Control::Resume.encode(&person)?;
            tx.execute("INSERT INTO service_reviews VALUES('n-test','again','resume',?)",[resume])?;
            tx.execute("INSERT INTO service_again VALUES('n-test',1,'again',?)",[serde_json::to_vec(&person)?])?;
            tx.execute("INSERT INTO service_reviews VALUES('n-test','r','input',?)",[serde_json::to_vec(&person)?])?;
            tx.execute("INSERT INTO link_private VALUES('opaque history')",[])?;
            tx.execute("INSERT INTO side_questions(session,operation,state,created) VALUES('n-test','s','unknown',1)",[])?;
            tx.execute("INSERT INTO service_muted VALUES('n-test')",[])?;
            let raw=br#"["mute",{"Person":"user"},{"tag":"mute","operation":"m","session":"n-test","muted":true}]"#;
            tx.execute("INSERT INTO service_reviews VALUES('n-test','m','mute',?)",[raw.as_slice()])?;
            Ok(())
        })?;
        let db = Connection::open(dir.join("ledger.sqlite"))?;
        schema(&db)?;
        contents(&db)?;
        journal.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_reviews VALUES('n-test','next','future',?)",
                [b"[]".as_slice()],
            )?;
            Ok(())
        })?;
        assert!(contents(&db).unwrap_err().to_string().contains("n-test"));
        journal.write_with(|tx| Ok(tx.execute_batch("CREATE TABLE future_state(session)")?))?;
        schema(&db)?;
        journal
            .write_with(|tx| Ok(tx.execute_batch("INSERT INTO future_state VALUES('n-test')")?))?;
        assert!(schema(&db).is_err());
        Ok(())
    }

    /// A deep event is stored on purpose, marked as undecodable.
    #[test]
    fn a_marked_deep_event_returns_and_damage_does_not() -> Result<()> {
        let (_tmp, mut db) = reference()?;
        let raw = format!(
            r#"{{"type":"runtime","frame":{{"type":"worker_event","session_id":"n-q","worker_epoch":"w","runtime_seq":1,"event":{{"event":"update","update":{{"sessionUpdate":"tool_call","rawInput":{}1{}}}}}}}}}"#,
            "[".repeat(200),
            "]".repeat(200)
        );
        let tx = db.transaction()?;
        transcript::Stream::new("n-q", "w")?.receive_report(&tx, raw, 1, false)?;
        tx.commit()?;
        contents(&db)?;
        for damage in [
            "DELETE FROM transcript_opaque",
            "UPDATE transcript_events SET frame='{'",
            "UPDATE transcript_events SET frame=substr(frame,1,300)",
            "UPDATE transcript_events SET frame=replace(frame,'n-q','n-x')",
            "UPDATE transcript_events SET frame=replace(frame,'\"w\"','\"x\"')",
            "UPDATE transcript_events SET frame=replace(frame,'_seq\":1','_seq\":2')",
        ] {
            let tx = db.unchecked_transaction()?;
            assert_eq!(tx.execute(damage, [])?, 1, "{damage}");
            assert!(contents(&tx).is_err(), "{damage}");
            tx.rollback()?;
        }
        Ok(())
    }
}
