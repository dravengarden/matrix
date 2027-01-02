//! A Codex turn whose old access failed stays finished. Once the Machine
//! confirms a newer credential, only subsequent work may wake the session.
use super::*;
use machine_link::View;
use machine_wire::{ProviderAccountId, RuntimeEvent as Event};
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeSet;

pub(super) type Confirmed = dyn Fn() -> Option<(ProviderAccountId, u64)> + Send + Sync;
// Only an explicit exception for a later person submission is transient.
pub(super) type Tracking = BTreeMap<String, (String, BTreeSet<String>)>;

struct SentPrompt {
    worker: String,
    epoch: u64,
    attempt: String,
    position: u64,
    warnings: Vec<u64>,
    manual: BTreeSet<String>,
}

// Earlier readers ignore these internal receipts. Bind to the actual
// attempt, not the launch generation (which names the conversation home).
pub(super) fn sent(tx: &Transaction<'_>, v: &View, id: &str, number: u64) -> Result<()> {
    let launch = &v.binding.launch;
    let account = &launch.provider_account_id;
    let data = serde_json::to_string(&(account, number))?;
    // This prompt supersedes any earlier refused attempt on the session.
    tx.execute(
        "DELETE FROM service_reviews WHERE session=? AND input_id GLOB 'codex-held:*'",
        [&launch.session_id],
    )?;
    tx.execute(
        "INSERT INTO service_reviews(session,operation,input_id,principal)
        SELECT session,?1,?2,principal FROM service_ops WHERE session=?3 AND attempt=?4",
        (
            format!("codex-proof/{id}"),
            format!("codex-sent:{data}"),
            &launch.session_id,
            id,
        ),
    )?;
    Ok(())
}

fn refused(event: &Event) -> bool {
    let Event::TurnEnded { stop_reason, .. } = event else {
        return false;
    };
    provider_signals::credential_refused("codex", event)
        || matches!(
            stop_reason.as_str(),
            "error: Authentication required"
                | "error: Provider authentication required - Codex credentials expired or were rejected. Reconnect the same Codex account in Settings > Providers, then retry this session. Matrix will reload its credentials without replacing the established session; switching accounts requires a new session.: \"Authentication required\""
        )
}

