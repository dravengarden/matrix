//! Only positions are indexed. A stop target comes from a current report,
//! never from the browser. A later membership replaces the entire owner set.
use super::*;
use machine_wire::{TerminalTarget, WorkerSnapshot};
use rusqlite::Transaction;
use std::collections::BTreeSet;

/// Begins at the few live runs and at the place of the last scan. Left to
/// itself, SQLite can choose to read the whole history first.
const TAILS: &str = "INSERT OR IGNORE INTO work_events
        SELECT f.session,f.epoch,f.seq FROM service_runs r
        LEFT JOIN work_scan w ON w.session=r.session AND w.epoch=r.worker
        CROSS JOIN service_frames f ON f.session=r.session AND f.epoch=r.worker AND f.seq>coalesce(w.seq,0)
        CROSS JOIN transcript_events e ON e.session=f.session AND e.epoch=f.epoch AND e.seq=f.seq
        WHERE r.exited=0
          AND (instr(frame,'tool_call') OR instr(frame,'cowboy_worker_task_report')
            OR instr(frame,'cowboy_subagent') OR instr(frame,'turn_ended') OR instr(frame,'turn_started'))";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS work_events(session TEXT,epoch TEXT,seq INTEGER,PRIMARY KEY(session,epoch,seq)) STRICT, WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS work_stops(session TEXT,operation TEXT,epoch TEXT,seq INTEGER,slot INTEGER,PRIMARY KEY(session,operation)) STRICT;")?;
    // The previous service can advance the transcript while this index
    // stands still. Reconcile live streams before accepting a stop, so an
    // old report cannot outlive a newer empty membership on rollback.
    tx.execute_batch("CREATE TABLE IF NOT EXISTS work_scan(session TEXT,epoch TEXT,seq INTEGER,PRIMARY KEY(session,epoch)) STRICT;")?;
    tx.execute(TAILS, [])?;
    tx.execute_batch("INSERT OR REPLACE INTO work_scan
        SELECT session,worker,seq FROM (SELECT r.session,r.worker,
          (SELECT max(seq) FROM service_frames f WHERE f.session=r.session AND f.epoch=r.worker) AS seq
          FROM service_runs r WHERE r.exited=0) WHERE seq IS NOT NULL;")?;
    Ok(())
}

pub(super) fn index(tx: &Transaction<'_>, session: &str, epoch: &str, seq: u64) -> Result<()> {
    tx.prepare_cached("INSERT INTO work_events SELECT session,epoch,seq FROM transcript_events
        WHERE session=? AND epoch=? AND seq=? AND (instr(frame,'tool_call') OR instr(frame,'cowboy_worker_task_report') OR instr(frame,'cowboy_subagent') OR instr(frame,'turn_ended') OR instr(frame,'turn_started'))")?.execute((session,epoch,seq))?;
    Ok(())
}

type Target = (String, Option<TerminalTarget>);
struct Work {
    rows: Vec<WorkRow>,
    targets: BTreeMap<(u64, u64), Target>,
    seen: BTreeSet<(String, String)>,
    ended: bool,
    partial: bool,
}

// The Codex worker reports the terminal first, then its owning tool.
// Their titles are not identities: concurrent commands can have the same text.
fn tool_id<'a>(update: &Value, id: &'a str) -> &'a str {
    if let Some(terminal) = id.strip_prefix("acp-terminal:")
        && update["_meta"]["terminal_info"]["terminal_id"].as_str() == Some(terminal)
    {
        return terminal;
    }
    id
}

