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

// An unanswered prompt owns a separate account reservation. Point the
// exit report at it, exactly as for a person ending an unknown write.
fn suspension_target(tx: &Transaction<'_>, b: &machine_link::Session) -> Result<String> {
    let mut query = tx.prepare(
        "SELECT id,action FROM attempts JOIN link_targets ON id=attempt_id
         WHERE scope=? AND destination=? AND epoch=? AND worker=? AND reviewed=0
         AND (outcome IS NULL OR outcome=?) ORDER BY number DESC",
    )?;
    let unknown = a::Outcome::Unknown(a::Unknown {
        tag: a::UnknownTag::Unknown,
    });
    let mut rows = query.query((
        &b.account,
        &b.launch.session_id,
        b.epoch,
        &b.worker,
        serde_json::to_vec(&unknown)?,
    ))?;
    while let Some(row) = rows.next()? {
        if matches!(
            serde_json::from_slice::<Action>(&row.get::<_, Vec<u8>>(1)?)?,
            Action::Prompt(_)
        ) {
            return Ok(row.get(0)?);
        }
    }
    machine::start_id(tx, b)?.context("missing launch")
}

impl Joined {
    pub(super) fn end_worker(&self, owner: &Principal, q: &EndWorker) -> Result<Response> {
        ensure!(matches!(owner, Principal::Person(_)), "person required");
        ensure!(
            self.recovered.is_none(),
            "not accepted: worker end unavailable"
        );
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
        self.enqueue_end(s, command(&q.operation), serde_json::to_string(q)?, |tx| {
            let v = target(tx, &self.scope, s, &q.attempt_id, active)?;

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
            Ok((v, q.attempt_id.clone()))
        })?;
        Ok(receipt)
    }

    // Use the same single-use control as a manual end. A launch without
    // a worker identity waits for its snapshot. Never retarget an old end.
    pub(super) fn end_account_workers(&self) -> Result<()> {
        let workers = self.db.read_with(|tx| {
            let mut query = tx.prepare(
                "SELECT r.session, r.epoch, body FROM link_views JOIN service_runs r USING(session)
                WHERE r.exited=0 AND NOT EXISTS (SELECT 1 FROM service_ends e
                WHERE e.session=r.session AND e.epoch=r.epoch)",
            )?;
            Ok(query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, u64>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (session, epoch, body) in workers {
            // Retry a failed worker on the next sweep. Its siblings can stop now.
            if self.end_suspended_worker(&session, epoch, &body).is_err() {
                eprintln!("Suspended worker end pending for {session}");
            }
        }
        Ok(())
    }

    fn end_suspended_worker(&self, s: &str, epoch: u64, body: &[u8]) -> Result<()> {
        let v: View = serde_json::from_slice(body)?;
        let b = &v.binding;
        ensure!(b.launch.session_id == s && b.epoch == epoch, "wrong worker");
        if b.account != self.scope || v.exited || b.worker.is_none() {
            return Ok(());
        }
        let input =
            json!({"session":s,"epoch":b.epoch,"worker":b.worker,"reason":"account suspension"});
        self.enqueue_end(s, format!("account:{}", b.epoch), input.to_string(), |tx| {
            let current = machine::view(tx, s)?.context("missing worker")?;
            ensure!(current.binding == *b && !current.exited, "worker changed");
            let target = suspension_target(tx, b)?;
            Ok((current, target))
        })
    }

    fn enqueue_end(
        &self,
        s: &str,
        input_id: String,
        input: String,
        select: impl FnOnce(&Transaction<'_>) -> Result<(View, String)>,
    ) -> Result<()> {
        let actor = format!("end:{s}");
        let rev = self
            .db
            .read(&actor, None)?
            .map_or(0, |t| t.expected_rev + 1);
        let id = format!("end:{s}:{}", rev + 1);

        let turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
            "input_id":input_id,"proposal":{"state":"{}","log":[],"messages":[],"timers":[],
            "answer":{"tag":"accepted"},"effects":[{"effect_id":id,"kind":"end_worker","class":"never_repeat","payload":input}]}}),
        )?;
        let result = self.db.clone().command_with(
            turn,
            &a::Input::Message(a::Message {
                tag: a::MessageTag::Message,
                payload: input,
            }),
            |tx| {
                let (v, target) = select(tx)?;
                let worker = v.binding.worker.as_ref().context("no matching worker")?;
                // Repoint only after the prior control has a durable attempt.
                // Its receipt remains available under the original operation.
                ensure!(tx.execute(
                    "INSERT INTO service_ends(session,epoch,worker,target,effect) VALUES(?,?,?,?,?)
                     ON CONFLICT(session,epoch) DO UPDATE SET effect=excluded.effect
                     WHERE worker=excluded.worker AND target=excluded.target AND ?
                     AND EXISTS(SELECT 1 FROM attempts WHERE attempt_id=service_ends.effect)",
                    (s, v.binding.epoch, worker, target, &id, input_id.starts_with("command:") && !v.exited),
                )?==1, "worker not resolved");
                exited(tx, &v)
            },
        )?;
        ensure!(result == a::Commit::Committed, "concurrent change");
        self.wake_dispatch();
        Ok(())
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
