//! A person's instruction to end one worker is independent of the Pack inbox.
//! The control is single-use. Its acknowledgement never proves process exit.
use super::*;
use machine_link::{Action, View};
use rusqlite::{OptionalExtension, Transaction};

fn target(
    tx: &Transaction<'_>,
    scope: &str,
    session: &str,
    id: &str,
    active: bool,
) -> Result<View> {
    let v = machine::view(tx, session)?.context("no matching worker")?;
    // On this Machine an ordinary stop_session permanently deletes the session.
    // Its acknowledgement can precede the unit stop. Never queue it for a lost route.
    ensure!(
        !v.unreachable,
        "not accepted: Worker exit is unconfirmed. Check the worker on the Machine before resuming."
    );
    let r = machine::receipt(tx, scope, id)?.context("no matching worker")?;
    // Late prompt or Stop evidence cannot undo a person's request for
    // this worker to end. The original worker and target remain pinned.
    let repeat = !v.exited
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_ends
         WHERE session=? AND epoch=? AND worker=? AND target=?)",
            (session, v.binding.epoch, &v.binding.worker, id),
            |row| row.get::<_, bool>(0),
        )?;
    // A dismissed finish is in history, but the Pack still names that
    // prompt as current. Never use an older turn to stop a later one.
    let dismissed = matches!(r.outcome,a::Outcome::Written(_)) && tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_end e JOIN service_skips k USING(session)
         WHERE e.session=? AND e.attempt=? AND e.worker=? AND NOT EXISTS
         (SELECT 1 FROM service_begin b WHERE b.session=e.session AND b.worker=e.worker AND b.position>e.position))",
        (session,id,&v.binding.worker),|row|row.get::<_,bool>(0))?;
    let stopping = v.turn.as_deref() == Some(id)
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM attempts JOIN link_targets ON id=attempt_id
         WHERE destination=? AND epoch=? AND worker=? AND turn=? AND action=?
         AND reviewed=0 AND (outcome IS NULL OR outcome=?))",
            (
                session,
                v.binding.epoch,
                &v.binding.worker,
                id,
                serde_json::to_vec(&Action::Cancel)?,
                serde_json::to_vec(&a::Outcome::Unknown(a::Unknown {
                    tag: a::UnknownTag::Unknown,
                }))?,
            ),
            |row| row.get::<_, bool>(0),
        )?;
    ensure!(
        v.binding.account == scope
            && v.binding.epoch == r.request.attempt.epoch
            && r.request.attempt.session == session
            && !r.reviewed
            && (repeat
                || ((active || v.exited)
                    && (dismissed || stopping || matches!(r.outcome, a::Outcome::Unknown(_)))))
            && (r.request.action == Action::Start
                || (matches!(r.request.action, Action::Prompt(_)) && r.worker == v.binding.worker)),
        "no matching worker"
    );
    Ok(v)
}

pub(super) fn exited(tx: &Transaction<'_>, v: &View) -> Result<()> {
    let s = &v.binding.launch.session_id;
    if v.exited
        && let Some(worker) = &v.binding.worker
    {
        // The link reports the launch ending. A prompt without turn_started
        // has its own reservation and needs the same positive exit proof.
        let pending = tx
            .query_row(
                "SELECT target,number FROM service_ends JOIN attempts ON attempt_id=target
             JOIN link_targets ON id=target WHERE session=? AND service_ends.epoch=?
             AND service_ends.worker=? AND action<>? AND reviewed=0 AND reported=0
             AND NOT EXISTS(SELECT 1 FROM service_end WHERE attempt=target)",
                (
                    s,
                    v.binding.epoch,
                    worker,
                    serde_json::to_vec(&Action::Start)?,
                ),
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?)),
            )
            .optional()?;
        if let Some((id, number)) = pending {
            tx.execute(
                "UPDATE service_ends SET reported=1 WHERE session=? AND epoch=?",
                (s, v.binding.epoch),
            )?;
            machine::queue(
                tx,
                Some((
                    v.binding.account.clone(),
                    account_authority::Report {
                        session: s.clone(),
                        id,
                        number,
                        what: account_authority::Reported::Ended,
                    },
                )),
            )?;
        }
        // An exit before Ready still belongs to this authenticated start.
        tx.execute(
            "UPDATE service_runs SET worker=? WHERE session=? AND epoch=? AND worker IS NULL",
            (worker, s, v.binding.epoch),
        )?;
    }
    Ok(())
}

