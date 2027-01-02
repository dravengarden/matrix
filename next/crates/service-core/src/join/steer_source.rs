//! A steer owns delivery until proven otherwise. Keep the original queue slot
//! in the journal and the original draft bytes alongside the steer. Releasing
//! the reservation and publishing a negative receipt are one write.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

const STALE: &str = "not accepted: the saved message changed or is no longer available";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS steer_sources(
        session TEXT NOT NULL,operation TEXT NOT NULL,source BLOB NOT NULL,queued TEXT,
        PRIMARY KEY(session,operation), UNIQUE(session,queued)) STRICT;
        CREATE TABLE IF NOT EXISTS steer_reservations(
        session TEXT NOT NULL,operation TEXT NOT NULL,id TEXT NOT NULL,body BLOB,
        PRIMARY KEY(session,operation)) STRICT;",
    )?;
    Ok(())
}

pub(super) fn matches(tx: &Transaction<'_>, q: &Steer) -> Result<bool> {
    if q.consume_source.is_some() && q.target.is_none() {
        return Ok(false);
    }
    let prior = tx
        .query_row(
            "SELECT source FROM steer_sources WHERE session=? AND operation=?",
            (&q.session, &q.operation),
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    Ok(prior
        == q.consume_source
            .as_ref()
            .map(serde_json::to_vec)
            .transpose()?)
}

pub(super) fn consumed(tx: &Transaction<'_>, session: &str, prompt: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM steer_sources WHERE session=? AND queued=?)",
        (session, prompt),
        |r| r.get(0),
    )?)
}

fn same(body: &uploads::More, text: &str) -> Result<()> {
    ensure!(
        body.text == text && body.content.as_ref().is_none_or(Vec::is_empty),
        STALE
    );
    Ok(())
}

impl Joined {
    pub(super) fn prepare_source(
        &self,
        owner: &Principal,
        q: &Steer,
    ) -> Result<Option<(a::Turn, a::Input)>> {
        let Some(source) = &q.consume_source else {
            return Ok(None);
        };
        let s = &q.session;
        self.check_person(owner, s)?;
        ensure!(
            self.offers.steer_source && q.target.is_some(),
            "not accepted: saved message steering unavailable"
        );
        if source.kind == SourceKind::Draft {
            ensure!(self.offers.drafts && source.revision.is_some(), STALE);
            return Ok(None);
        }
        ensure!(
            source.revision.is_none() && !source.id.starts_with("notice:"),
            STALE
        );
        let actor = key(s);
        wait::check_head(&self.db, &actor, (self.now)(), false)?;
        let prior = self.db.read(&actor, None)?.context(STALE)?;
        let rev = prior.expected_rev + 1;
        let state: Value = serde_json::from_str(&prior.proposal.state)?;
        let cursor = &state["cursor"];
        ensure!(
            cursor["phase"] == "running"
                && cursor["current"] == q.prompt
                && cursor["stop_id"].is_null(),
            STALE
        );
        let rows = cursor["queue"].as_array().context(STALE)?;
        let id = &source.id;
        ensure!(rows.iter().any(|r| r == id), STALE);
        let row = command(id);
        let body = self
            .prompt_body(s, &row, &self.message(s, &row)?)?
            .context(STALE)?;
        same(&body, &q.text)?;
        let input = a::Input::Message(a::Message {
            tag: a::MessageTag::Message,
            payload: json!({"tag":"reserve_steer","by":"person","prompt":id}).to_string(),
        });
        let edit: a::Turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
            "input_id":decision(q),"proposal":{"state":state.to_string(),"log":[],"messages":[],"timers":[],
            "answer":{"tag":"accepted"},"effects":[]}}),
        )?;

        Ok(Some((edit, input)))
    }
}

fn decision(q: &Steer) -> String {
    format!("command:steer-source/{}", q.operation)
}

fn withdraw(q: &Steer, id: &str) -> Request {
    Request::Withdraw(Withdraw {
        tag: WithdrawTag::Withdraw,
        session: q.session.clone(),
        operation: q.operation.clone(),
        prompt: id.to_owned(),
        to_draft: None,
    })
}

