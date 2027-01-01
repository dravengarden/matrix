//! An inventory can establish that a question is still open. It cannot
//! establish who answered it, or justify sending a previous decision again.
use super::*;
use machine_link::{Action, View, question_key};
use rusqlite::Transaction;

fn uncertain(
    tx: &Transaction<'_>,
    v: &View,
    include_reasked: bool,
) -> Result<Vec<(String, String)>> {
    if v.permissions.is_empty() || v.exited || v.turn.is_none() {
        return Ok(vec![]);
    }
    let mut stmt = tx.prepare(
        "SELECT id,action FROM link_targets JOIN attempts ON id=attempt_id
        WHERE scope=? AND destination=? AND epoch=? AND worker=? AND reviewed=0
        AND (outcome IS NULL OR outcome=?)
        AND (? OR NOT EXISTS(SELECT 1 FROM service_reasked WHERE answer=id))",
    )?;
    let mut rows = stmt.query((
        &v.binding.account,
        &v.binding.launch.session_id,
        v.binding.epoch,
        &v.binding.worker,
        serde_json::to_vec(&a::Outcome::Unknown(a::Unknown {
            tag: a::UnknownTag::Unknown,
        }))?,
        include_reasked,
    ))?;
    let mut answers = Vec::new();
    while let Some(row) = rows.next()? {
        if let Action::Permission { request, .. } =
            serde_json::from_slice(&row.get::<_, Vec<u8>>(1)?)?
            && let Some(raw) = v
                .permissions
                .iter()
                .find(|raw| question_key(raw) == request)
        {
            answers.push((row.get(0)?, raw.clone()));
        }
    }
    Ok(answers)
}

pub(super) fn waiting(tx: &Transaction<'_>, v: &View) -> Result<bool> {
    Ok(!uncertain(tx, v, false)?.is_empty())
}

pub(super) fn all_waiting(tx: &Transaction<'_>, v: &View) -> Result<bool> {
    let answers = uncertain(tx, v, false)?;
    Ok(!answers.is_empty()
        && v.permissions
            .iter()
            .all(|raw| answers.iter().any(|(_, id)| id == raw)))
}

pub(super) fn inventory(
    tx: &Transaction<'_>,
    scope: &str,
    w: &machine_wire::WorkerSnapshot,
) -> Result<()> {
    let Some(v) = machine::view(tx, &w.session_id)? else {
        return Ok(());
    };
    if v.binding.account != scope || !v.accepts(w) || w.last_runtime_seq < v.cursor() || v.exited {
        return Ok(());
    }
    let mut next = v.clone();
    for (id, raw) in uncertain(tx, &v, true)? {
        if w.pending_permissions.contains(&raw) {
            tx.execute("INSERT OR IGNORE INTO service_reasked VALUES(?)", [id])?;
        } else {
            next.permissions.remove(&raw);
        }
    }
    if next != v {
        machine::save(tx, Some(&v), &next)?;
    }
    Ok(())
}

pub(super) fn reasked(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_reasked WHERE answer=?)",
        [id],
        |r| r.get(0),
    )?)
}

impl Joined {
    pub(super) fn reopen_answer(&self, session: &str, d: &Value) -> Result<bool> {
        let Some(id) = d["answer_id"].as_str() else {
            return Ok(false);
        };
        self.db.read_with(|tx| {
            if !reasked(tx, id)? {
                return Ok(false);
            }
            let Some(v) = machine::view(tx, session)? else {
                return Ok(false);
            };
            let q = &d["question"];
            Ok(!v.exited
                && !v.unreachable
                && !v.worker_fault
                && v.binding.account == self.scope
                && Some(v.binding.epoch) == q["source"]["epoch"].as_u64()
                && v.turn() == q["source"]["attempt_id"].as_str()
                && v.permissions
                    .iter()
                    .any(|raw| question_key(raw) == q["request"]))
        })
    }

    // Only a newly admitted person command may use the Pack's existing
    // retry_after path. The old attempt and its receipt stay untouched.
    pub(super) fn prepare_answer(
        &self,
        session: &str,
        state: &mut String,
        input: &a::Input,
    ) -> Result<()> {
        let a::Input::Message(m) = input else {
            return Ok(());
        };
        let c: Value = serde_json::from_str(&m.payload)?;
        if c["tag"] != "approve" || c["by"] != "person" {
            return Ok(());
        }
        let mut body: Value = serde_json::from_str(state)?;
        for d in body["decisions"].as_array_mut().into_iter().flatten() {
            let q = &d["question"];
            if q["request"] == c["request"]
                && q["source"]["epoch"] == c["epoch"]
                && q["source"]["sequence"] == c["sequence"]
                && self.reopen_answer(session, d)?
            {
                *d = json!({"question":q,"retry_after":d["answer_id"]});
                *state = serde_json::to_string(&body)?;
                break;
            }
        }
        Ok(())
    }
}

/// Use the same evidence on an uninterrupted line and after an upgrade.
/// Only numbered events were accepted by the session. A dismissal or exit
/// can also write service_end, so require the matching TurnEnded frame.
pub(super) fn ended(tx: &Transaction<'_>, v: &View, requests: &[String]) -> Result<bool> {
    let session = &v.binding.launch.session_id;
    let Some(worker) = &v.binding.worker else {
        return Ok(false);
    };
    if machine::view(tx, session)?.as_ref() != Some(v) {
        return Ok(false);
    }
    let mut pending: std::collections::HashSet<_> = requests.iter().map(String::as_str).collect();
    let mut stmt = tx.prepare(
        "SELECT json_extract(q.frame,'$.frame.event.request_id')
         FROM service_begin b JOIN service_end e USING(session,worker,attempt)
         JOIN transcript_events t ON t.session=b.session AND t.epoch=b.worker AND t.seq=e.position
         JOIN transcript_numbers n ON n.session=b.session AND n.epoch=b.worker
            AND n.seq>b.position AND n.seq<e.position
         JOIN transcript_events q ON q.session=n.session AND q.epoch=n.epoch AND q.seq=n.seq
         WHERE b.session=? AND b.worker=? AND e.position<=?
           AND json_extract(t.frame,'$.frame.event.event')='turn_ended'
           AND json_extract(t.frame,'$.frame.event.turn_id')=b.attempt
           AND json_extract(q.frame,'$.frame.event.event')='permission_request'
         ORDER BY b.position DESC",
    )?;
    let mut rows = stmt.query((session, worker, v.cursor()))?;
    while let Some(row) = rows.next()? {
        pending.remove(row.get_ref(0)?.as_str()?);
        if pending.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}
