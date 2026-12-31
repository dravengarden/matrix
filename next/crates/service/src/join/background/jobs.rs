//! Ledger side of the Machine protocol. Only a new, committed reservation
//! yields Start. The saved preview cannot be used to reconstruct a launch.
use super::{end, rules, types::*};
use anyhow::{Context, Result, ensure};
use machine_wire::{StartSession, background_command::*};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub enum Admission {
    Send { machine: String, request: Command },
    Replay(Value),
    Refused(&'static str, String),
}

/// Supplied by the worker binding, never by the tool arguments.
pub struct Caller<'a> {
    pub launch: &'a StartSession,
    pub owner: &'a str,
    pub confirmed_mode: Option<&'a str>,
    pub clear_generation: i64,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StartInput {
    command: String,
    cwd: Option<String>,
    timeout_seconds: Option<u64>,
}

fn id() -> Result<String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("unavailable"))?;
    let mut id = String::from("bg-");
    for b in bytes {
        id.push(b"0123456789abcdefghjkmnpqrstvwxyz"[(b & 31) as usize] as char);
    }
    Ok(id)
}

fn by_operation(
    tx: &Transaction<'_>,
    caller: &str,
    operation: &str,
) -> Result<Option<BackgroundCommandRecord>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT record FROM agent_background WHERE caller=? AND operation=?",
            (caller, operation),
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
}

pub fn receipt(tx: &Transaction<'_>, caller: &str, operation: &str) -> Result<Value> {
    Ok(match by_operation(tx, caller, operation)? {
        Some(r) => json!({"status":"committed","command":command_view(&r)}),
        None => json!({"status":"unknown"}),
    })
}

pub fn reserve(
    tx: &Transaction<'_>,
    who: &Caller<'_>,
    operation: &str,
    args: Value,
    now: i64,
) -> Result<Admission> {
    let launch = who.launch;
    let session = &launch.session_id;
    let binding = launch
        .split_binding()
        .context("native_background_preferred")?;
    ensure!(
        launch.provider == "antigravity"
            && binding.validate().is_ok()
            && binding.runtime.machine_id != binding.environment.machine_id
            && binding.access == machine_wire::execution::ExecutionAccess::Project
            && !who.owner.is_empty()
            && !operation.is_empty(),
        "permission_denied"
    );
    ensure!(
        matches!(who.confirmed_mode, Some("default" | "plan")),
        "permission_mode_denied"
    );
    ensure!(
        !tx.prepare("SELECT 1 FROM service_trash WHERE session=?")?
            .exists([session])?,
        "session_unavailable"
    );
    let StartInput {
        command,
        cwd,
        timeout_seconds,
    } = serde_json::from_value(args)?;
    let timeout = timeout_seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS);
    if command.trim().is_empty() || command.len() > 65536 {
        return Ok(Admission::Refused(
            "invalid_argument",
            "command must be non-empty text up to 64 KiB".into(),
        ));
    }
    if !(1..=MAX_TIMEOUT_SECONDS).contains(&timeout) {
        return Ok(Admission::Refused(
            "invalid_argument",
            "timeout_seconds must be between 1 and 14400".into(),
        ));
    }
    let canonical = json!({"command":command,"cwd":cwd,"timeout_seconds":timeout});
    let hash = format!("{:x}", Sha256::digest(canonical.to_string().as_bytes()));
    if let Some(r) = by_operation(tx, session, operation)? {
        ensure!(r.owner_user_id == who.owner, "permission_denied");
        if r.args_hash != hash {
            return Ok(Admission::Refused(
                "operation_conflict",
                "operation ID was already used with different arguments".into(),
            ));
        }
        return Ok(Admission::Replay(
            json!({"command_id":r.command_id,"status":r.state.as_str(),
            "deadline_ms":r.deadline_ms,"notice_armed":!r.state.is_terminal(),"replayed":true}),
        ));
    }
    let counts = tx.query_row(
        "SELECT
        (SELECT count(*) FROM agent_background WHERE caller=?1 AND active=1),
        (SELECT count(*) FROM agent_background WHERE owner=?2 AND active=1),
        (SELECT count(*) FROM agent_background WHERE caller=?1 AND created_ms>=?3)",
        (session, who.owner, now.saturating_sub(3600000)),
        |r| {
            Ok(rules::Counts {
                session_active: r.get(0)?,
                owner_active: r.get(1)?,
                session_hour: r.get(2)?,
            })
        },
    )?;
    if let Some((code, message)) = rules::over_limit(counts) {
        return Ok(Admission::Refused(code, message));
    }
    let command_id = id()?;
    let account_id = launch.provider_account_id.as_str().to_owned();
    let machine = binding.environment.machine_id.clone();
    let workspace_root = binding.workspace.cwd.clone();
    let deadline_ms = now.saturating_add((timeout * 1000) as i64);
    let r = rules::admitted(
        AdmitBackgroundCommand {
            command_id: command_id.clone(),
            session_id: session.clone(),
            owner_user_id: who.owner.into(),
            provider_account_id: account_id.clone(),
            target_machine_id: machine.clone(),
            operation_id: operation.into(),
            args_hash: hash,
            command_preview: command.clone(),
            cwd: cwd.clone().unwrap_or_else(|| workspace_root.clone()),
            deadline_ms,
            now_ms: now,
        },
        who.clear_generation,
    );
    tx.execute("INSERT INTO agent_background(call,caller,operation,owner,machine,created_ms,record,active,held)
        VALUES(?,?,?,?,?,?,?,1,1)",(&command_id,session,operation,who.owner,&machine,now,serde_json::to_string(&r)?))?;
    Ok(Admission::Send {
        machine,
        request: Command::Start {
            command_id,
            session_id: session.clone(),
            account_id,
            workspace_root,
            source_path: Some(binding.workspace.source_path.clone()),
            cwd,
            command,
            deadline_ms,
        },
    })
}
fn command_view(record: &BackgroundCommandRecord) -> Value {
    json!({
        "command_id": record.command_id,
        "status": record.state.as_str(),
        "cleanup_state": record.cleanup_state.as_str(),
        "command": record.command_preview,
        "cwd": record.cwd,
        "exit_code": record.exit_code,
        "reason": record.reason,
        "output_total_bytes": record.output_total_bytes,
        "output_truncated": record.output_truncated,
        "created_at_ms": record.created_at_ms,
        "started_at_ms": record.started_at_ms,
        "deadline_ms": record.deadline_ms,
        "finished_at_ms": record.finished_at_ms,
    })
}