impl Joined {
    pub(super) fn unreachable_epoch(&self, session: &str) -> Result<Option<u64>> {
        self.db.read_with(|tx| {
            Ok(machine::view(tx, session)?
                .filter(|v| v.unreachable)
                .map(|v| v.binding.epoch))
        })
    }

    pub(super) fn end_worker(&self, owner: &Principal, q: &EndWorker) -> Result<Response> {
        ensure!(matches!(owner, Principal::Person(_)), "person required");
        let s = &q.session;
        self.registration(s)?;
        let principal = serde_json::to_vec(&("end_worker", owner))?;
        let receipt = Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            session: s.clone(),
            operation: q.operation.clone(),
            start: None,
        });
        if let Some((id, by)) = self.db.read_with(|tx| {
            Ok(tx.query_row(
            "SELECT input_id,principal FROM service_reviews WHERE session=? AND operation=?",
            (s,&q.operation),|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()?)
        })? {
            ensure!(id == q.attempt_id && by == principal, "operation conflict");
            return Ok(receipt);
        }
        ensure!(!self.db.needs_review(), "review required");
        let current = self.db.read(&key(s), None)?.context("unknown session")?;
        let state: Value = serde_json::from_str(&current.proposal.state)?;
        let active = state["cursor"]["attempt_id"] == q.attempt_id;
        let actor = format!("end:{s}");
        let rev = self
            .db
            .read(&actor, None)?
            .map_or(0, |t| t.expected_rev + 1);
        let id = format!("end:{s}:{}", rev + 1);
        let input = serde_json::to_string(q)?;
        let turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
            "input_id":command(&q.operation),"proposal":{"state":"{}","log":[],"messages":[],"timers":[],
            "answer":{"tag":"accepted"},"effects":[{"effect_id":id,"kind":"end_worker","class":"never_repeat","payload":input}]}}),
        )?;
        let result = self.db.clone().command_with(
            turn,
            &a::Input::Message(a::Message {
                tag: a::MessageTag::Message,
                payload: input,
            }),
            |tx| {
                let v = target(tx, &self.scope, s, &q.attempt_id, active)?;
                let worker = v.binding.worker.as_ref().context("no matching worker")?;
                ensure!(
                    !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                        (s, command(&q.operation)),
                        |r| r.get::<_, bool>(0)
                    )?,
                    "operation conflict"
                );
                tx.execute(
                    "INSERT INTO service_reviews VALUES(?,?,?,?)",
                    (s, &q.operation, &q.attempt_id, principal),
                )?;
                // Repoint only after the prior control has a durable attempt.
                // Its receipt remains available under the original operation.
                ensure!(tx.execute(
                    "INSERT INTO service_ends(session,epoch,worker,target,effect) VALUES(?,?,?,?,?)
                     ON CONFLICT(session,epoch) DO UPDATE SET effect=excluded.effect
                     WHERE worker=excluded.worker AND target=excluded.target AND NOT ?
                     AND EXISTS(SELECT 1 FROM attempts WHERE attempt_id=service_ends.effect)",
                    (s, v.binding.epoch, worker, &q.attempt_id, &id, v.exited),
                )?==1, "worker not resolved");
                exited(tx, &v)
            },
        )?;
        ensure!(result == a::Commit::Committed, "concurrent change");
        self.wake_dispatch();
        Ok(receipt)
    }

    // Retire native control results without passing them to the session Pack.
    pub(super) fn drain_control(&self, actor: &str, now: u64) -> Result<()> {
        while let Some((input_id, input)) = self.db.next(actor, now)? {
            ensure!(
                matches!(input, a::Input::EffectResult(_)),
                "unexpected control input"
            );
            let last = self.db.read(actor, None)?.context("missing control")?;
            let rev = last.expected_rev + 1;
            let turn = serde_json::from_value(
                json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
                "input_id":input_id,"proposal":{"state":"{}","log":[],"messages":[],"timers":[],"effects":[]}}),
            )?;
            if self.db.clone().commit_with(turn, |_| Ok(()))? != a::Commit::Committed {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn pending_end(&self, session: &str) -> Result<Option<(u64, String, String)>> {
        self.db.read_with(|tx| {
            let Some(v) = machine::view(tx, session)? else {
                return Ok(None);
            };
            if v.exited {
                return Ok(None);
            }
            Ok(tx
                .query_row(
                    "SELECT epoch,effect,worker FROM service_ends
                 WHERE session=? AND epoch=? AND worker=?
                 AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect)",
                    (session, v.binding.epoch, v.binding.worker),
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?)
        })
    }
}