impl Work {
    fn add(&mut self, mut row: WorkRow, target: Option<Target>) {
        if self.rows.len() >= 256 {
            self.partial = true;
            return;
        }
        if let Some(t) = target {
            row.stop = true;
            self.targets.insert((row.position, row.slot), t);
        }
        self.rows.push(row);
    }
    fn observe(&mut self, event: &Value, seq: u64, changed: u64, w: &WorkerSnapshot) {
        if matches!(event["event"].as_str(), Some("turn_started" | "turn_ended")) {
            self.ended = true;
            return;
        }
        if event["event"] != "update" {
            return;
        }
        let u = &event["update"];
        let row = |kind, title: &Value, slot, fresh| WorkRow {
            kind,
            status: WorkStatus::Running,
            position: seq,
            slot,
            title: title
                .as_str()
                .unwrap_or("Worker task")
                .chars()
                .take(240)
                .collect(),
            changed,
            fresh,
            stop: false,
        };
        match u["sessionUpdate"].as_str() {
            Some("tool_call" | "tool_call_update")
                if !self.ended && w.current_turn_id.is_some() =>
            {
                let Some(id) = u["toolCallId"].as_str() else {
                    return;
                };
                if u["status"].is_null() && u["sessionUpdate"] != "tool_call" {
                    return;
                }
                if self.seen.insert(("tool".into(), tool_id(u, id).into()))
                    && matches!(u["status"].as_str(), None | Some("pending" | "in_progress"))
                {
                    let mut tool = row(WorkKind::Tool, &u["title"], 0, true);
                    if u["status"] == "pending" {
                        tool.status = WorkStatus::Queued;
                    }
                    self.add(tool, None);
                }
            }
            Some("cowboy_subagent") if u["tier"] != "durable" => {
                let Some(id) = u["sessionId"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 256)
                else {
                    return;
                };
                if self.seen.insert(("child".into(), id.into()))
                    && matches!(
                        u["state"].as_str(),
                        Some("running" | "starting" | "requires_action")
                    )
                {
                    let fresh = u["reporting"] != false;
                    let mut child = row(WorkKind::Subagent, &u["title"], 0, fresh);
                    child.status = match u["state"].as_str() {
                        Some("requires_action") => WorkStatus::WaitingInput,
                        Some("starting") => WorkStatus::Starting,
                        _ => WorkStatus::Running,
                    };
                    self.add(
                        child,
                        (fresh && u["cancellable"] == true && w.supports_subagent_cancel)
                            .then(|| (id.into(), None)),
                    );
                }
            }
            Some("cowboy_worker_task_report") => {
                let r = &u["report"];
                let (Some(source), Some(owner)) = (r["source"].as_str(), r["owner"].as_str())
                else {
                    return;
                };
                if !self.seen.insert((format!("report:{source}"), owner.into())) {
                    return;
                }
                let fresh = r["fresh"] == true;
                for (n, t) in r["tasks"].as_array().into_iter().flatten().enumerate() {
                    let Some(status) = t["status"]
                        .as_str()
                        .and_then(|s| WorkStatus::try_from(s.to_owned()).ok())
                    else {
                        continue;
                    };
                    let kind = match t["entity_type"].as_str() {
                        Some("terminal") => WorkKind::Terminal,
                        Some("subagent") => WorkKind::Subagent,
                        Some("tool") => WorkKind::Tool,
                        _ => continue,
                    };
                    let target = if fresh
                        && kind == WorkKind::Terminal
                        && source == "native_acp"
                        && t["can_cancel_terminal"] == true
                        && t["status"] != "stopping"
                    {
                        t["assignment_generation"]
                            .as_u64()
                            .zip(t["task_id"].as_str())
                            .map(|(generation, id)| {
                                (
                                    id.into(),
                                    Some(TerminalTarget {
                                        owner: owner.into(),
                                        terminal_id: id.into(),
                                        assignment_generation: generation,
                                        worker_epoch: w.worker_epoch.clone(),
                                    }),
                                )
                            })
                    } else {
                        None
                    };
                    let mut task = row(kind, &t["title"], n as u64, fresh);
                    task.status = status;
                    self.add(task, target);
                }
            }
            _ => {}
        }
    }
}
fn read(tx: &Transaction<'_>, w: &WorkerSnapshot) -> Result<Option<Work>> {
    let id = &w.session_id;
    if manage::resting(tx, id)?
        || !machine::view(tx, id)?.is_some_and(|v| v.accepts(w) && v.cursor() == w.last_runtime_seq)
    {
        return Ok(None);
    }
    let mut work = Work {
        rows: vec![],
        targets: BTreeMap::new(),
        seen: BTreeSet::new(),
        ended: false,
        partial: false,
    };
    let mut q=tx.prepare("SELECT e.seq,e.frame,f.changed FROM work_events a JOIN transcript_events e USING(session,epoch,seq) JOIN service_frames f USING(session,epoch,seq) WHERE a.session=? AND a.epoch=? ORDER BY a.seq DESC LIMIT 513")?;
    let mut rows = q.query((id, &w.worker_epoch))?;
    let mut bytes = 0;
    let mut count = 0;
    while let Some(r) = rows.next()? {
        let frame = r.get_ref(1)?.as_str()?;
        bytes += frame.len();
        count += 1;
        if bytes > 4 * 1024 * 1024 || count > 512 {
            work.partial = true;
            break;
        }
        if let Ok(raw) = serde_json::from_str::<Value>(frame) {
            work.observe(&raw["frame"]["event"], r.get(0)?, r.get(2)?, w);
        }
    }
    Ok(Some(work))
}
impl Joined {
    pub(crate) fn worker_machine(&self, who: Caller, id: &str) -> Result<String> {
        self.activity_machine(who, id)?
            .context("person and project required")
    }

