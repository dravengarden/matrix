//! Facts of a list row which only the ledger and the worker reports know: the
//! task of a delegated child, daemons, a turn cut off, a start that failed
//! before any work, and a release switch under way.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeSet;

/// The newest task reports looked at for one row. An owner further back is
/// not seen, and its daemon then counts as work that is waited for. The limit
/// comes before the choice of the worker: reports of earlier workers are never
/// searched, however many a session has collected.
pub(super) const REPORTS: u64 = 32;

pub(super) const REPORTED: &str = "SELECT e.frame FROM (SELECT session,epoch,seq,position
   FROM service_frames INDEXED BY service_frame_kind
   WHERE session=? AND kind='worker_tasks' ORDER BY position DESC LIMIT ?) f
 CROSS JOIN service_runs r ON r.session=f.session AND r.worker=f.epoch
 CROSS JOIN transcript_events e ON e.session=f.session AND e.epoch=f.epoch AND e.seq=f.seq
 ORDER BY f.position DESC";

/// How many of the reported tasks are long-lived daemons. A report replaces
/// all tasks of its owner.
pub(super) fn daemons(tx: &Transaction<'_>, session: &str, all: u32) -> Result<Option<Count>> {
    let mut q = tx.prepare_cached(REPORTED)?;
    let mut rows = q.query((session, REPORTS))?;
    let mut owners = BTreeSet::new();
    let mut found = 0u32;
    while let Some(r) = rows.next()? {
        let Ok(raw) = serde_json::from_str::<Value>(r.get_ref(0)?.as_str()?) else {
            continue;
        };
        let report = &raw["frame"]["event"]["update"]["report"];
        if !owners.insert((report["source"].to_string(), report["owner"].to_string())) {
            continue;
        }
        for task in report["tasks"].as_array().into_iter().flatten() {
            let active = matches!(
                task["status"].as_str(),
                Some("queued" | "starting" | "running" | "waiting_input" | "stopping")
            );
            found = found.saturating_add(u32::from(active && task["task_kind"] == "daemon"));
        }
    }
    let found = found.min(all);
    Ok((found > 0).then(|| found.into()))
}

/// The task in the first prompt that `sessions.delegate` writes.
fn task_in(prompt: &str, planner: &str) -> Option<String> {
    let (_, rest) = prompt.split_once("\n\n[Matrix delegation] task ")?;
    let (task, rest) = rest.split_once(" from ")?;
    (rest.strip_prefix(planner)?.starts_with(" (")
        // Anything else would not be an ID of the contract.
        && task.len() <= 128
        && task.starts_with(|c: char| c.is_ascii_alphanumeric())
        && task.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b)))
    .then(|| task.to_owned())
}

