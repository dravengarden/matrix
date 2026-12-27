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
        let principal = serde_json::to_vec(&("dismiss", owner))?;
        let receipt = Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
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
        let row = self.failure(session)?.context("wrong held input")?;
        ensure!(
            row.input_id == q.input_id && matches!(row.item.status, ledger::Status::Held(_)),
            "wrong held input"
        );
        self.db.dismiss_with(&actor, &q.input_id, |tx| {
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
            if let a::Input::WorkerEvent(input) = &row.item.input {
                skip_frame(tx, q, &input.payload)?;
            }
            Ok(())
        })?;
        self.check_pending();
        Ok(receipt)
    }
}

fn skip_frame(tx: &Transaction<'_>, q: &Dismiss, payload: &str) -> Result<()> {
    let session = &q.session;
    let (attempt, worker): (String, String) = tx.query_row(
        "SELECT c.active,b.worker FROM service_cursor c JOIN service_begin b
          ON b.session=c.session AND b.attempt=c.active WHERE c.session=?",
        [session],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let stream = transcript::Stream::new(session, &worker)?;
    let event = stream.next(tx)?.context("missing held event")?;
    let sequence = stream.candidate(tx)?;
    ensure!(
        events::event_id(tx, session, sequence)? == q.input_id,
        "wrong held input"
    );
    let raw: Value = serde_json::from_str(event.raw())?;
    let held: Value = serde_json::from_str(payload)?;
    let epoch = held["source"]["epoch"].as_u64().context("missing epoch")?;
    let (expected, ended) =
        events::decision_event(session, attempt, sequence, epoch, &raw["frame"]["event"])?;
    ensure!(held == expected, "wrong held input");
    stream.advance(tx, &event)?;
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
