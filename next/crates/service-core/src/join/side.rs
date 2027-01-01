//! One live, private exchange. Its actor is never selected by the session
//! dispatcher. Only the request which committed it can attempt the send.
use super::*;
use account_authority::{By, Report, Reported};
use machine_link::{Action, Request as Delivery};
use machine_wire::SideEvent;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS side_questions(
        session TEXT,operation TEXT,scope TEXT,epoch INTEGER,worker TEXT,effect TEXT UNIQUE,
        question TEXT,created INTEGER,state TEXT,answer TEXT,PRIMARY KEY(session,operation)) STRICT;
        CREATE UNIQUE INDEX IF NOT EXISTS side_live ON side_questions(session) WHERE state IN ('waiting','pending');
        UPDATE side_questions SET state='refused' WHERE state='waiting';")?;
    offline(tx, None, None)
}
pub(super) fn offline(
    tx: &Transaction<'_>,
    scope: Option<&str>,
    session: Option<&str>,
) -> Result<()> {
    let mut q = tx.prepare(
        "SELECT effect FROM side_questions WHERE state='pending' AND (?1 IS NULL OR scope=?1) AND (?2 IS NULL OR session=?2)",
    )?;
    let effects = q
        .query_map([scope, session], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in effects {
        finish(tx, &id, "unknown", None, Reported::Unclear)?;
    }
    Ok(())
}
pub(super) fn claim(tx: &Transaction<'_>, req: &Delivery) -> Result<()> {
    if let Action::Aside {
        worker, question, ..
    } = &req.action
    {
        let a = &req.attempt;
        ensure!(
            !manage::resting(tx, &a.session)?
                && tx.execute(
                    "UPDATE side_questions SET state='pending'
                     WHERE effect=?1 AND session=?2 AND worker=?3 AND question=?4 AND epoch=?5
                     AND state='waiting' AND NOT EXISTS(SELECT 1 FROM service_ends
                         WHERE session=?2 AND epoch=?5 AND worker=?3
                         AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect))",
                    (&a.attempt_id, &a.session, worker, question, a.epoch)
                )? == 1,
            machine::Changed("question no longer available")
        );
    }
    Ok(())
}
pub(super) fn refused(tx: &Transaction<'_>, id: &str) -> Result<()> {
    if id.starts_with("aside:") {
        tx.execute("UPDATE side_questions SET state='refused' WHERE effect=? AND state IN ('waiting','pending')",[id])?;
    }
    Ok(())
}
fn finish(
    tx: &Transaction<'_>,
    id: &str,
    state: &str,
    text: Option<&str>,
    what: Reported,
) -> Result<()> {
    let row=tx.query_row("SELECT q.session,q.scope,a.number FROM side_questions q JOIN attempts a ON a.attempt_id=q.effect WHERE effect=? AND state='pending'",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    if let Some((session, scope, number)) = row {
        tx.execute(
            "UPDATE side_questions SET state=?,answer=? WHERE effect=?",
            (state, text, id),
        )?;
        machine::queue(
            tx,
            Some((
                scope,
                Report {
                    session,
                    id: id.into(),
                    number,
                    what,
                },
            )),
        )?;
    }
    Ok(())
}
impl Joined {
    pub(crate) fn side_result(
        db: &Journal,
        s: &str,
        worker: &str,
        id: &str,
        event: &SideEvent,
    ) -> Result<()> {
        db.write_with(|tx|{
            if !tx.query_row("SELECT EXISTS(SELECT 1 FROM side_questions WHERE session=? AND worker=? AND effect=?)",(s,worker,id),|r|r.get::<_,bool>(0))?{return Ok(())}
            match event {
                SideEvent::Completed{answer,..} if answer.chars().count()<=262144=>finish(tx,id,"answered",Some(answer),Reported::Ended),
                SideEvent::Error{..}|SideEvent::Cancelled=>finish(tx,id,"refused",None,Reported::Failed),
                _=>finish(tx,id,"unknown",None,Reported::Unclear),
            }
        })
    }
    pub(crate) fn side_lane(&self, s: &str) -> Result<Self> {
        let reg = self.registration(s)?;
        ensure!(
            self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Codex)
                && reg.provider == "codex",
            "Codex required"
        );
        Ok(self.reader(&reg))
    }
    pub(super) fn check_side(&self, s: &str) -> Result<()> {
        let reg = self
            .find_registration(s)?
            .context(machine::Changed("worker unavailable"))?;
        self.check_provider(&reg)
            .context(machine::Changed("worker unavailable"))?;
        ensure!(
            !reg.owner.automated()
                && !self.db.needs_review()
                && matches!((self.gate)(s), StartGate::Open)
                && self.login_block(s, &reg)?.is_none()
                && !self.blocked(s)?
                && self.pending_end(s)?.is_none(),
            machine::Changed("worker unavailable")
        );
        Ok(())
    }
    pub(crate) fn reservation_for(&self, req: &Delivery) -> Result<Option<Reservation>> {
        if let Action::Aside { history, .. } = &req.action {
            return self
                .side_ticket(
                    &req.attempt.session,
                    &req.attempt.attempt_id,
                    history.clone(),
                )
                .map(Some);
        }
        self.reserve(&req.attempt.session)
    }
    fn side_ticket(
        &self,
        s: &str,
        id: &str,
        history: Vec<machine_wire::SideExchange>,
    ) -> Result<Reservation> {
        self.check_side(s)?;
        self.db.read_with(|tx|{
            let (epoch,worker,question,item)=tx.query_row("SELECT epoch,worker,question,operation FROM side_questions WHERE session=? AND scope=? AND effect=? AND state='waiting'",(s,&self.scope,id),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get::<_,String>(3)?))).optional()?.context(machine::Changed("question no longer available"))?;
            let number=self.db.next_number(tx,&self.scope)?;
            Ok(Reservation{first_byte:None,actor:format!("aside:{s}"),item:command(&item),target:None,by:By::Person,scope:self.scope.clone(),db:self.db.clone(),
                request:Delivery{attempt:a::Attempt{session:s.into(),epoch,attempt_id:id.into(),number},action:Action::Aside{worker,question,history}}})
        })
    }
    pub(crate) async fn ask_side(
        &self,
        q: &SideAsk,
        link: &machine_link::Link<impl machine_link::Ledger>,
    ) -> Result<()> {
        let s = &q.session;
        self.db.read_with(|tx| shelved::open(tx, s))?;
        self.check_side(s)?;
        ensure!(
            !q.question.trim().is_empty()
                && q.question.len() <= 65536
                && q.history.as_ref().is_none_or(|h| h.len() <= 64
                    && h.iter()
                        .map(|e| e.question.len() + e.answer.len())
                        .sum::<usize>()
                        <= 1024 * 1024),
            "invalid question"
        );
        let now = (self.now)();
        let actor = format!("aside:{s}");
        let rev = self
            .db
            .read(&actor, None)?
            .map_or(0, |t| t.expected_rev + 1);
        let effect = format!("{actor}:{}", rev + 1);
        // The order and effect keep the old receipt shape. History belongs
        // to this one send and never goes into a queued or retried action.
        let mut row = q.clone();
        let history = row
            .history
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|e| machine_wire::SideExchange {
                question: e.question,
                answer: e.answer,
            })
            .collect();
        let mut input = serde_json::to_string(&row)?;
        if input.chars().count() > 65536 {
            // The full original question remains in side_questions. The actor
            // never executes this payload. Keep its correlation key in budget.
            use sha2::{Digest, Sha256};
            row.question = format!("sha256:{:x}", Sha256::digest(row.question.as_bytes()));
            input = serde_json::to_string(&row)?;
        }
        let turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,"input_id":command(&q.operation),
            "proposal":{"state":"{}","log":[],"messages":[],"timers":[],"answer":{"tag":"accepted"},"effects":[{"effect_id":effect,"kind":"aside","class":"never_repeat","payload":input}]}}),
        )?;
        let outcome=self.db.clone().command_with(turn,&a::Input::Message(a::Message{tag:a::MessageTag::Message,payload:input}),|tx|{
            shelved::open(tx,s)?;
            let v=machine::view(tx,s)?.context("no worker")?;
            ensure!(v.binding.worker.as_ref()==Some(&q.worker)&&!manage::resting(tx,s)?,"worker changed");
            ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM side_questions WHERE session=? AND (created>? OR (worker=? AND state='unknown')))",(s,now.saturating_sub(10000),&q.worker),|r|r.get::<_,bool>(0))?,"wait before asking again");
            tx.execute("INSERT INTO side_questions VALUES(?,?,?,?,?,?,?,?,'waiting',NULL)",rusqlite::params![s,q.operation,self.scope,v.binding.epoch,q.worker,effect,q.question,now])?;
            Ok(())
        })?;
        ensure!(outcome == a::Commit::Committed, "operation already exists");
        if let Ok(ticket) = self.side_ticket(s, &effect, history) {
            let _ = ticket.send(link).await;
        }
        self.db.write_with(|tx| {
            tx.execute(
                "UPDATE side_questions SET state='refused' WHERE effect=? AND state='waiting'",
                [effect],
            )?;
            Ok(())
        })
    }
    pub(crate) fn side_effect(
        &self,
        s: &str,
        op: &str,
        worker: &str,
        pending: bool,
    ) -> Result<Option<String>> {
        self.db.read_with(|tx|Ok(tx.query_row("SELECT effect FROM side_questions WHERE session=? AND operation=? AND worker=? AND scope=? AND (NOT ? OR state='pending')",(s,op,worker,&self.scope,pending),|r|r.get(0)).optional()?))
    }
    pub(crate) fn side_read(&self, q: &SideRead, worker: Option<String>) -> Result<SideReply> {
        self.db.read_with(|tx|{
            let row=tx.query_row("SELECT operation,question,state,answer,created FROM side_questions WHERE session=? AND (?2 IS NULL OR operation=?2) ORDER BY rowid DESC LIMIT 1",(&q.session,&q.operation),|r|Ok((r.get(0)?,r.get(1)?,r.get::<_,String>(2)?,r.get(3)?,r.get::<_,u64>(4)?))).optional()?;
            let Some((operation,question,status,answer,created))=row else {
                ensure!(q.operation.is_none(),"missing operation");
                return Ok(SideReply{status:None,partial:None,streaming:None,cancel:None,multi_turn:None,cancelled:None,synthetic:None,state:SideState::Ready,worker,operation:None,question:None,answer:None})
            };
            let state=match status.as_str(){
                "answered"=>SideState::Answered,"refused"=>SideState::Refused,
                "waiting"|"pending" if (self.now)().saturating_sub(created)<120000=>SideState::Pending,
                _=>SideState::Unclear,
            };
            Ok(SideReply{status:None,partial:None,streaming:None,cancel:None,multi_turn:None,cancelled:None,synthetic:None,state,worker,operation:Some(operation),question:Some(question),answer})
        })
    }
}