pub(super) fn take(tx: &Transaction<'_>, q: &Steer) -> Result<()> {
    let Some(source) = &q.consume_source else {
        return Ok(());
    };
    let s = &q.session;
    let id = &source.id;
    ensure!(
        manage::trashed(tx, s)?.is_none() && !manage::resting(tx, s)?,
        STALE
    );
    let (queued, body) = match source.kind {
        SourceKind::Queued => {
            ensure!(calls_notice::origin(tx, s, id)?.is_none(), STALE);
            queue::save(tx, s, &decision(q), &withdraw(q, id))?;
            tx.execute("DELETE FROM queue_leases WHERE session=? AND id=?", (s, id))?;
            (Some(id), None)
        }
        SourceKind::Draft => {
            let mark = DraftMark {
                id: id.clone(),
                revision: source.revision.context(STALE)?,
            };
            let bytes=tx.query_row("SELECT body FROM service_drafts WHERE session=? AND id=? AND revision=? AND body IS NOT NULL",
                (s,id,mark.revision),|r|r.get::<_,Vec<u8>>(0)).optional()?.context(STALE)?;
            same(&serde_json::from_slice(&bytes)?, &q.text)?;
            // Preserve the rowid and any explicit sort rank. A timer may
            // not independently send a message reserved for steering.
            ensure!(!timers::timed(tx, s, &mark)?, STALE);
            drafts::change(tx, s, &mark, None)?;
            (None, Some(bytes))
        }
    };
    tx.execute(
        "INSERT INTO steer_reservations VALUES(?,?,?,?)",
        (s, &q.operation, id, body),
    )?;
    tx.execute(
        "INSERT INTO steer_sources VALUES(?,?,?,?)",
        (s, &q.operation, serde_json::to_vec(source)?, queued),
    )?;
    Ok(())
}