    // Absence or refusal is final for this worker. A failed read proves neither.
    pub(crate) fn activity_machine(&self, who: Caller, id: &str) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        let Caller::Person { subject } = who else {
            return Ok(None);
        };
        self.db.read_with(|tx| {
            let Some(reg) = Self::registration_in(tx, id)? else {
                return Ok(None);
            };
            if !Self::person_matches(&Principal::Person(subject), &reg) {
                return Ok(None);
            }
            Ok(tx
                .query_row(
                    "SELECT machine FROM service_projects WHERE session=?",
                    [id],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }
    pub(crate) fn work_list(&self, w: &WorkerSnapshot) -> Result<Option<WorkList>> {
        let Some(work) = self.db.read_with(|tx| read(tx, w))? else {
            return Ok(None);
        };
        Ok(Some(WorkList {
            worker: w.worker_epoch.clone(),
            position: w.last_runtime_seq,
            background: w.background_tasks.map(u64::from),
            rows: work.rows,
            truncated: work.partial,
        }))
    }
    // The claim accepts a stop request, not proof that its worker stopped.
    // Never dispatch a second stop, even if the assignment has disappeared.
    pub(crate) fn stop_receipt(&self, q: &WorkStop) -> Result<Option<bool>> {
        use rusqlite::OptionalExtension;
        self.db.read_with(|tx| {
            Ok(tx.query_row(
            "SELECT epoch=? AND seq=? AND slot=? FROM work_stops WHERE session=? AND operation=?",
            (&q.worker,q.position,q.slot,&q.session,&q.operation),|r|r.get(0)).optional()?)
        })
    }
    /// The row of a running subagent that can be stopped.
    pub(crate) fn work_target(&self, w: &WorkerSnapshot, id: &str) -> Result<Option<(u64, u64)>> {
        self.db.read_with(|tx| {
            let work = read(tx, w)?;
            Ok(work.and_then(|work| {
                let mut all = work.targets.into_iter();
                all.find(|(_, target)| target.0 == id && target.1.is_none())
                    .map(|(place, _)| place)
            }))
        })
    }

    pub(crate) fn claim_stop(
        &self,
        w: &WorkerSnapshot,
        q: &WorkStop,
        allow_terminal: bool,
    ) -> Result<Target> {
        ensure!(
            w.worker_epoch == q.worker && w.session_id == q.session,
            "worker changed"
        );
        self.db.write_with(|tx| {
            let target = read(tx, w)?
                .context("worker changed")?
                .targets
                .remove(&(q.position, q.slot))
                .context("no current assignment")?;
            ensure!(
                allow_terminal || target.1.is_none(),
                "terminal stop unavailable"
            );
            tx.execute(
                "INSERT INTO work_stops VALUES(?,?,?,?,?)",
                (&q.session, &q.operation, &q.worker, q.position, q.slot),
            )?;
            Ok(target)
        })
    }
}

#[test]
fn only_the_reported_terminal_alias_shares_a_tool_identity() {
    let meta = json!({"_meta":{"terminal_info":{"terminal_id":"one"}}});
    assert_eq!(
        tool_id(&meta, "acp-terminal:one"),
        tool_id(&Value::Null, "one")
    );
    assert_ne!(tool_id(&meta, "acp-terminal:two"), "two");
    assert_ne!(tool_id(&Value::Null, "acp-terminal:one"), "one");
}

#[test]
fn a_start_reads_only_what_live_runs_added() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let db = ledger::Journal::create(&tmp.path().join("ledger"), &tmp.path().join("witness"))?;
    Joined::install_events(&db)?;
    // The journal's own connection explains nothing.
    let plain = rusqlite::Connection::open(tmp.path().join("ledger/ledger.sqlite"))?;
    let plan = plain
        .prepare(&format!("EXPLAIN QUERY PLAN {TAILS}"))?
        .query_map([], |r| r.get::<_, String>(3))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert!(plan[0].starts_with("SCAN r"), "{plan:?}");
    assert!(
        plan[1..].iter().all(|step| step.starts_with("SEARCH")),
        "{plan:?}"
    );
    assert!(plan.iter().any(|step| step.contains("seq>?")), "{plan:?}");
    Ok(())
}
