//! A person can consume a parked input without running the Pack.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

impl Joined {
    pub(super) fn dismiss(&self, owner: &Principal, q: &Dismiss) -> Result<Response> {
        ensure!(matches!(owner, Principal::Person(_)), "person required");
        let session = &q.session;
        self.registration(session)?;
        let actor = key(session);
        // Re-evaluation receipts encode the principal alone. Include the action
        // here so the same operation cannot authorize both kinds of review.
        let principal = receipt::Control::Dismiss.encode(owner)?;
        let receipt = Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            stopping: None,
            session: session.clone(),
            operation: q.operation.clone(),
            start: None,
        });
        let prior = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT input_id,principal FROM service_reviews WHERE session=? AND operation=?",
                (session,&q.operation), |r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))
            ).optional()?)
        })?;
        if let Some((id, by)) = prior {
            ensure!(id == q.input_id && principal == by, "operation conflict");
            return Ok(receipt);
        }
        ensure!(!self.db.needs_review(), "review required");
        let record = |tx: &Transaction<'_>| -> Result<()> {
            ensure!(
                !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                    (session, command(&q.operation)),
                    |r| r.get::<_, bool>(0)
                )?,
                "operation conflict"
            );
            tx.execute(
                "INSERT INTO service_reviews VALUES(?,?,?,?)",
                (session, &q.operation, &q.input_id, principal),
            )?;
            Ok(())
        };
        if let Some(ticket) = q.input_id.strip_prefix("execution:") {
            self.execution
                .as_ref()
                .context("execution unavailable")?
                .acknowledge(session, ticket, record)?;
            self.wake_dispatch();
            return Ok(receipt);
        }
        if q.input_id.starts_with("end:")
            || q.input_id.starts_with("cancel:end:")
            || q.input_id.starts_with("sleep:cancel:end:")
        {
            self.withdraw_end(session, &q.input_id, record)?;
            return Ok(receipt);
        }
        // An unbound frame has already advanced the transcript. There is no
        // Pack input to discard and no command to repeat.
        if q.input_id.starts_with("unbound:") || q.input_id.starts_with("refusal:") {
            self.db.write_with(|tx| {
                ensure!(
                    machine::pending_review(tx, session)?.as_ref() == Some(&q.input_id),
                    "wrong held input"
                );
                record(tx)
            })?;
            self.check_pending();
            return Ok(receipt);
        }
        let row = self.failure(session)?.context("wrong held input")?;
        ensure!(
            row.input_id == q.input_id && matches!(row.item.status, ledger::Status::Held(_)),
            "wrong held input"
        );
        self.db.dismiss_with(&actor, &q.input_id, |tx| {
            record(tx)?;
            if let a::Input::WorkerEvent(input) = &row.item.input {
                skip_frame(tx, q, &input.payload, (self.now)())?;
            }
            Ok(())
        })?;
        self.check_pending();
        Ok(receipt)
    }
}

fn skip_frame(tx: &Transaction<'_>, q: &Dismiss, payload: &str, now: u64) -> Result<()> {
    let session = &q.session;
    let (attempt, worker, epoch): (Option<String>, String, u64) = tx.query_row(
        "SELECT c.active,r.worker,r.epoch FROM service_runs r
         LEFT JOIN service_cursor c USING(session)
         WHERE r.session=? AND r.exited=0",
        [session],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let stream = transcript::Stream::new(session, &worker)?;
    let event = stream.next(tx)?.context("missing held event")?;
    let sequence = stream.candidate(tx)?;
    ensure!(
        events::event_id(tx, session, sequence)? == q.input_id,
        "wrong held input"
    );
    let body = body::Body::decode(event.raw())?;
    let held: Value = serde_json::from_str(payload)?;

    let ended = if let Some(id) = attempt {
        let (expected, ended) = events::decision_event(session, id, sequence, epoch, &body)?;
        ensure!(held == expected, "wrong held input");
        ended
    } else {
        ensure!(
            matches!(body, body::Body::Exit(_))
                && held["tag"] == "exit"
                && held["source"] == json!({"session":session,"sequence":sequence,"epoch":epoch}),
            "wrong held input"
        );
        None
    };
    if held["tag"] == "exit" {
        // Skipping the Pack decision cannot confer a restart grant.
        tx.execute(
            "UPDATE service_runs SET exited=1,restart=0 WHERE session=?",
            [session],
        )?;
    }
    reads::advance(tx, session, &worker, &event, now)?;
    tx.execute(
        "INSERT INTO service_skips VALUES(?,?,1)
         ON CONFLICT(session,sequence) DO UPDATE SET skipped=skipped+1",
        (session, sequence),
    )?;
    // A terminal frame still bounds the recorded answer even when the
    // person declines to pass that frame to the Pack.
    if let Some(id) = ended {
        tx.execute(
            "INSERT INTO service_end VALUES(?,?,?,?)",
            (&id, session, worker, event.sequence()),
        )?;
        tx.execute(
            "UPDATE service_cursor SET active=NULL WHERE session=? AND active=?",
            (session, id),
        )?;
    }
    Ok(())
}