pub fn list(
    tx: &Transaction<'_>,
    session: &str,
    state: Option<&str>,
    limit: Option<i64>,
) -> Result<Value> {
    let limit = limit.unwrap_or(50);
    ensure!(
        (1..=200).contains(&limit)
            && state.is_none_or(|s| BackgroundCommandState::parse(s).is_ok()),
        "invalid_argument"
    );
    let mut q=tx.prepare("SELECT record FROM agent_background WHERE caller=?1 AND (?2 IS NULL OR json_extract(record,'$.state')=?2) ORDER BY created_ms DESC,call DESC LIMIT ?3")?;
    let mut rows = q.query((session, state, limit))?;
    let mut commands = Vec::new();
    while let Some(r) = rows.next()? {
        commands.push(command_view(&serde_json::from_str(
            &r.get::<_, String>(0)?,
        )?));
    }
    Ok(json!({"commands":commands}))
}

fn load(tx: &Transaction<'_>, session: &str, id: &str) -> Result<BackgroundCommandRecord> {
    let raw: String = tx
        .query_row(
            "SELECT record FROM agent_background WHERE caller=? AND call=?",
            (session, id),
            |r| r.get(0),
        )
        .optional()?
        .context("not_found")?;
    let r: BackgroundCommandRecord = serde_json::from_str(&raw)?;
    ensure!(
        r.session_id == session && r.command_id == id,
        "invalid receipt"
    );
    Ok(r)
}

fn save(tx: &Transaction<'_>, r: &BackgroundCommandRecord, notice: Option<String>) -> Result<()> {
    let text = notice.map(|s| sanitize_store_text(&s, NOTICE_TEXT_MAX_BYTES));
    ensure!(
        tx.execute(
            "UPDATE agent_background SET record=?1,active=?2,held=?3,
        notice_text=CASE WHEN notice='none' THEN ?4 ELSE notice_text END,
        notice=CASE WHEN notice='none' AND ?4 IS NOT NULL THEN 'owed' ELSE notice END
        WHERE caller=?5 AND call=?6 AND machine=?7",
            (
                serde_json::to_string(r)?,
                r.state.is_active(),
                r.is_held(),
                text,
                &r.session_id,
                &r.command_id,
                &r.target_machine_id
            )
        )? == 1,
        "stale command"
    );
    Ok(())
}

pub fn stop(
    tx: &Transaction<'_>,
    session: &str,
    id: &str,
    reason: Option<&str>,
    now: i64,
) -> Result<Option<(String, Command)>> {
    let mut r = load(tx, session, id)?;
    if !r.is_held() {
        result_read(tx, session, id)?;
        return Ok(None);
    }
    r.stop(now);
    save(tx, &r, None)?;
    Ok(Some((
        r.target_machine_id,
        Command::Stop {
            command_id: id.into(),
            reason: reason
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("stopped_by_caller")
                .into(),
        },
    )))
}