/// The worker of this run stopped before its last turn did. An exit, unlike
/// the end of a turn, has no stop reason.
fn cut_off(tx: &Transaction<'_>, session: &str, worker: &str) -> Result<bool> {
    let last: Option<(bool, u64)> = tx
        .query_row(
            "SELECT json_extract(t.frame,'$.frame.event.stop_reason') IS NULL,
             coalesce((SELECT position FROM service_frames f
               WHERE f.session=b.session AND f.epoch=b.worker AND f.seq=max(b.position,1)),0)
             FROM service_begin b INDEXED BY service_prompt_range
             LEFT JOIN service_end e ON e.session=b.session AND e.worker=b.worker AND e.attempt=b.attempt
             LEFT JOIN transcript_events t ON t.session=b.session AND t.epoch=b.worker AND t.seq=e.position
             WHERE b.session=? AND b.worker=? ORDER BY b.position DESC LIMIT 1",
            (session, worker),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((true, at)) = last else {
        return Ok(false);
    };
    let cleared = clearing::position(tx, session)?;
    Ok(cleared == 0 || at > cleared)
}

impl Joined {
    /// Read once from the prompt that created the session.
    pub(super) fn task_name(&self, row: &Summary, reg: &Registration) -> Result<Option<Id>> {
        let Some(planner) = reg
            .delegation
            .as_ref()
            .map(|d| &d.planner)
            .filter(|p| row.call.is_none() && row.parent.as_ref() == Some(*p))
        else {
            return Ok(None);
        };
        if let Some(known) = self.runtime.lock().unwrap().tasks.get(&row.session) {
            return Ok(known.clone());
        }
        let first = self
            .db
            .item(&key(&row.session), &command(&reg.creation))?
            .map(|item| item.input);
        let task =
            match first {
                Some(a::Input::Message(m)) => serde_json::from_str::<Value>(&m.payload)
                    .ok()
                    .and_then(|data| {
                        let text = &data["first"]["text"];
                        let text = text.as_str().or_else(|| data["prompt"]["text"].as_str())?;
                        task_in(text, planner)
                    }),
                _ => None,
            };
        let mut rt = self.runtime.lock().unwrap();
        rt.tasks.insert(row.session.clone(), task.clone());
        Ok(task)
    }

    pub(super) fn describe_states(
        &self,
        row: &mut Summary,
        view: Option<&machine_link::View>,
    ) -> Result<()> {
        let s = row.session.clone();
        // A dead worker can still hold its place.
        let failed = matches!(row.start, Start::Refused(_))
            || view.is_some_and(|v| v.crashed || (v.exited && v.start_failure.is_some()));
        // A call, a fork and an automation look after their own sessions.
        let child = row.parent.is_some()
            && row.call.is_none()
            && row.forked.is_none()
            && row.continued_from.is_none()
            && row.automation.is_none();
        row.broken = self.db.read_with(|tx| {
            if failed
                && child
                && !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_begin WHERE session=?)",
                    [&s],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Ok(Some(Broken::FailedStart));
            }
            let worker = view
                .filter(|v| v.exited && row.activity == Activity::Idle)
                .filter(|_| matches!(row.start, Start::Ready(_)))
                .and_then(|v| v.binding.worker.as_deref());
            Ok(match worker {
                Some(w) if cut_off(tx, &s, w)? => Some(Broken::Interrupted),
                _ => None,
            })
        })?;
        row.updating = self.updating(row)?;
        Ok(())
    }

    /// From the end of the old worker until the new one is there.
    fn updating(&self, row: &Summary) -> Result<Option<Updating>> {
        if let Some(mark) = self.mark_update(&row.session)? {
            return Ok(Some(mark));
        }
        let mut rt = self.runtime.lock().unwrap();
        if matches!(row.start, Start::Starting(_)) {
            return Ok(rt.updating.get(&row.session).cloned());
        }
        rt.updating.remove(&row.session);
        Ok(None)
    }

    /// The switch the ledger holds for this session. A service that has
    /// restarted in between counts its time anew.
    pub(super) fn mark_update(&self, s: &str) -> Result<Option<Updating>> {
        let wish = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT operation,source FROM service_provider_updates WHERE session=? AND started=1",
                    [s],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?)
        })?;
        let (Some((op, source)), Some((to, _))) = (wish, &self.installed_update) else {
            return Ok(None);
        };
        if let Some(known) = self.runtime.lock().unwrap().updating.get(s) {
            return Ok(Some(known.clone()));
        }
        let from = self
            .db
            .read_with(|tx| machine::view(tx, s))?
            .map(|v| v.binding.launch)
            .filter(|launch| launch.provider_generation_digest == source)
            .map_or_else(String::new, |launch| launch.provider_version);
        let mark = Updating {
            source: from,
            target: to.clone(),
            automatic: op.starts_with("auto-"),
            since: (self.now)(),
        };
        let mut rt = self.runtime.lock().unwrap();
        rt.updating.insert(s.into(), mark.clone());
        Ok(Some(mark))
    }
}

#[test]
fn only_the_prompt_of_a_delegation_names_a_task() {
    let prompt = |p: &str| format!("Contract.\n\n[Matrix delegation] task {p}\n\nDo it.");
    let of = |p: &str| task_in(&prompt(p), "n-a");
    assert_eq!(
        of("t9-x from n-a (\"A plan\"); owned paths: a"),
        Some("t9-x".into())
    );
    assert_eq!(of("t9-x from n-b (\"A plan\"); owned paths: a"), None);
    assert_eq!(of("t9-x from n-ab (\"A plan\"); owned paths: a"), None);
    assert_eq!(of("two words from n-a (\"A plan\"); owned paths: a"), None);
    assert_eq!(of("-x from n-a (\"A plan\"); owned paths: a"), None);
    assert_eq!(task_in("Say: task t from n-a (x)", "n-a"), None);
}
