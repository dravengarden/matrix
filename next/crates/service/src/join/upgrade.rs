//! Before opening connections, repair a refusal recorded by an older service.
//! The broker reuses ensure:<session>. Never apply a historical ACK to a retry.
use super::*;

impl<R: MachineRoute> MachineJournal<R> {
    pub(crate) fn upgrade_workspace(&mut self) -> Result<()> {
        let scope = &self.service.scope;
        let candidates = self.db().read_with(|tx| {
            let mut q = tx.prepare("SELECT raw FROM link_private")?;
            let mut found = std::collections::BTreeMap::new();
            for row in q.query_map([], |r| r.get::<_, String>(0))? {
                let raw = row?;
                let Ok(machine_wire::MachineFrame::Runtime {
                    frame:
                        machine_wire::Frame::CommandAck {
                            accepted: false,
                            session_id: s,
                            command_id,
                            reason: Some(reason),
                            ..
                        },
                }) = machine_wire::decode_from(machine_wire::FromPeer::Machine, &raw)
                else {
                    continue;
                };
                if command_id != format!("ensure:{s}") {
                    continue;
                }
                let Some(v) = view(tx, &s)? else { continue };
                let b = &v.binding;
                let Some((id, detail)) = &v.start_failure else {
                    continue;
                };
                if b.account != *scope
                    || b.epoch != 1
                    || b.worker.is_some()
                    || v.previous_worker.is_some()
                    || v.worker_fault
                    || v.exited
                    || v.ready.is_some()
                    || b.launch.execution_binding.is_some()
                    || b.launch.cwd.is_empty()
                    || reason.strip_prefix(machine_link::UNTRUSTED_WORKSPACE)
                        != Some(b.launch.cwd.as_str())
                    || reason.chars().take(384).ne(detail.chars())
                    || start_id(tx, b)?.as_ref() != Some(id)
                {
                    continue;
                }
                if let Some(r) = receipt(tx, scope, id)?
                    && !r.reviewed
                    && r.worker.is_none()
                    && matches!(r.outcome, a::Outcome::Unknown(_))
                {
                    found.insert(id.clone(), (r.request.attempt, raw));
                }
            }
            Ok(found)
        })?;
        for (id, (attempt, raw)) in candidates {
            let report = ac::Report {
                session: attempt.session.clone(),
                id: id.clone(),
                number: attempt.number,
                what: ac::Reported::NotWritten,
            };
            self.settle(
                &attempt,
                &a::Outcome::NotWritten(a::NotWritten {
                    tag: a::NotWrittenTag::NotWritten,
                    proof: id,
                }),
                &raw,
                Some((self.service.scope.clone(), report)),
            )
            .map_err(|_| anyhow::anyhow!("workspace refusal settlement failed"))?;
        }
        // Settlement and report enqueue share a transaction. A crash before the
        // final marker simply leaves the durable report to be drained on reopen.
        while let Some(p) = self
            .pending_report()
            .map_err(|_| anyhow::anyhow!("missing report"))?
        {
            self.authority
                .report(&p.0, p.1.clone())
                .map_err(|_| anyhow::anyhow!("account report failed"))?;
            self.reported(&p)
                .map_err(|_| anyhow::anyhow!("account receipt failed"))?;
        }
        Ok(())
    }
}

/// Rows looked at in one commit.
const TOGETHER: i64 = 2000;
/// Only a whole frame is read. An expression does not stop at a false part.
const LOAD: &str = "CASE WHEN instr(raw,'host_resources') AND json_valid(raw)
    THEN json_extract(raw,'$.type') IS 'event'
    AND json_extract(raw,'$.event.event') IS 'host_resources' ELSE 0 END";

/// Earlier releases stored each reading of a Machine's load, one every 20
/// seconds. No reader ever used them. Everything else in the table stays.
pub(crate) fn forget_load_readings(db: &Journal) -> Result<()> {
    let mut after = i64::MIN;
    loop {
        let next = db.read_with(|tx| {
            Ok(tx.query_row(
                &format!(
                    "SELECT max(id),count(*) FILTER (WHERE mine) FROM (SELECT rowid AS id,
                     {LOAD} AS mine FROM link_private WHERE rowid>?1 ORDER BY rowid LIMIT ?2)"
                ),
                (after, TOGETHER),
                |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, i64>(1)?)),
            )?)
        })?;
        let (Some(last), found) = next else {
            return Ok(());
        };
        if found > 0 {
            db.write_with(|tx| {
                tx.execute(
                    &format!("DELETE FROM link_private WHERE rowid>?1 AND rowid<=?2 AND {LOAD}"),
                    (after, last),
                )?;
                Ok(())
            })?;
        }
        after = last;
    }
}

#[test]
fn only_load_readings_are_forgotten() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let db = Journal::create(&tmp.path().join("ledger"), &tmp.path().join("witness"))?;
    Joined::install_events(&db)?;
    let load = |n: i64| {
        serde_json::json!({"type":"event","event":{"event":"host_resources","observed_at_ms":n}})
            .to_string()
    };
    let kept = [
        "unknown frame".to_owned(),
        // The words alone, in what an agent wrote or in a broken frame, are no reading.
        serde_json::json!({"type":"runtime","frame":{"session_id":"n-a","text":"\"host_resources\""}})
            .to_string(),
        r#"{"type":"event","event":{"event":"host_resources""#.to_owned(),
        serde_json::json!({"type":"event","event":{"event":"plugin_inventory"}}).to_string(),
    ];
    db.write_with(|tx| {
        let mut add = tx.prepare("INSERT INTO link_private VALUES(?)")?;
        for n in 0..TOGETHER * 2 + 7 {
            add.execute([load(n)])?;
            if n % 1100 == 0
                && let Some(text) = kept.get(usize::try_from(n / 1100)?)
            {
                add.execute([text])?;
            }
        }
        Ok(())
    })?;
    for _ in 0..2 {
        forget_load_readings(&db)?;
        let left = db.read_with(|tx| {
            Ok(tx
                .prepare("SELECT raw FROM link_private ORDER BY rowid")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        assert_eq!(left, kept);
    }
    Ok(())
}