/// Only a positive tombstone, never silence, proves a missing start.
pub fn reconcile(
    tx: &Transaction<'_>,
    machine: &str,
    session: &str,
    id: &str,
    entry: ReconcileEntry,
    now: i64,
) -> Result<()> {
    let mut r = load(tx, session, id)?;
    ensure!(r.target_machine_id == machine, "wrong Machine");
    let settled = match entry {
        ReconcileEntry::Running {
            command_id,
            session_id,
            started_at_ms,
            deadline_ms,
            ..
        } => {
            ensure!(command_id == id && session_id == session, "wrong command");
            r.run(started_at_ms, deadline_ms, now);
            return save(tx, &r, None);
        }
        ReconcileEntry::Terminal(report) => {
            ensure!(
                report.command_id == id && report.session_id == session,
                "wrong command"
            );
            end::reported(&r, *report, true, now)
        }
        ReconcileEntry::NotFoundTombstoned { command_id } => {
            ensure!(command_id == id, "wrong command");
            end::missing(&r, now)
        }
    };
    let first = r.settle(&settled);
    save(tx, &r, settled.notice_text.filter(|_| first))
}

pub fn recover(tx: &Transaction<'_>, machine: &str, now: i64) -> Result<Option<Command>> {
    let mut q=tx.prepare("SELECT call FROM agent_background WHERE machine=? AND held=1 AND created_ms<=? ORDER BY created_ms,call LIMIT 64")?;
    let expected_ids = q
        .query_map((machine, now.saturating_sub(30000)), |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok((!expected_ids.is_empty()).then_some(Command::Reconcile {
        expected_ids,
        include_all_manifests: false,
    }))
}

pub fn read(
    tx: &Transaction<'_>,
    session: &str,
    id: &str,
    offset: u64,
    max_bytes: Option<usize>,
    wait_ms: Option<u64>,
    passive: bool,
) -> Result<(String, Command)> {
    let r = load(tx, session, id)?;
    Ok((
        r.target_machine_id,
        Command::Read {
            command_id: id.into(),
            offset,
            max_bytes: max_bytes
                .unwrap_or(if passive { 8192 } else { MAX_READ_BYTES })
                .clamp(1, MAX_READ_BYTES),
            wait_ms: if passive {
                0
            } else {
                wait_ms.unwrap_or(0).min(MAX_READ_WAIT_MS)
            },
        },
    ))
}

/// Called only after a successful, explicit result read.
pub fn result_read(tx: &Transaction<'_>, session: &str, id: &str) -> Result<()> {
    tx.execute("UPDATE agent_background SET notice='dropped' WHERE caller=? AND call=? AND active=0 AND notice='owed'",(session,id))?;
    Ok(())
}

/// Definitive refusal from the target. A missing reply is never a refusal.
pub fn refused(
    tx: &Transaction<'_>,
    machine: &str,
    session: &str,
    id: &str,
    reason: (&str, &str),
    already_returned: bool,
    now: i64,
) -> Result<()> {
    let mut r = load(tx, session, id)?;
    ensure!(
        r.target_machine_id == machine && r.state == BackgroundCommandState::Starting,
        "stale refusal"
    );
    let finish = end::refused(&r, reason.0, reason.1, already_returned, now);
    r.settle(&finish);
    save(tx, &r, finish.notice_text)
}

/// After a confirmed stop of the whole scope (clear or closure).
pub fn scope_stopped(
    tx: &Transaction<'_>,
    machine: &str,
    session: &str,
    id: &str,
    reason: String,
    now: i64,
) -> Result<()> {
    let mut r = load(tx, session, id)?;
    ensure!(r.target_machine_id == machine, "wrong Machine");
    let finish = end::stopped(&r, reason, now);
    r.settle(&finish);
    save(tx, &r, None)?;
    result_read(tx, session, id)
}

pub fn output(
    tx: &Transaction<'_>,
    machine: &str,
    session: &str,
    request: &Command,
    reply: Option<Response>,
    passive: bool,
    now: i64,
) -> Result<Value> {
    let Command::Read {
        command_id: id,
        offset,
        max_bytes,
        ..
    } = request
    else {
        anyhow::bail!("invalid_argument")
    };
    let mut r = load(tx, session, id)?;
    ensure!(r.target_machine_id == machine, "wrong Machine");
    let (output, next_offset, total_bytes, truncated, output_evicted) = match reply {
        Some(Response::Read {
            command_id,
            output,
            offset: base,
            total_bytes,
            next_offset,
            truncated,
            terminal,
            ..
        }) => {
            ensure!(
                command_id == *id && output.len() <= *max_bytes,
                "invalid reply"
            );
            if let Some(report) = terminal {
                ensure!(
                    report.command_id == *id && report.session_id == session,
                    "wrong command"
                );
                if !passive {
                    reconcile(
                        tx,
                        machine,
                        session,
                        id,
                        ReconcileEntry::Terminal(report),
                        now,
                    )?;
                    r = load(tx, session, id)?;
                }
            }
            let next = next_offset.unwrap_or_else(|| base.saturating_add(output.len() as u64));
            (output, next, total_bytes, truncated, false)
        }
        _ if r.state.is_terminal() => {
            let preview = r.output_preview.as_deref().unwrap_or_default();
            let start = usize::try_from(*offset)
                .unwrap_or(usize::MAX)
                .min(preview.len());
            let start = preview.ceil_char_boundary(start);
            let text = sanitize_store_text(&preview[start..], *max_bytes);
            let next = (start + text.len()) as u64;
            (
                text,
                next,
                r.output_total_bytes.max(0) as u64,
                r.output_truncated,
                true,
            )
        }
        Some(Response::Refused { code, message }) => anyhow::bail!("{code}: {message}"),
        _ => anyhow::bail!("outcome_unknown"),
    };
    if !passive && r.state.is_terminal() {
        result_read(tx, session, id)?;
    }
    Ok(json!({
        "command_id":id,"status":r.state.as_str(),"cleanup_state":r.cleanup_state.as_str(),
        "exit_code":r.exit_code,"reason":r.reason,"output":output,"offset":next_offset,
        "total_bytes":total_bytes,"truncated":truncated,"output_evicted":output_evicted,
        "deadline_ms":r.deadline_ms,"finished_at_ms":r.finished_at_ms
    }))
}

/// The grant owner supplies an already fenced exchange, not a general shell.
/// Dropping the caller after the reservation cannot cancel the response reader.
pub async fn launch<F, Fut>(
    db: ledger::Journal,
    who: &Caller<'_>,
    operation: &str,
    args: Value,
    clock: fn() -> i64,
    exchange: F,
) -> Result<Value>
where
    F: FnOnce(String, Command) -> Fut + Send + 'static,
    Fut: Future<Output = Option<Response>> + Send + 'static,
{
    use std::time::Duration;
    let (machine, request) = match db.write_with(|tx| reserve(tx, who, operation, args, clock()))? {
        Admission::Replay(v) => return Ok(json!({"schema":1,"state":"ok","value":v})),
        Admission::Refused(code, message) => return Ok(error(code, &message)),
        Admission::Send { machine, request } => (machine, request),
    };
    let Command::Start {
        command_id,
        session_id,
        ..
    } = &request
    else {
        unreachable!()
    };
    let session = session_id.clone();
    let id = command_id.clone();
    let unknown = json!({"schema":1,"state":"error","error":{"code":"outcome_unknown",
        "message":"background command start confirmation timed out; check matrix_receipt({domain:\"commands\",operation})"},
        "command_id":id,"operation":operation});
    let (send, recv) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let Ok(Some(reply)) =
            tokio::time::timeout(Duration::from_secs(20), exchange(machine.clone(), request)).await
        else {
            return;
        };
        let result=db.write_with(|tx|match reply {
            Response::Started{command_id,started_at_ms,deadline_ms} if command_id==id=>{
                reconcile(tx,&machine,&session,&id,ReconcileEntry::Running{
                    command_id,session_id:session.clone(),started_at_ms,deadline_ms,output_total_bytes:0
                },clock())?;
                let r=load(tx,&session,&id)?;
                Ok(json!({"schema":1,"state":"ok","value":{"command_id":id,"status":r.state.as_str(),
                    "deadline_ms":r.deadline_ms,"notice_armed":true,"replayed":false}}))
            }
            Response::Refused{code,message}=>{
                refused(tx,&machine,&session,&id,(&code,&message),send.is_closed(),clock())?;
                Ok(error(&code,&message))
            }
            _=>anyhow::bail!("unexpected reply")
        });
        if let Ok(v) = result {
            let _ = send.send(v);
        }
    });
    Ok(tokio::time::timeout(Duration::from_secs(5), recv)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(unknown))
}

fn error(code: &str, message: &str) -> Value {
    json!({"schema":1,"state":"error","error":{"code":code,"message":message}})
}
