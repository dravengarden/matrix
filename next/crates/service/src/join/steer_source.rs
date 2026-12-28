//! The steer owns the only delivery effect. The same SQLite commit consumes
//! a draft revision or advances the session actor by a validated withdrawal.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

const STALE: &str = "not accepted: the saved message changed or is no longer available";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS steer_sources(
        session TEXT NOT NULL,operation TEXT NOT NULL,source BLOB NOT NULL,queued TEXT,
        PRIMARY KEY(session,operation), UNIQUE(session,queued)) STRICT;",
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
        let mut state: Value = serde_json::from_str(&prior.proposal.state)?;
        let cursor = &mut state["cursor"];
        ensure!(
            cursor["phase"] == "running"
                && cursor["current"] == q.prompt
                && cursor["stop_id"].is_null(),
            STALE
        );
        let rows = cursor["queue"].as_array_mut().context(STALE)?;
        let id = &source.id;
        let index = rows.iter().position(|r| r == id).context(STALE)?;
        rows.remove(index);
        state["prompts"]
            .as_array_mut()
            .context(STALE)?
            .retain(|p| p["id"] != *id);
        let row = command(id);
        let body = self
            .prompt_body(s, &row, &self.message(s, &row)?)?
            .context(STALE)?;
        same(&body, &q.text)?;
        let input = a::Input::Message(a::Message {
            tag: a::MessageTag::Message,
            payload: json!({"tag":"withdraw","by":"person","prompt":id}).to_string(),
        });
        let edit: a::Turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
            "input_id":decision(q),"proposal":{"state":state.to_string(),"log":[],"messages":[],"timers":[],
            "answer":{"tag":"accepted"},"effects":[]}}),
        )?;
        queue::validate(&withdraw(q, id), &prior.proposal.state, &edit.proposal)?;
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
    let queued = match source.kind {
        SourceKind::Queued => {
            ensure!(calls_notice::origin(tx, s, id)?.is_none(), STALE);
            queue::save(tx, s, &decision(q), &withdraw(q, id))?;
            tx.execute("DELETE FROM queue_leases WHERE session=? AND id=?", (s, id))?;
            Some(id)
        }
        SourceKind::Draft => {
            let mark = DraftMark {
                id: id.clone(),
                revision: source.revision.context(STALE)?,
            };
            let bytes=tx.query_row("SELECT body FROM service_drafts WHERE session=? AND id=? AND revision=? AND body IS NOT NULL",
                (s,id,mark.revision),|r|r.get::<_,Vec<u8>>(0)).optional()?.context(STALE)?;
            same(&serde_json::from_slice(&bytes)?, &q.text)?;
            drafts::take(tx, s, &mark)?;
            None
        }
    };
    tx.execute(
        "INSERT INTO steer_sources VALUES(?,?,?,?)",
        (s, &q.operation, serde_json::to_vec(source)?, queued),
    )?;
    Ok(())
}