/// Only final evidence releases the slot. A late negative may resolve an
/// unknown, but no disconnect, timeout or restart is such evidence.
pub(super) fn settle(tx: &Transaction<'_>, effect: &str) -> Result<()> {
    let row = tx
        .query_row(
            "SELECT r.session,r.operation,r.id,r.body,s.state
        FROM steer_reservations r JOIN service_steers s USING(session,operation)
        WHERE s.effect=? AND s.state IN ('taken','not_delivered')",
            [effect],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<Vec<u8>>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((s, op, id, body, state)) = row else {
        return Ok(());
    };
    if state == "not_delivered" {
        if let Some(body) = body {
            let restored = tx.execute(
                "UPDATE service_drafts SET body=?,revision=revision+1
                 WHERE session=? AND id=? AND body IS NULL",
                (body, &s, &id),
            )?;
            ensure!(restored == 1, STALE);
        } else {
            ensure!(
                tx.execute(
                    "DELETE FROM service_dropped WHERE session=? AND id=? AND decision=?",
                    (&s, command(&id), format!("command:steer-source/{op}"))
                )? == 1,
                STALE
            );
            tx.execute(
                "UPDATE steer_sources SET queued=NULL WHERE session=? AND operation=?",
                (&s, &op),
            )?;
        }
    } else if body.is_some() {
        tx.execute(
            "DELETE FROM service_draft_positions WHERE session=? AND id=?",
            (&s, &id),
        )?;
    } else {
        // The next actor commit retires this slot along with the prompt.
        return Ok(());
    }
    tx.execute(
        "DELETE FROM steer_reservations WHERE session=? AND operation=?",
        (&s, &op),
    )?;
    Ok(())
}

#[derive(Default, PartialEq)]
pub(super) struct Slots(Vec<(String, bool)>);
pub(super) fn slots(tx: &Transaction<'_>, s: &str) -> Result<Slots> {
    let mut stmt = tx.prepare_cached(
        "SELECT r.id,s.state='taken' FROM steer_reservations r
        JOIN service_steers s USING(session,operation)
        WHERE r.session=? AND r.body IS NULL ORDER BY r.id",
    )?;
    Ok(Slots(
        stmt.query_map([s], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?,
    ))
}

impl Slots {
    pub(super) fn empty(&self) -> bool {
        self.0.is_empty()
    }
    fn hides(&self, id: &Value) -> bool {
        self.0.iter().any(|(key, _)| id == key)
    }
    pub(super) fn hide(&self, state: &mut Value) {
        if self.empty() {
            return;
        }
        if let Some(q) = state["cursor"]["queue"].as_array_mut() {
            q.retain(|id| !self.hides(id));
        }
        if let Some(p) = state["prompts"].as_array_mut() {
            p.retain(|row| !self.hides(&row["id"]));
        }
    }
    pub(super) fn visible(&self, raw: &str) -> Result<String> {
        if self.empty() {
            return Ok(raw.into());
        }
        let mut state = serde_json::from_str(raw)?;
        self.hide(&mut state);
        Ok(serde_json::to_string(&state)?)
    }
    // Pack sees only actionable rows. Carry the other slots across turns
    // until either the negative releases them or the positive consumes them.
    pub(super) fn carry(&self, prior: &str, next: &mut String) -> Result<()> {
        let before: Value = serde_json::from_str(prior)?;
        let mut after: Value = serde_json::from_str(next)?;
        let old = before["cursor"]["queue"].as_array().context(STALE)?;
        for (i, id) in old.iter().enumerate() {
            if !self.0.iter().any(|(key, taken)| !taken && id == key) {
                continue;
            }
            let q = after["cursor"]["queue"].as_array_mut().context(STALE)?;
            ensure!(q.len() < 128 && !q.contains(id), "not accepted: queue full");
            // Anchor to surviving neighbours when a preceding prompt ran
            // or a new prompt was inserted at the front while we waited.
            let at = old[i + 1..]
                .iter()
                .find_map(|next| q.iter().position(|x| x == next))
                .or_else(|| {
                    old[..i].iter().rev().find_map(|previous| {
                        q.iter().position(|x| x == previous).map(|pos| pos + 1)
                    })
                })
                .unwrap_or(0);
            q.insert(at, id.clone());
            let prompt = before["prompts"]
                .as_array()
                .context(STALE)?
                .iter()
                .find(|p| p["id"] == *id)
                .context(STALE)?;
            // The Pack limits prompts (including the running one), not
            // only queued IDs. A reservation still occupies a place.
            let prompts = after["prompts"].as_array_mut().context(STALE)?;
            ensure!(prompts.len() < 128, "not accepted: queue full");
            prompts.push(prompt.clone());
        }
        *next = serde_json::to_string(&after)?;
        Ok(())
    }
    pub(super) fn commit(&self, tx: &Transaction<'_>, s: &str) -> Result<()> {
        ensure!(slots(tx, s)? == *self, CHANGED);
        for (id, taken) in &self.0 {
            if *taken {
                tx.execute(
                    "DELETE FROM steer_reservations WHERE session=? AND id=? AND body IS NULL",
                    (s, id),
                )?;
            }
        }
        Ok(())
    }
}

#[test]
fn pending_position_tracks_neighbours_and_releases_only_on_proof() -> Result<()> {
    let slots = Slots(vec![("saved".into(), false)]);
    let before = json!({"cursor":{"queue":["first","saved","last"]},"prompts":[{"id":"saved","text":"original"}]});
    let mut after = json!({"cursor":{"queue":["last","new"]},"prompts":[]}).to_string();
    slots.carry(&before.to_string(), &mut after)?;
    let mut state: Value = serde_json::from_str(&after)?;
    assert_eq!(state["cursor"]["queue"], json!(["saved", "last", "new"]));
    assert_eq!(state["prompts"], before["prompts"]);
    let mut full =
        json!({"cursor":{"queue":[]},"prompts":vec![json!({"id":"other"});128]}).to_string();
    assert!(slots.carry(&before.to_string(), &mut full).is_err());
    slots.hide(&mut state);
    assert_eq!(state["cursor"]["queue"], json!(["last", "new"]));
    assert_eq!(state["prompts"], json!([]));
    Ok(())
}
