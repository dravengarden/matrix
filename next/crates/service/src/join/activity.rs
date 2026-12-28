//! Only positions are indexed. A stop target comes from a current report,
//! never from the browser. A later membership replaces the entire owner set.
use super::*;
use machine_wire::{TerminalTarget, WorkerSnapshot};
use rusqlite::Transaction;
use std::collections::BTreeSet;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS work_events(session TEXT,epoch TEXT,seq INTEGER,PRIMARY KEY(session,epoch,seq)) STRICT, WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS work_stops(session TEXT,operation TEXT,epoch TEXT,seq INTEGER,slot INTEGER,PRIMARY KEY(session,operation)) STRICT;")?;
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
                if self.seen.insert(("tool".into(), id.into()))
                    && matches!(u["status"].as_str(), None | Some("pending" | "in_progress"))
                {
                    self.add(row(WorkKind::Tool, &u["title"], 0, true), None);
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
                    self.add(
                        row(WorkKind::Subagent, &u["title"], 0, true),
                        w.supports_subagent_cancel.then(|| (id.into(), None)),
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
                    if !matches!(
                        t["status"].as_str(),
                        Some("queued" | "starting" | "running" | "waiting_input" | "stopping")
                    ) {
                        continue;
                    }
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
                    self.add(row(kind, &t["title"], n as u64, fresh), target);
                }
            }
            _ => {}
        }
    }
}
fn read(tx: &Transaction<'_>, w: &WorkerSnapshot) -> Result<Work> {
    let id = &w.session_id;
    ensure!(!manage::resting(tx, id)?, "session unavailable");
    let view = machine::view(tx, id)?.context("missing worker")?;
    ensure!(
        view.accepts(w) && view.cursor() == w.last_runtime_seq,
        "worker changed"
    );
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
    Ok(work)
}
impl Joined {
    pub(crate) fn worker_machine(&self, who: Caller, id: &str) -> Result<String> {
        ensure!(self.owns_session(who, id), "person required");
        self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT machine FROM service_projects WHERE session=?",
                [id],
                |r| r.get(0),
            )?)
        })
    }
    pub(crate) fn work_list(&self, w: &WorkerSnapshot) -> Result<WorkList> {
        let work = self.db.read_with(|tx| read(tx, w))?;
        Ok(WorkList {
            worker: w.worker_epoch.clone(),
            position: w.last_runtime_seq,
            background: w.background_tasks.map(u64::from),
            rows: work.rows,
            truncated: work.partial,
        })
    }
    pub(crate) fn claim_stop(&self, w: &WorkerSnapshot, q: &WorkStop) -> Result<Target> {
        ensure!(
            w.worker_epoch == q.worker && w.session_id == q.session,
            "worker changed"
        );
        self.db.write_with(|tx| {
            let target = read(tx, w)?
                .targets
                .remove(&(q.position, q.slot))
                .context("no current assignment")?;
            tx.execute(
                "INSERT INTO work_stops VALUES(?,?,?,?,?)",
                (&q.session, &q.operation, &q.worker, q.position, q.slot),
            )?;
            Ok(target)
        })
    }
}