fn evidence(
    tx: &Transaction<'_>,
    s: &str,
    v: &View,
    account: &ProviderAccountId,
    current: u64,
) -> Result<Option<SentPrompt>> {
    if tx.query_row(
        "SELECT count(*) FROM service_reviews WHERE session=? AND input_id GLOB 'codex-held:*'",
        [s],
        |r| r.get::<_, u64>(0),
    )? != 1
    {
        return Ok(None);
    }
    let Some(id) = anyway::latest(tx, s, v)? else {
        return Ok(None);
    };
    let Some(worker) = &v.binding.worker else {
        return Ok(None);
    };
    let row = tx
        .query_row(
            "SELECT r.input_id,b.position,e.position FROM service_reviews r
         JOIN service_begin b ON b.session=r.session AND b.attempt=?3 AND b.worker=?4
         JOIN service_end e ON e.session=b.session AND e.worker=b.worker AND e.attempt=b.attempt
         WHERE r.session=?1 AND r.operation=?2 AND b.position<e.position",
            (s, format!("codex-proof/{id}"), &id, worker),
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, u64>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((data, start, position)) = row else {
        return Ok(None);
    };
    let Some((old, number)) = data
        .strip_prefix("codex-held:")
        .and_then(|raw| serde_json::from_str::<(ProviderAccountId, u64)>(raw).ok())
    else {
        return Ok(None);
    };
    if number == 0
        || number >= current
        || old != *account
        || old != v.binding.launch.provider_account_id
        || position > v.cursor()
    {
        return Ok(None);
    }
    // Only the matched prompt and its immediate crash report. A different
    // warning or a later, unbound event still needs review.
    let mut query=tx.prepare("SELECT position FROM service_answer_refusals u
        WHERE session=? AND worker=? AND position>? AND position<=?
        AND NOT EXISTS (SELECT 1 FROM service_reviews r WHERE r.session=u.session AND r.input_id='refusal:'||u.id)
        ORDER BY position LIMIT 8")?;
    let warnings = query
        .query_map(
            (s, worker, start, v.cursor().min(position.saturating_add(1))),
            |r| r.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(SentPrompt {
        worker: worker.clone(),
        epoch: v.binding.epoch,
        attempt: id,
        position,
        warnings,
        manual: BTreeSet::new(),
    }))
}

impl Joined {
    pub(crate) fn with_confirmed_credential(
        mut self,
        f: impl Fn() -> Option<(ProviderAccountId, u64)> + Send + Sync + 'static,
    ) -> Self {
        self.confirmed_credential = Arc::new(f);
        self
    }
    // Capture before intake. A submission already in flight when the
    // failure arrives is queued work, not a fresh decision by the owner.
    pub(super) fn refused_attempt(&self, s: &str) -> Result<Option<String>> {
        self.db.read_with(|tx| {
            let mut rows=tx.prepare_cached(
                "SELECT operation FROM service_reviews WHERE session=? AND input_id GLOB 'codex-held:*' LIMIT 2",
            )?;
            let mut held=rows.query([s])?;
            let Some(row)=held.next()? else{return Ok(None)};
            let operation:String=row.get(0)?;
            if held.next()?.is_some(){return Ok(None);}
            Ok(operation.strip_prefix("codex-proof/").map(str::to_owned))
        })
    }

    pub(super) fn requested_after_failure(&self, s: &str, attempt: &str, op: &str) {
        let mut rt = self.runtime.lock().unwrap();
        let entry = rt.credentials.entry(s.into()).or_default();
        if entry.0 != attempt {
            *entry = (attempt.into(), BTreeSet::new());
        }
        entry.1.insert(op.into());
        drop(rt);
        self.wake_dispatch();
    }

    pub(super) fn after_refresh(&self) -> Result<()> {
        if !self.vault || self.db.needs_review() {
            return Ok(());
        }
        let pending = self.db.read_with(|tx| {
            let mut q = tx.prepare_cached(
                "SELECT DISTINCT session FROM service_reviews WHERE input_id GLOB 'codex-held:*'",
            )?;
            Ok(q.query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        if pending.is_empty() {
            return Ok(());
        }
        let Some((account, current)) = (self.confirmed_credential)() else {
            return Ok(());
        };
        for s in pending {
            let done = self.refreshed(&s, &account, current);
            if self.apart(&s, "refresh", done) == Some(true) {
                self.changed(&s);
            }
        }
        Ok(())
    }

    fn refreshed(&self, s: &str, account: &ProviderAccountId, current: u64) -> Result<bool> {
        let Some(v) = self.db.read_with(|tx| machine::view(tx, s))? else {
            return Ok(false);
        };
        if !again::dead(&v)
            || v.binding.account != self.scope
            || v.binding.launch.provider != "codex"
            || v.turn.is_some()
            || v.uncertain_effect
            || v.uncertain_sequence.is_some()
            || !v.permissions.is_empty()
            || !matches!((self.gate)(s), StartGate::Open)
        {
            return Ok(false);
        }
        let Some(mut t) = self
            .db
            .read_with(|tx| evidence(tx, s, &v, account, current))?
        else {
            return Ok(false);
        };
        if let Some((id, manual)) = self.runtime.lock().unwrap().credentials.get(s)
            && id == &t.attempt
        {
            t.manual = manual.clone();
        }
        let Some(reg) = self.find_registration(s)? else {
            return Ok(false);
        };
        if !reg.owner.signed_in() || reg.provider != "codex" || self.only_person(&reg) {
            return Ok(false);
        }
        let Some(record) = self.db.read(&key(s), None)? else {
            return Ok(false);
        };
        let rev = record.expected_rev + 1;
        let state: Value = serde_json::from_str(&record.proposal.state)?;
        let cursor = &state["cursor"];
        if cursor["stopped"] == true || state["paused_by_stop"] == true {
            return Ok(false);
        }
        // Do the common blocked case under a read transaction. In
        // particular an unrelated review may remain open indefinitely.
        if !self
            .db
            .read_with(|tx| Ok(!t.warnings.is_empty() || can_release(tx, s, &state, &t)?))?
        {
            return Ok(false);
        }
        let done = self.db.write_with(|tx| {
            if machine::view(tx, s)?.as_ref() != Some(&v)
                || !tx.query_row(
                    "SELECT max(revision) IS ? FROM log WHERE actor=?",
                    (rev, key(s)),
                    |r| r.get::<_, bool>(0),
                )?
                || pausing::mark(tx, s)?.is_some()
                || manage::trashed(tx, s)?.is_some()
                || !evidence(tx, s, &v, account, current)?
                    .is_some_and(|x| x.attempt == t.attempt && x.position == t.position)
                || again::ending(tx, s, &v)?
                || again::wished(tx, s)?
            {
                return Ok(None);
            }
            shelved::open(tx, s)?;
            // Keep the original warning keys against replay. Record a
            // resolution by renewal, never a person's Dismiss command.
            let owner = serde_json::to_vec(&reg.owner)?;
            let mut changed = false;
            for n in &t.warnings {
                changed |= tx.execute(
                    "INSERT OR IGNORE INTO service_reviews
                         SELECT session,'renewed/'||id||'/'||?4,'refusal:'||id,?5
                         FROM service_answer_refusals
                         WHERE session=?1 AND worker=?2 AND position=?3",
                    (s, &t.worker, n, current, &owner),
                )? != 0;
            }
            if !can_release(tx, s, &state, &t)? {
                return Ok(Some(changed));
            }
            let op = delivery::digest(&("renewed", s, t.epoch, &t.attempt, current))?;
            if tx.execute(
                "INSERT OR IGNORE INTO service_reviews VALUES(?,?,'renewed',?)",
                (s, &op, &owner),
            )? != 0
            {
                changed = true;
                tx.execute(
                    "INSERT INTO service_again VALUES(?,?,?,?)",
                    (s, t.epoch, &op, &owner),
                )?;
            }
            tx.execute(
                "DELETE FROM service_reviews WHERE session=? AND operation=?",
                (s, format!("codex-proof/{}", t.attempt)),
            )?;
            Ok(Some(changed))
        })?;
        Ok(done == Some(true))
    }
}

// The existing recovery receipt doubles as a durable limit. A crash,
// cancellation, another rotation or a manual send cannot reset the limit.
fn can_release(tx: &Transaction<'_>, s: &str, state: &Value, t: &SentPrompt) -> Result<bool> {
    if manage::resting(tx, s)? {
        return Ok(false);
    }
    let head = again::unclaimed_prompt(tx, s, state)?
        .map(|(op, _)| op)
        .or_else(|| state["cursor"]["queue"][0].as_str());
    let Some(head) = head else { return Ok(false) };
    Ok(t.manual.contains(head) || !spent(tx, s)?)
}

fn spent(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_reviews WHERE session=? AND input_id='renewed')",
        [s],
        |r| r.get(0),
    )?)
}

pub(super) fn completed(tx: &Transaction<'_>, s: &str, pos: &events::Position) -> Result<()> {
    if pos.payload["tag"] == "finished" {
        let frame: Value = serde_json::from_str(pos.event.raw())?;
        if let Some(id) = &pos.ended {
            let key = format!("codex-proof/{id}");
            let raw = &frame["frame"];
            if raw["agent_no"].is_null()
                && raw["event"]["turn_id"].as_str() == Some(id)
                && serde_json::from_value::<Event>(raw["event"].clone())
                    .is_ok_and(|event| refused(&event))
            {
                // Same transaction as service_end and the held session.
                tx.execute(
                    "UPDATE service_reviews SET input_id='codex-held:'||substr(input_id,length('codex-sent:')+1)
                    WHERE session=? AND operation=? AND input_id GLOB 'codex-sent:*'",
                    (s, key),
                )?;
            } else {
                tx.execute("DELETE FROM service_reviews WHERE session=? AND operation=? AND input_id GLOB 'codex-sent:*'",(s,key))?;
            }
        }
        if frame["frame"]["event"]["stop_reason"]
            .as_str()
            .map(events::Ending::of)
            == Some(events::Ending::Finished)
            && spent(tx, s)?
        {
            tx.execute("UPDATE service_reviews SET input_id='renewed:finished' WHERE session=? AND input_id='renewed'",[s])?;
        }
    }
    Ok(())
}

/// Refusal 1 came before the turn began, refusal 2 inside it. The renewed
/// credential answers only the second one.
#[test]
fn an_older_open_refusal_holds_whatever_was_reviewed_later() -> Result<()> {
    let mut conn = rusqlite::Connection::open_in_memory()?;
    let tx = conn.transaction()?;
    tx.execute_batch("CREATE TABLE attempts(destination TEXT,outcome BLOB)")?;
    manage::install(&tx)?;
    machine::install(&tx)?;
    tx.execute_batch(
        "CREATE TABLE service_reviews(session TEXT,operation TEXT,input_id TEXT,principal BLOB);
         INSERT INTO service_answer_refusals VALUES(1,'n-test','w',4),(2,'n-test','w',6);
         INSERT INTO service_reviews VALUES('n-test','renewed/2/7','refusal:2',NULL);",
    )?;
    let sent = SentPrompt {
        worker: "w".into(),
        epoch: 1,
        attempt: "a".into(),
        position: 7,
        warnings: vec![6],
        manual: Default::default(),
    };
    let state = json!({"cursor":{"queue":["next"]}});
    let open = machine::pending_review(&tx, "n-test")?;
    assert_eq!(open.as_deref(), Some("refusal:1"));
    assert!(!can_release(&tx, "n-test", &state, &sent)?);
    tx.execute(
        "INSERT INTO service_reviews VALUES('n-test','dismiss','refusal:1',NULL)",
        [],
    )?;
    assert!(can_release(&tx, "n-test", &state, &sent)?);
    Ok(())
}

#[test]
fn unbound_waits_without_writes_and_only_success_restores_release() -> Result<()> {
    let mut conn = rusqlite::Connection::open_in_memory()?;
    let tx = conn.transaction()?;
    tx.execute_batch("CREATE TABLE attempts(destination TEXT,outcome BLOB)")?;
    manage::install(&tx)?;
    machine::install(&tx)?;
    tx.execute_batch(
        "CREATE TABLE service_reviews(session TEXT,operation TEXT,input_id TEXT,principal BLOB);",
    )?;
    let s = "n-test";
    let state = json!({"cursor":{"queue":["next"]}});
    let mut sent = SentPrompt {
        worker: "worker-1".into(),
        epoch: 1,
        attempt: "a".into(),
        position: 2,
        warnings: vec![],
        manual: Default::default(),
    };
    machine::flag(&tx, s, "worker-1", 1)?;
    for _ in 0..3 {
        assert!(!can_release(&tx, s, &state, &sent)?);
    }
    tx.execute(
        "INSERT INTO service_reviews VALUES(?,'dismiss','unbound:1',NULL)",
        [s],
    )?;
    assert!(can_release(&tx, s, &state, &sent)?);
    tx.execute(
        "INSERT INTO service_reviews VALUES(?,'used','renewed',NULL)",
        [s],
    )?;
    assert!(!can_release(&tx, s, &state, &sent)?);
    sent.manual.insert("other".into());
    assert!(!can_release(&tx, s, &state, &sent)?);
    sent.manual.insert("next".into());
    assert!(can_release(&tx, s, &state, &sent)?);
    sent.manual.clear();
    for (reason, ready) in [
        ("Cancelled", false),
        ("error: Authentication required", false),
        ("EndTurn", true),
    ] {
        let raw = json!({"type":"runtime","frame":{"type":"worker_event","session_id":s,"worker_epoch":"worker-1","runtime_seq":3,"event":{"event":"turn_ended","turn_id":"a","stop_reason":reason}}});
        let event = transcript::Stream::new(s, "worker-1")?.decode(raw.to_string())?;
        completed(
            &tx,
            s,
            &events::Position {
                input_id: "end".into(),
                worker: "worker-1".into(),
                event,
                payload: json!({"tag":"finished"}),
                sequence: 3,
                ended: Some("a".into()),
            },
        )?;
        assert_eq!(can_release(&tx, s, &state, &sent)?, ready);
    }
    Ok(())
}

#[test]
fn refusal_evidence_rolls_back_with_the_turn() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE service_reviews(session TEXT,operation TEXT,input_id TEXT,principal BLOB);
        INSERT INTO service_reviews VALUES('n-test','codex-proof/a','codex-sent:[\"default\",2]',NULL);")?;
    let raw = json!({"type":"runtime","frame":{"type":"worker_event","session_id":"n-test","worker_epoch":"worker-1","runtime_seq":3,"event":{"event":"turn_ended","turn_id":"a","stop_reason":"error: Authentication required"}}});
    let pos = events::Position {
        input_id: "end".into(),
        worker: "worker-1".into(),
        event: transcript::Stream::new("n-test", "worker-1")?.decode(raw.to_string())?,
        payload: json!({"tag":"finished"}),
        sequence: 3,
        ended: Some("a".into()),
    };
    for commit in [false, true] {
        let tx = db.transaction()?;
        completed(&tx, "n-test", &pos)?;
        if commit {
            tx.commit()?;
        } else {
            tx.rollback()?;
        }
        let input: String =
            db.query_row("SELECT input_id FROM service_reviews", [], |r| r.get(0))?;
        let phase = if commit { "held" } else { "sent" };
        assert_eq!(input, format!("codex-{phase}:[\"default\",2]"));
    }
    Ok(())
}
