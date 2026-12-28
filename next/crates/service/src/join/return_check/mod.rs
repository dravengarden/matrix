//! Offline predecessor check. Only the disposable directory supplied by the
//! release gate is opened. Never start a listener, Pack, provider or Machine.
#[allow(dead_code)]
mod generated;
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

fn schema(db: &Connection) -> Result<()> {
    // Derive the native table shapes from the predecessor's own installers.
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("empty");
    let fresh = Journal::create(&dir, &tmp.path().join("generation"))?;
    Joined::install_events(&fresh)?;
    drop(fresh);
    let expected = Connection::open(dir.join("ledger.sqlite"))?;
    expected.execute_batch(include_str!("../../host/login/schema.sql"))?;
    let mut stmt = db.prepare("SELECT name,type FROM sqlite_schema WHERE type NOT IN ('index')")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name = row.get::<_, String>(0)?;
        ensure!(
            row.get::<_, String>(1)? == "table",
            "unknown ledger object {name}"
        );
        let columns = |db: &Connection| -> Result<String> {
            Ok(db.query_row(
                "SELECT coalesce(group_concat(name,','),'') FROM pragma_table_xinfo(?1)",
                [&name],
                |r| r.get(0),
            )?)
        };
        let known = match name.as_str() {
            "service_routes" => "scope,provider,account,machine".to_owned(),
            "service_identity" => "id,service,original".to_owned(),
            "service_workspace_upgrade" => "done".to_owned(),
            "backup_history" => "singleton,completed_ms".to_owned(),
            _ => columns(&expected)?,
        };
        ensure!(
            !known.is_empty() && known == columns(db)?,
            "unknown table or column in {name}"
        );
    }
    Ok(())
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
                let value: serde_json::Value = serde_json::from_str(payload)?;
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
            serde_json::from_str::<generated::Command>(&m.payload)?;
        }
        a::Input::WorkerEvent(m) => {
            serde_json::from_str::<generated::Worker>(&m.payload)?;
        }
        a::Input::EffectResult(_) => {}
        a::Input::Timer(t) => ensure!(
            matches!(
                t.payload.as_str(),
                "start_worker" | "write_prompt" | "stop" | "answer_permission"
            ),
            "unknown timer"
        ),
    }
    Ok(())
}

fn review(raw: &[u8]) -> Result<()> {
    if let Ok((kind, _, request)) =
        serde_json::from_slice::<(String, Principal, crate::generated::Request)>(raw)
    {
        let value = serde_json::to_value(request)?;
        ensure!(
            matches!(
                kind.as_str(),
                "mute"
                    | "rename"
                    | "hibernate"
                    | "trash"
                    | "restore"
                    | "clear_conversation"
                    | "pause"
                    | "set_option"
                    | "save_draft"
                    | "drop_draft"
            ) && value["tag"] == kind,
            "unknown review action"
        );
    } else {
        let (kind, _) = serde_json::from_slice::<(String, Principal)>(raw)?;
        ensure!(
            matches!(
                kind.as_str(),
                "steer" | "end_worker" | "end_anyway" | "withdraw_notice"
            ),
            "unknown review kind"
        );
    }
    Ok(())
}

fn contents(db: &Connection) -> Result<()> {
    scan(db, "SELECT actor,body FROM log", |r| {
        let turn: a::Turn = serde_json::from_slice(r.get_ref(1)?.as_blob()?)?;
        ensure!(
            turn.actor == r.get::<_, String>(0)? && turn.proposal.messages.is_empty(),
            "unknown actor or output"
        );
        let (kind, session) = turn.actor.split_once(':').context("unknown actor")?;
        if kind == "session" {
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
    scan(db, "SELECT scope,state FROM snapshots", |r| {
        account_authority::State::read(r.get_ref(1)?.as_blob()?).map_err(anyhow::Error::msg)?;
        Ok(())
    })?;
    scan(
        db,
        "SELECT session,epoch,frame FROM transcript_events",
        |r| {
            let event = transcript::Stream::new(r.get_ref(0)?.as_str()?, r.get_ref(1)?.as_str()?)?
                .decode(r.get(2)?)?;
            ensure!(!event.is_opaque(), "unknown transcript event");
            Ok(())
        },
    )?;
    scan(db, "SELECT session,principal FROM service_reviews", |r| {
        review(r.get_ref(1)?.as_blob()?)
    })?;
    for query in [
        "SELECT session,name,initial,desired FROM service_options",
        "SELECT session,name,initial,desired FROM service_modes",
        "SELECT session,name,NULL,value FROM service_changes",
    ] {
        scan(db, query, |r| {
            ensure!(
                matches!(
                    r.get_ref(1)?.as_str()?,
                    "mode" | "model" | "reasoning_effort" | "thought_level"
                ),
                "unknown option"
            );
            for index in [2, 3] {
                if let Some(s) = r.get_ref(index)?.as_str_or_null()? {
                    if r.get_ref(1)?.as_str()? == "mode" {
                        super::modes::rank(&serde_json::from_str(s)?)?;
                    }
                    ensure!(
                        super::options::valid(&serde_json::from_str(s)?),
                        "unknown setting"
                    );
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
    scan(
        db,
        "SELECT session,kind FROM service_frames WHERE kind IS NOT NULL",
        |r| {
            ensure!(
                matches!(
                    r.get_ref(1)?.as_str()?,
                    "context_usage" | "config_options" | "error" | "available_commands"
                ),
                "unknown frame index"
            );
            Ok(())
        },
    )?;
    Ok(())
}

fn extra(db: &Connection) -> Result<()> {
    scan(db, "SELECT scope,binding,state FROM native_logins", |r| {
        let binding: serde_json::Value = serde_json::from_str(r.get_ref(1)?.as_str()?)?;
        let fields = binding.as_object().context("unknown login binding")?;
        for key in [
            "machine",
            "provider",
            "account_id",
            "method",
            "provider_version",
            "generation_digest",
            "fingerprint",
        ] {
            ensure!(
                fields.get(key).is_some_and(serde_json::Value::is_string),
                "unknown login field"
            );
        }
        ensure!(
            fields.len() == 7 || fields.len() == 8 && binding["adopted"].is_boolean(),
            "unknown login setting"
        );
        ensure!(
            matches!(
                r.get_ref(2)?.as_str()?,
                "sending" | "sent" | "completed" | "cancelled" | "failed"
            ),
            "unknown login state"
        );
        Ok(())
    })?;
    scan(db, "SELECT session,state FROM service_steers", |r| {
        let state = r.get::<_, String>(1)?;
        ensure!(
            state == "unknown" || crate::generated::SteerState::try_from(state).is_ok(),
            "unknown steering state"
        );
        Ok(())
    })?;
    scan(db, "SELECT session,state FROM side_questions", |r| {
        let state = r.get::<_, String>(1)?;
        ensure!(
            state == "waiting" || crate::generated::SideState::try_from(state).is_ok(),
            "unknown question state"
        );
        Ok(())
    })?;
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
    scan(db, "SELECT 'machine',raw FROM link_private", |r| {
        machine_wire::decode(r.get_ref(1)?.as_str()?)
            .map_err(|_| anyhow::anyhow!("unknown private frame"))?;
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn return_reads_real_commits_and_refuses_unknown_actions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("test");
        let journal = Journal::create(&dir, &tmp.path().join("witness"))?;
        Joined::install_events(&journal)?;
        journal.write_with(|tx|{
            tx.execute_batch(include_str!("../../host/login/schema.sql"))?;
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
        assert!(schema(&db).is_err());
        Ok(())
    }
}
