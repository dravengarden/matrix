//! First rest owes one fixed notice. The parent command consumes that debt
//! in its own intake transaction, including when the response is lost.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

/// The asks among the receipts of their caller, who is in the place of a child.
macro_rules! asks {
    () => {
        "SELECT json_extract(receipt,'$.call') call,caller,caller child,
           json_extract(receipt,'$.notice') notice,
           json_extract(receipt,'$.notice_text') notice_text,created_ms"
    };
}
macro_rules! of_asks {
    () => {
        " FROM agent_operations WHERE operation GLOB 'ask/*'"
    };
}
/// Whose rows can owe a session a notice, with the same columns.
const OWERS: [&str; 3] = [
    "agent_calls",
    "agent_watches",
    concat!("(", asks!(), ",rowid", of_asks!(), ")"),
];
/// Their rows as one table.
pub(super) const OWING: &str = concat!(
    "(SELECT call,caller,child,notice,notice_text,created_ms FROM agent_calls
 UNION ALL SELECT call,caller,child,notice,notice_text,created_ms FROM agent_watches
 UNION ALL ",
    asks!(),
    of_asks!(),
    ")"
);

/// Moves the debt of one notice on. An ID is in one of the tables only.
fn mark(tx: &Transaction<'_>, id: &str, parent: &str, from: &str, to: &str) -> Result<bool> {
    for update in [
        "UPDATE agent_calls SET notice=? WHERE call=? AND caller=? AND notice=?",
        "UPDATE agent_watches SET notice=? WHERE call=? AND caller=? AND notice=?",
        "UPDATE agent_operations SET receipt=json_set(receipt,'$.notice',?) WHERE operation='ask/'||?
         AND caller=? AND json_extract(receipt,'$.notice')=?",
    ] {
        if tx.execute(update, (to, id, parent, from))? == 1
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn rest(tx: &Transaction<'_>, id: &str, state: &str, now: u64) -> Result<()> {
    let cause = calls::unstarted(tx, id)?.filter(|_| state == "stopped");
    // The result of an earlier call is as good as its own.
    let reused = cause.is_some() && calls::rounds::reused_whole(tx, id)?;
    let cause = cause.filter(|_| !reused);
    let state = match cause {
        Some(_) => "failed",
        None if reused => "finished",
        None => state,
    };
    let result = match (state, cause) {
        (_, Some(why)) => {
            let said = if why.code == calls::NO_COPY.code {
                calls::copy_reason(tx, id)?.map(|said| format!(" ({said})"))
            } else {
                None
            };
            format!(
                "failed, error {}: {}{} and its prompt was not sent",
                why.code,
                why.text,
                said.unwrap_or_default()
            )
        }
        ("unclear", _) => "unclear, a person must look".into(),
        ("needs_person", _) => "a person must look".into(),
        (other, _) => other.into(),
    };
    // The title the caller gave it, as in the old notice. Never words of its task.
    let title: String = tx
        .query_row(
            "SELECT title FROM agent_calls c JOIN service_creation_titles t ON t.session=c.child
             JOIN service_activity a ON a.session=c.child WHERE call=? AND title<>''",
            [id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map_or_else(String::new, |t| {
            format!(" ({})", t.replace(['\n', '\r'], " "))
        });
    let hint = match cause {
        Some(_) => calls::rounds::refusal(tx, id)?
            .and_then(|(_, code)| calls::rounds::input_hint(&code))
            .map_or_else(String::new, |hint| {
                format!(" No agent ran: {hint}, then start a new call.")
            }),
        None => String::new(),
    };
    let notice = |key: &str| {
        format!(
            "Call {id}{title} ended: {result}. Read it with matrix_execute, action calls.result and arguments {{\"{key}\":\"{id}\"}}.{hint}"
        )
    };
    // The native result reader is also responsible for delivery of an image.
    let changed = tx.execute(
        "UPDATE agent_calls SET state=?,ended_ms=?,
        notice_text=CASE WHEN input_digest GLOB 'notify:image_*:*' THEN ? ELSE ? END,
        notice=CASE WHEN input_digest LIKE 'silent:%' THEN 'dropped' ELSE 'owed' END
        WHERE call=? AND state='open'",
        (state, now, notice("call_id"), notice("call"), id),
    )?;
    let ends = matches!(state, "finished" | "failed" | "stopped");
    // The call owes one notice. While nothing of it was handed over, it tells
    // the end. Afterwards its operation has the earlier words and keeps them.
    let later = changed == 0
        && ends
        && tx.execute(
            "UPDATE agent_calls SET state=?1,notice_text=CASE
             WHEN notice<>'owed' OR EXISTS(SELECT 1 FROM service_ops
                WHERE session=caller AND id='command:notice:'||call) THEN notice_text
             WHEN input_digest GLOB 'notify:image_*:*' THEN ?2 ELSE ?3 END
             WHERE call=?4 AND state IN ('unclear','needs_person')",
            (state, notice("call_id"), notice("call"), id),
        )? == 1;
    // Its result is stored, so the worker of the child gives its place back at
    // once. The dispatcher ends it once it is idle, also one whose start left
    // while the prompt was taken back. A newer prompt takes this back, and after one that came before the end the usual idle time counts.
    if changed == 1 {
        tx.execute(
            "DELETE FROM service_retired WHERE effect=?",
            [Clock::row(id)],
        )?;
    }
    if later || (changed == 1 && ends) {
        // The stop of this call is a newer command of the child too.
        let stop = tx
            .query_row(
                "SELECT caller,cancel_operation FROM agent_calls WHERE call=? AND cancel_operation IS NOT NULL",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .map(|(caller, op)| calls::call_id(&caller, &op))
            .transpose()?;
        tx.execute(
            "INSERT OR REPLACE INTO service_rest
             SELECT session,epoch FROM service_runs JOIN agent_calls ON child=session
             WHERE call=?1 AND exited=0 AND NOT EXISTS(
                SELECT 1 FROM service_ops o JOIN service_ops own
                ON own.session=child AND own.id='command:'||prompt
                WHERE o.session=child AND o.rowid>own.rowid AND o.id GLOB 'command:*'
                AND o.id IS NOT 'command:'||?2)",
            (id, stop),
        )?;
    }
    Ok(())
}

/// In a copy of a lost service. Nobody is told by itself: the caller can have
/// had the notice, and the call can have ended. Its result can still be read.
pub(super) fn park(tx: &Transaction<'_>, now: u64) -> Result<()> {
    let open = tx
        .prepare("SELECT call FROM agent_calls WHERE state='open'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    for id in open {
        rest(tx, &id, "unclear", now)?;
    }
    // A queued one is in the queue of its caller and waits there.
    tx.execute(
        "UPDATE agent_calls SET notice='dropped' WHERE notice='owed'",
        [],
    )?;
    Ok(())
}

pub(super) fn ended(
    tx: &Transaction<'_>,
    session: &str,
    attempt: &str,
    event: &events::Position,
    now: u64,
) -> Result<()> {
    let id: Option<String> = tx
        .query_row(
            "SELECT call FROM service_ops o JOIN agent_calls c
        ON c.child=o.session AND o.id='command:'||c.prompt WHERE o.session=? AND o.attempt=?",
            (session, attempt),
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else { return Ok(()) };
    let raw: Value = serde_json::from_str(event.event.raw())?;
    let state = if event.payload["tag"] == "exit" {
        "failed"
    } else {
        match raw["frame"]["event"]["stop_reason"].as_str() {
            Some(reason) => events::Ending::of(reason).call(),
            None => "unclear",
        }
    };
    rest(tx, &id, state, now)
}

pub(super) fn outcome(
    tx: &Transaction<'_>,
    attempt: &a::Attempt,
    outcome: &a::Outcome,
    now: u64,
) -> Result<()> {
    let state = match outcome {
        a::Outcome::Unknown(_) => return Ok(()),
        a::Outcome::NotWritten(_) => "failed",
        a::Outcome::Written(_) => return Ok(()),
    };
    let id:Option<String>=tx.query_row("SELECT c.call FROM agent_calls c JOIN service_ops o
        ON o.session=c.child AND o.id='command:'||c.prompt
        WHERE c.child=?1 AND (o.attempt=?2 OR (o.attempt IS NULL AND c.state IN ('open','needs_person') AND EXISTS(
            SELECT 1 FROM effects e JOIN log l ON e.receipt=l.receipt JOIN service_runs r ON r.revision=l.revision
            WHERE e.effect_id=?2 AND l.actor='session:'||?1 AND r.session=?1)))",
        (&attempt.session,&attempt.attempt_id),|r|r.get(0)).optional()?;
    if let Some(id) = id {
        rest(tx, &id, state, now)?;
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct Notice {
    id: String,
    child: String,
    text: String,
    fence: calls::Fence,
}
impl Notice {
    pub(super) fn save(&self, tx: &Transaction<'_>, parent: &str) -> Result<()> {
        ensure!(
            self.fence.holds(tx)? && available(tx, parent)?,
            "notice held"
        );
        ensure!(
            tx.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {OWING} WHERE call=? AND child=? AND notice_text=?)"),
                (&self.id, &self.child, &self.text),
                |r| r.get::<_, bool>(0),
            )? && mark(tx, &self.id, parent, "owed", "queued")?,
            "notice changed"
        );
        Ok(())
    }
}

/// As in the old system: a call that cannot start fails instead of waiting for
/// ever. What `Launches` names does not count.
const LAUNCH_LIMIT_MS: u64 = 10 * 60_000;

/// What the ten minutes of a call count from, over every restart. `Waits`: it
/// waits for something that has its own end, a hold of the account, the crash
/// brake, a place or the next permitted start. Otherwise the last of its
/// creation and the stored end of such a wait.
///
/// It is kept among the retired effects, so that the release before reads the
/// ledger as ever. A call has one row at most, written when this changes and
/// gone with its end.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Clock {
    Waits,
    Since(u64),
}
impl Clock {
    fn row(call: &str) -> String {
        format!("launch:{call}")
    }
    fn read(tx: &Transaction<'_>, call: &str) -> Result<Option<Self>> {
        let text: Option<String> = tx
            .query_row(
                "SELECT reason FROM service_retired WHERE effect=?",
                [Self::row(call)],
                |r| r.get(0),
            )
            .optional()?;
        text.map(|text| {
            Ok(match text.as_str() {
                "waits" => Self::Waits,
                ms => Self::Since(ms.parse()?),
            })
        })
        .transpose()
    }
    fn save(self, tx: &Transaction<'_>, call: &str, child: &str) -> Result<()> {
        let text = match self {
            Self::Waits => "waits".into(),
            Self::Since(ms) => ms.to_string(),
        };
        tx.execute(
            "INSERT INTO service_retired VALUES(?,?,'launch',?,0)
             ON CONFLICT(effect) DO UPDATE SET reason=excluded.reason",
            (Self::row(call), child, text),
        )?;
        Ok(())
    }
    /// `began`: when this service first looked. A call from before it without
    /// a row is of an older release, and nobody knows what it waited for.
    fn next(stored: Option<Self>, created: u64, free: bool, began: u64, now: u64) -> Self {
        match stored {
            _ if free => Self::Waits,
            // The wait ended since the last look, or while no service ran.
            Some(Self::Waits) => Self::Since(now),
            Some(since) => since,
            None if created < began => Self::Since(now),
            None => Self::Since(0),
        }
    }
    fn late(self, created: u64, now: u64) -> bool {
        matches!(self, Self::Since(ms) if now.saturating_sub(ms.max(created)) > LAUNCH_LIMIT_MS)
    }
}

/// A write that surely did not happen is tried again after 5 s, then after
/// twice as long each time, at most after 5 min.
const FIRST_PAUSE_MS: u64 = 5_000;
const LONGEST_PAUSE_MS: u64 = 300_000;
const UNSENT: &str = "It could not be sent and is tried again by itself.";
/// The Pack releases a caller by this proof without a person.
const DEFERRED: &str = "notice-deferred";

fn pause(tries: u32) -> u64 {
    FIRST_PAUSE_MS
        .saturating_mul(1 << tries.saturating_sub(1).min(16))
        .min(LONGEST_PAUSE_MS)
}

/// Remembers one more try that did not happen, with its time.
fn unsent(tx: &Transaction<'_>, parent: &str, op: &str, attempt: &str, now: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO service_retired VALUES(?,?,?,?,0)
         ON CONFLICT(effect) DO UPDATE SET reason=excluded.reason,pending=0",
        (attempt, parent, op, DEFERRED),
    )?;
    tx.execute(
        "INSERT INTO agent_call_wait VALUES(?,?)
         ON CONFLICT(attempt) DO UPDATE SET since_ms=excluded.since_ms",
        (attempt, now),
    )?;
    Ok(())
}

/// Attempt numbers are durable within the caller's account. Wall time need
/// not increase between attempts, including refusals from an older service.
struct Refusal {
    attempt: String,
    tries: u32,
    since: u64,
}

fn last_refusal(tx: &Transaction<'_>, parent: &str, call: &str) -> Result<Option<Refusal>> {
    Ok(tx.query_row(
        "SELECT attempt,count(*) OVER (),since_ms FROM service_retired
         JOIN agent_call_wait ON attempt=effect JOIN attempts ON attempt_id=effect
         WHERE session=? AND service_retired.item='command:notice:'||? ORDER BY number DESC LIMIT 1",
        (parent, call),
        |r| Ok(Refusal { attempt: r.get(0)?, tries: r.get(1)?, since: r.get(2)? }),
    ).optional()?)
}

impl Refusal {
    fn resting(&self, now: u64, reset: impl FnOnce() -> Result<()>) -> Result<bool> {
        if now < self.since {
            reset()?;
            return Ok(true);
        }
        Ok(now - self.since < pause(self.tries))
    }

    fn reset(&self, tx: &Transaction<'_>, now: u64) -> Result<()> {
        tx.execute(
            "UPDATE agent_call_wait SET since_ms=? WHERE attempt=? AND since_ms=?",
            (now, &self.attempt, self.since),
        )?;
        Ok(())
    }
}

impl Joined {
    fn notice_resting(&self, parent: &str, call: &str) -> Result<bool> {
        let Some(last) = self.db.read_with(|tx| last_refusal(tx, parent, call))? else {
            return Ok(false);
        };
        // Sample after the read, not at sweep start. Only a rollback needs
        // a write. A racing sweep cannot reset a newer refusal.
        let now = (self.now)();
        last.resting(now, || self.db.write_with(|tx| last.reset(tx, now)))
    }
}

/// The start of the present epoch surely did not reach the Machine.
pub(super) fn refused_start(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    let first: Option<Option<Vec<u8>>> = tx
        .query_row(
            "SELECT outcome FROM attempts JOIN service_runs r ON r.session=destination AND r.epoch=attempts.epoch
             WHERE destination=? AND r.worker IS NULL AND r.exited=0 ORDER BY number LIMIT 1",
            [session],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match first.flatten() {
        Some(raw) => matches!(a::decode::<a::Outcome>(&raw)?, a::Outcome::NotWritten(_)),
        None => false,
    })
}

#[cfg(test)]
#[test]
fn pauses_grow_from_five_seconds_to_five_minutes() {
    let all: Vec<_> = (1..=9).map(|n| pause(n) / 1000).collect();
    assert_eq!(all, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
    assert_eq!(pause(u32::MAX), LONGEST_PAUSE_MS);
}

fn available(tx: &Transaction<'_>, parent: &str) -> Result<bool> {
    if manage::resting(tx, parent)? || pausing::mark(tx, parent)?.is_some() {
        return Ok(false);
    }
    if tx.query_row("SELECT EXISTS(SELECT 1 FROM service_runs r WHERE r.session=? AND
        (r.exited=1 OR EXISTS(SELECT 1 FROM service_ends e WHERE e.session=r.session AND e.epoch=r.epoch)))",[parent],|r|r.get::<_,bool>(0))?{
        return Joined::confirmed_idle(tx,parent)
    }
    Ok(machine::view(tx, parent)?.is_none_or(|v| {
        !v.held
            && !v.unreachable
            && !v.uncertain_effect
            && !v.worker_fault
            && !v.crashed
            && !v.exited
    }))
}

/// What a notice is about, of a call or of a watched message. It is read from
/// the stored operation, which stays when the call or the other session goes.
pub(super) fn origin(tx: &Transaction<'_>, parent: &str, op: &str) -> Result<Option<CallOrigin>> {
    // No call was started for the answer to an ask.
    let Some(id) = op
        .strip_prefix("notice:")
        .filter(|id| !id.starts_with("apr-"))
    else {
        return Ok(None);
    };
    let by: Option<Vec<u8>> = tx
        .query_row(
            "SELECT principal FROM service_ops WHERE session=? AND id=?",
            (parent, command(op)),
            |r| r.get(0),
        )
        .optional()?;
    Ok(
        match by.as_deref().map(serde_json::from_slice).transpose()? {
            Some(Principal::Agent(child)) => Some(CallOrigin {
                call: id.into(),
                child,
            }),
            _ => None,
        },
    )
}

impl Joined {
    /// The outcome to store if this surely unsent write was the notice of a
    /// call. The caller goes on without it, and the call owes it again.
    /// Nothing changes for whoever only a person may prompt.
    pub(super) fn owed_again(
        &self,
        at: &a::Attempt,
        outcome: &a::Outcome,
    ) -> Result<Option<a::Outcome>> {
        let a::Outcome::NotWritten(proof) = outcome else {
            return Ok(None);
        };
        if proof.proof == "held_as_draft" {
            return Ok(None);
        }
        let deferred = a::Outcome::NotWritten(a::NotWritten {
            tag: a::NotWrittenTag::NotWritten,
            proof: DEFERRED.into(),
        });
        // The same proof may come twice.
        if self
            .db
            .attempt(&at.attempt_id)?
            .is_some_and(|(_, _, prior)| prior.as_ref() == Some(&deferred))
        {
            return Ok(Some(deferred));
        }
        let notice = self.db.read_with(|tx| {
            Ok(tx.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {OWING} c JOIN service_ops o
                 ON o.session=c.caller AND o.id='command:notice:'||c.call
                 WHERE c.caller=? AND c.notice='queued' AND o.attempt=?)"
                ),
                (&at.session, &at.attempt_id),
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        if !notice {
            return Ok(None);
        }
        let reg = self.registration(&at.session)?;
        Ok((!self.person_only(&reg.provider, Some(&reg.digest))).then_some(deferred))
    }

    /// In the transaction that stores the outcome of `owed_again`.
    pub(super) fn owe_again(tx: &Transaction<'_>, at: &a::Attempt, now: u64) -> Result<()> {
        let op: Option<String> = tx
            .query_row(
                &format!("UPDATE service_ops SET attempt=NULL WHERE session=?1 AND attempt=?2
                 AND id IN (SELECT 'command:notice:'||call FROM {OWING} WHERE caller=?1 AND notice='queued')
                 RETURNING id"),
                (&at.session, &at.attempt_id),
                |r| r.get(0),
            )
            .optional()?;
        let Some(op) = op else { return Ok(()) };
        let id = op.strip_prefix("command:notice:").context("not a notice")?;
        ensure!(mark(tx, id, &at.session, "queued", "owed")?, CHANGED);
        unsent(tx, &at.session, &op, &at.attempt_id, now)
    }

    /// The start for a waiting notice surely did not happen. The notice stays
    /// in the queue, and `wake_refused` starts its caller again.
    pub(super) fn start_unsent(tx: &Transaction<'_>, at: &a::Attempt, now: u64) -> Result<()> {
        let op: Option<String> = tx
            .query_row(
                &format!(
                    "SELECT o.id FROM {OWING} c JOIN service_ops o
                 ON o.session=c.caller AND o.id='command:notice:'||c.call
                 WHERE c.caller=? AND c.notice='queued' AND o.attempt IS NULL"
                ),
                [&at.session],
                |r| r.get(0),
            )
            .optional()?;
        op.map_or(Ok(()), |op| {
            unsent(tx, &at.session, &op, &at.attempt_id, now)
        })
    }

    /// A caller whose start surely did not happen while its notice waits.
    async fn wake_refused(&self, parent: &str, call: &str) -> Result<()> {
        let mut reg = self.registration(parent)?;
        self.check_provider(&reg)?;
        if !reg.owner.signed_in()
            || !self.host_idle(&reg)
            || self.dedicated_relay()
            || !matches!((self.gate)(parent), StartGate::Open)
            || self.blocked(parent)?
            || self.login_block(parent, &reg)?.is_some()
            || self.workspace_reason(parent, &reg)?.is_some()
            || !self.db.read_with(|tx| {
                Ok(refused_start(tx, parent)? && pausing::mark(tx, parent)?.is_none())
            })?
        {
            return Ok(());
        }
        let (revision, mut state) = self.latest(parent)?;
        let c = &state["cursor"];
        let notice = json!(format!("notice:{call}"));
        if c["phase"] != "cold"
            || c["stopped"] == true
            || c["stop_id"].is_string()
            || !c["current"].is_null()
            || !c["queue"].as_array().is_some_and(|q| q.contains(&notice))
        {
            return Ok(());
        }
        // A person gets one wake for their own first turn. After another
        // refusal the same queued text cannot sponsor more automatic starts.
        let head = self.notice_head(parent, &mut state)?;
        let person = self
            .command_sender(parent, &command(&head), None)?
            .signed_in()
            && self.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM log l JOIN service_runs r ON r.session=?
                 WHERE l.actor=? AND l.input_id=? AND l.revision>r.revision)",
                    (parent, key(parent), command(&head)),
                    |r| r.get(0),
                )?)
            })?;
        if !person {
            if self.notice_resting(parent, call)? {
                self.say_why(parent, UNSENT);
                return Ok(());
            }
            if !(self.notice_gate)(parent) {
                self.ask_place(parent);
                return Ok(());
            }
        }
        let epoch = state["cursor"]["epoch"].as_u64().context("missing epoch")?;
        let Some(start) = self.next_start(parent, &mut reg)? else {
            return Ok(());
        };
        if start["admission"]["held"] == true {
            return Ok(());
        }
        let body = json!({"tag":"idle_wake","epoch":epoch,"head":head,"start":start});
        let kind = if person { "/person" } else { "/notice" };
        self.run_wake(parent, reg, &body, epoch, revision - 1, kind)
            .await
    }

    fn say_why(&self, parent: &str, why: &'static str) {
        let mut rt = self.runtime.lock().unwrap();
        rt.notice_why.insert(parent.into(), why);
    }

    pub(super) fn is_notice(
        &self,
        parent: &str,
        id: &str,
        sender: &Principal,
        source: &Value,
        intake: Option<&Intake>,
    ) -> Result<bool> {
        let Some(call) = id.strip_prefix("command:notice:") else {
            return Ok(false);
        };
        let Principal::Agent(child) = sender else {
            return Ok(false);
        };
        let status = if intake.is_some_and(|i| i.notice.as_ref().is_some_and(|n| n.id == call)) {
            "owed"
        } else {
            "queued"
        };
        Ok(source["by"]=="agent" && self.db.read_with(|tx|Ok(tx.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {OWING} WHERE caller=? AND call=? AND child=? AND notice=? AND notice_text=?)"),
            (parent,call,child,status,source["text"].as_str().unwrap_or_default()),|r|r.get(0))?))?)
    }

    async fn queue_notice(&self, parent: &str, n: Notice) -> Result<()> {
        let mut reg = self.registration(parent)?;
        self.check_provider(&reg)?;
        ensure!(
            reg.owner.signed_in()
                && !self.person_only(&reg.provider, Some(&reg.digest))
                && !self.dedicated_relay()
                && matches!((self.gate)(parent), StartGate::Open)
                && !self.blocked(parent)?
                && self.db.read_with(|tx| available(tx, parent))?,
            "caller held"
        );
        if self.notice_resting(parent, &n.id)? {
            self.say_why(parent, UNSENT);
            bail!("caller held");
        }
        if !(self.notice_gate)(parent) {
            self.want_place(parent, &mut reg)?;
            bail!("caller held");
        }
        let req = Request::Prompt(Prompt {
            wrap: None,
            held: None,
            pause_mark: None,
            own_holds: None,
            content: None,
            tag: PromptTag::Prompt,
            operation: format!("notice:{}", n.id),
            session: parent.into(),
            text: n.text.clone(),
            after_stop: None,
            front: None,
            draft: None,
        });
        let by = Principal::Agent(n.child.clone());
        let _submission = self
            .entering(&by, &req)
            .map_err(|_| anyhow::anyhow!("busy"))?;
        self.accept_with(by, &req, None, Some(n), None).await?;
        Ok(())
    }

    /// A caller that sleeps, often to make room for its own child, needs a
    /// place again. The notice stays owed and asks anew in every sweep, so
    /// nothing is started, charged or lost before there is one.
    fn want_place(&self, parent: &str, reg: &mut Registration) -> Result<()> {
        if self.login_block(parent, reg)?.is_some()
            || self.workspace_reason(parent, reg)?.is_some()
            || !self.db.read_with(|tx| {
                Ok(Self::confirmed_idle(tx, parent)? && !clearing::waits(tx, parent)?)
            })?
        {
            return Ok(());
        }
        let state = self.latest(parent)?.1;
        let c = &state["cursor"];
        // Its own waiting prompts wake it, and the notice follows them.
        if state["normal_idle"] != true
            || !c["current"].is_null()
            || c["queue"] != json!([])
            || c["stop_id"].is_string()
            || self
                .restart_gate(parent, reg)?
                .is_none_or(|start| start["admission"]["held"] == true)
        {
            return Ok(());
        }
        self.ask_place(parent);
        Ok(())
    }

    fn ask_place(&self, parent: &str) {
        let waits = (self.notice_places)(parent);
        let why = match &waits {
            Ok(holders) if !holders.is_empty() => Some("It waits for a free place."),
            Err(account_authority::Reason::StartsPerHour) => Some(
                "It waits for room in the hourly starts, of which the last 5 are kept for people.",
            ),
            _ => None,
        };
        let mut rt = self.runtime.lock().unwrap();
        if let Some(why) = why {
            rt.notice_why.insert(parent.into(), why);
        }
        if rt.notice.is_empty() {
            rt.notice = waits.unwrap_or_default();
        }
    }

    fn await_answer(&self, call: &str, attempt: &a::Attempt, now: u64) -> Result<()> {
        let id = &attempt.attempt_id;
        let inspect = |tx: &Transaction<'_>| -> Result<(Option<u64>, bool)> {
            let since = tx
                .query_row(
                    "SELECT since_ms FROM agent_call_wait WHERE attempt=?",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            let gone = tx.query_row(
                "SELECT EXISTS(
                SELECT 1 FROM service_runs WHERE session=?1 AND epoch=?2 AND exited=1
                UNION ALL SELECT 1 FROM service_exits WHERE session=?1 AND epoch=?2)",
                (&attempt.session, attempt.epoch),
                |r| r.get(0),
            )?;
            Ok((since, gone))
        };
        let (since, gone) = self.db.read_with(inspect)?;
        if !gone && since.is_some_and(|t| now.saturating_sub(t) < 60_000) {
            return Ok(());
        }
        // Older claims have no timestamp. Give them a full window on first sight.
        let changed = self.db.write_with(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO agent_call_wait VALUES(?,?)",
                (id, now),
            )?;
            let (since, gone) = inspect(tx)?;
            if !gone && now.saturating_sub(since.context("missing attempt time")?) < 60_000 {
                return Ok(false);
            }
            let bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT outcome FROM attempts WHERE attempt_id=?1 AND
                NOT EXISTS(SELECT 1 FROM service_begin WHERE attempt=?1)",
                    [id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            if let Some(bytes) = bytes
                && matches!(a::decode::<a::Outcome>(&bytes)?, a::Outcome::Unknown(_))
            {
                rest(tx, call, "unclear", now)?;
                return Ok(true);
            }
            Ok(false)
        })?;
        if changed {
            self.changed(&attempt.session);
        }
        Ok(())
    }

    fn resting(
        &self,
        call: &str,
        child: &str,
        prompt: &str,
        now: u64,
    ) -> Result<Option<&'static str>> {
        let status = self.prompt_status(child, &command(prompt))?;
        if let ledger::Status::Recorded(ref attempt, a::Outcome::Unknown(_)) = status {
            self.await_answer(call, attempt, now)?;
            return Ok(None);
        }
        if matches!(status, ledger::Status::Possible(_)) {
            return Ok(None);
        }
        if matches!(&status, ledger::Status::Recorded(_, a::Outcome::NotWritten(n)) if n.proof == calls::TAKEN_BACK)
        {
            return Ok(Some("stopped"));
        }
        // Nothing of it can be sent any more, whatever its start does.
        if self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_dropped WHERE session=? AND id=?)",
                (child, command(prompt)),
                |r| r.get(0),
            )?)
        })? {
            return Ok(Some("stopped"));
        }
        if self.interrupted(child, prompt)? {
            return Ok(Some("needs_person"));
        }
        let reg = self.registration(child)?;
        let summary = self.summary(child, &reg)?;
        if let Start::Unknown(ref u) = summary.start {
            if let Some((_, attempt, _)) = self.db.attempt(&u.attempt_id)? {
                self.await_answer(call, &attempt, now)?;
            }
            return Ok(None);
        }
        if let Start::Starting(ref u) = summary.start {
            if let Some((_, attempt, Some(a::Outcome::Unknown(_)))) =
                self.db.attempt(&u.attempt_id)?
            {
                self.await_answer(call, &attempt, now)?;
            }
            return Ok(None);
        }
        if matches!(
            status,
            ledger::Status::Recorded(_, a::Outcome::NotWritten(_))
        ) || matches!(summary.start, Start::Refused(_))
        {
            return Ok(Some("failed"));
        }
        if matches!((self.gate)(child), StartGate::AccountHold) {
            let manual = self.account_holds()?.is_none_or(|holds| {
                holds
                    .iter()
                    .any(|h| h.lift != account_authority::Lift::Time)
            });
            if manual {
                return Ok(Some("needs_person"));
            }
        }
        Ok((self.blocked(child)?
            || summary.issue.is_some_and(|i| {
                i.state == IssueState::Held
                    && !i.input_id.starts_with("worker:")
                    && i.input_id != "floor"
            }))
        .then_some("needs_person"))
    }

    /// The prompt waits behind a full stop of the turn before it, or behind a
    /// worker that ended in that turn. Only a person ends this. A pause, an
    /// edit of the queue and every step that still goes on are not meant, and
    /// neither is the first prompt of a child: its start has its own limit.
    pub(super) fn interrupted(&self, child: &str, prompt: &str) -> Result<bool> {
        let (_, state) = self.latest(child)?;
        let cursor = &state["cursor"];
        let cold = cursor["phase"] == "cold";
        if !pausing::stands(&state)
            || !cursor["current"].is_null()
            || !(cold || (cursor["phase"] == "ready" && state["paused_by_stop"] == true))
            || !pausing::queue(&state).iter().any(|id| id == prompt)
        {
            return Ok(false);
        }
        let now = (self.now)();
        let rests = self.db.read_with(|tx| {
            Ok(!again::wished(tx, child)?
                && pausing::mark(tx, child)?.is_none()
                && queue_lease::current(tx, child, now)?.is_none()
                && !clearing::waits(tx, child)?
                && (!cold || machine::view(tx, child)?.is_some_and(|v| v.exited))
                && tx.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM service_reloads WHERE session=?1)
                     AND EXISTS(SELECT 1 FROM agent_calls WHERE child=?1 AND prompt<>?2
                     AND state NOT IN ('open','needs_person'))",
                    (child, prompt),
                    |r| r.get::<_, bool>(0),
                )?)
        })?;
        Ok(rests && !self.finishing_end(child)?)
    }

    /// The only prompt of this child was taken back before its worker started.
    /// The start stays for a later message, and until then takes no place.
    pub(super) fn call_withdrawn(&self, session: &str) -> Result<bool> {
        let dropped = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_calls JOIN service_dropped
                 ON session=child AND id='command:'||prompt WHERE child=?)",
                [session],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        Ok(dropped && {
            let c = &self.latest(session)?.1["cursor"];
            c["current"].is_null() && c["queue"] == json!([])
        })
    }

    /// Known only where a host serves the line.
    pub(super) fn offline(&self) -> bool {
        self.line.get().is_some_and(|line| !line())
    }

    /// The account of this child refused its sign-in. Only a new one helps.
    fn sign_in_refused(&self) -> Result<bool> {
        Ok(self.account_holds()?.is_some_and(|holds| {
            holds
                .iter()
                .any(|h| h.lift == account_authority::Lift::Login)
        }))
    }

    /// `None`: nothing of the account is stored.
    fn account_holds(&self) -> Result<Option<Vec<account_authority::Hold>>> {
        self.db.read_with(|tx| {
            let bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT state FROM snapshots WHERE scope=?",
                    [&self.account_scope()],
                    |r| r.get(0),
                )
                .optional()?;
            bytes
                .map(|bytes| {
                    account_authority::State::read(&bytes)
                        .map(|state| state.holds)
                        .map_err(anyhow::Error::msg)
                })
                .transpose()
        })
    }

    /// The Machine refused to copy the caller's tree for this managed child.
    fn copy_failed(&self, call: &str, child: &str) -> Result<Option<&'static calls::Unstarted>> {
        self.db.read_with(|tx| {
            if let Some((cause, _)) = calls::rounds::refusal(tx, call)? {
                return Ok(Some(cause));
            }
            Ok(
                (matches!(Self::checkout_in(tx, child)?, project::Checkout::Failed(_))
                    && calls::managed::copied_tree(tx, child)?.is_some())
                .then_some(&calls::NO_COPY),
            )
        })
    }

    /// Why this call fails now, with nothing of it sent: its start did not leave,
    /// or its worker runs and the account lets no turn of it leave. A lost sign-in fails at once. A place or a permitted start comes
    /// some day, so waiting for one never does.
    fn unstarted(
        &self,
        call: &str,
        child: &str,
        prompt: &str,
        now: u64,
    ) -> Result<Option<&'static calls::Unstarted>> {
        let (created, unsent, bound, clock) = self.db.read_with(|tx| {
            let (created, unsent, bound) = tx.query_row(
                "SELECT created_ms,cancel_operation IS NULL AND EXISTS(SELECT 1 FROM service_ops
                 WHERE session=?2 AND id=?3 AND NOT EXISTS(
                 SELECT 1 FROM attempts WHERE attempt_id=attempt)) AND NOT EXISTS(
                 SELECT 1 FROM service_dropped WHERE session=?2 AND id=?3),
                 EXISTS(SELECT 1 FROM service_ops WHERE session=?2 AND id=?3 AND attempt IS NOT NULL)
                 FROM agent_calls WHERE call=?1",
                (call, child, command(prompt)),
                |r| {
                    Ok((
                        r.get::<_, u64>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )?;
            Ok((created, unsent, bound, Clock::read(tx, call)?))
        })?;
        if !unsent {
            return Ok(None);
        }
        let gate = (self.gate)(child);
        let signed_out = match gate {
            StartGate::LoginLost => true,
            StartGate::AccountHold => self.sign_in_refused()?,
            _ => false,
        };
        let cause = if signed_out {
            &calls::SIGNED_OUT
        } else if let Some(cause) = self.copy_failed(call, child)? {
            cause
        } else if let project::Checkout::Reused(from) = self.checkout(child)? {
            if self.source_open(&from)? {
                return Ok(None);
            }
            &calls::REUSED
        } else {
            let free = matches!(
                gate,
                StartGate::AccountHold
                    | StartGate::CrashUntil(_)
                    | StartGate::Brake
                    | StartGate::Spacing
            ) || self.runtime.lock().unwrap().waiting.contains_key(child);
            let began = *self.looked.get_or_init(|| now);
            let next = Clock::next(clock, created, free, began, now);
            if clock != Some(next) {
                self.db.write_with(|tx| next.save(tx, call, child))?;
            }
            if !next.late(created, now) {
                return Ok(None);
            }
            &calls::LATE
        };
        if bound {
            return Ok(Some(cause));
        }
        let start = self.summary(child, &self.registration(child)?)?.start;
        let waits = match start {
            Start::Pending(_) | Start::Held(_) => true,
            Start::Starting(s) => self.db.attempt(&s.attempt_id)?.is_none(),
            _ => false,
        };
        Ok(waits.then_some(cause))
    }

    pub(super) async fn call_notices(&self, now: u64) -> Result<()> {
        self.settle_watches(now)?;
        self.looked.get_or_init(|| now);
        // One account sweep handles its own children, then its own parents.
        let mut after = 0u64;
        loop {
            let rows=self.db.read_with(|tx|{
                let mut stmt=tx.prepare("SELECT rowid,call,child,prompt FROM agent_calls WHERE account=? AND state='open' AND rowid>? ORDER BY rowid LIMIT 32")?;
                Ok(stmt.query_map((&self.scope,after),|r|Ok((r.get::<_,u64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            if rows.is_empty() {
                break;
            }
            for (pos, id, child, prompt) in rows {
                after = pos;
                if let Ok(Some(cause)) = self.unstarted(&id, &child, &prompt, now) {
                    // A refusal leaves it open for the next sweep.
                    let _ = self.expire_call(&id, cause).await;
                }
                if let Ok(Some(state)) = self.resting(&id, &child, &prompt, now) {
                    let done = self.db.write_with(|tx| rest(tx, &id, state, now));
                    if self.apart(&child, "notices", done).is_some() {
                        self.changed(&child);
                    }
                }
            }
        }
        self.settle_waiting(now)?;
        self.stop_wished().await?;
        let before = {
            let mut rt = self.runtime.lock().unwrap();
            rt.notice.clear();
            std::mem::take(&mut rt.notice_why)
        };
        // Only a start that surely did not happen leaves one behind like this.
        let waiting = self.db.read_with(|tx| {
            let mut stmt = tx.prepare(&format!(
                "SELECT c.caller,c.call,c.child FROM {OWING} c JOIN service_ops o
                 ON o.session=c.caller AND o.id='command:notice:'||c.call
                 JOIN service_runs r ON r.session=c.caller
                 WHERE c.notice='queued' AND o.attempt IS NULL AND r.worker IS NULL ORDER BY c.created_ms"
            ))?;
            Ok(stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<(String, String, String)>>>()?)
        })?;
        for (parent, call, child) in waiting {
            if !self.mine(&parent, "notices") {
                continue;
            }
            // A refusal leaves the queue as it is, for the next sweep.
            let _ = self.wake_refused(&parent, &call).await;
            if self.runtime.lock().unwrap().notice_why.get(&parent) != before.get(&parent) {
                self.changed(&child);
            }
        }
        for table in OWERS {
            self.queue_owed(table, &before).await?;
        }
        Ok(())
    }

    /// A call that waits for a person ends once its prompt is out of the queue,
    /// whoever took it out, or once the start that the person asked for was
    /// refused. At most 32 rows in one read, by their own index.
    fn settle_waiting(&self, now: u64) -> Result<()> {
        let mut after = 0u64;
        loop {
            let rows = self.db.read_with(|tx| {
                let mut stmt = tx.prepare(
                    "SELECT rowid,call,child,prompt,EXISTS(SELECT 1 FROM service_dropped
                        WHERE session=c.child AND id='command:'||c.prompt)
                     OR EXISTS(SELECT 1 FROM service_ops o JOIN service_retired r ON r.effect=o.attempt
                        WHERE o.session=c.child AND o.id='command:'||c.prompt AND r.reason=?)
                     FROM agent_calls c WHERE account=? AND state='needs_person' AND rowid>?
                     ORDER BY rowid LIMIT 32",
                )?;
                let mut rows = stmt
                    .query_map((calls::TAKEN_BACK, &self.scope, after), |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })?
                    .collect::<rusqlite::Result<Vec<(u64, String, String, String, bool)>>>()?;
                for (_, _, child, _, over) in &mut rows {
                    *over = *over || refused_start(tx, child)?;
                }
                Ok(rows)
            })?;
            let Some(last) = rows.last() else {
                return Ok(());
            };
            after = last.0;
            for (_, id, child, prompt, _) in rows.into_iter().filter(|row| row.4) {
                if let Ok(Some(state @ ("stopped" | "failed"))) =
                    self.resting(&id, &child, &prompt, now)
                {
                    let done = self.db.write_with(|tx| rest(tx, &id, state, now));
                    if self.apart(&child, "notices", done).is_some() {
                        self.changed(&child);
                    }
                }
            }
        }
    }

    async fn queue_owed(&self, table: &str, before: &BTreeMap<String, &'static str>) -> Result<()> {
        let mut groups = BTreeMap::new();
        let mut after = 0u64;
        loop {
            let rows=self.db.read_with(|tx|{
                let mut stmt=tx.prepare(&format!("SELECT rowid,call,caller,child,notice_text FROM {table} WHERE notice='owed' AND rowid>? ORDER BY rowid LIMIT 32"))?;
                Ok(stmt.query_map([after],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            if rows.is_empty() {
                break;
            }
            for (pos, id, parent, child, text) in rows {
                after = pos;
                if !self.mine(&parent, "notices") {
                    continue;
                }
                if table == "agent_watches" && self.offers.agent_create {
                    if !groups.contains_key(&parent) {
                        let group = self.group_notices(&parent, (self.now)());
                        let Some(group) = self.apart(&parent, "notices", group) else {
                            continue;
                        };
                        groups.insert(parent.clone(), group);
                    }
                    if groups[&parent].contains(&id) {
                        continue;
                    }
                }
                let fence = self
                    .db
                    .read_with(|tx| calls::Fence::read(tx, &self.account_scope()))?;
                // A refusal or uncertain reply leaves the ledger authoritative.
                if self
                    .queue_notice(
                        &parent,
                        Notice {
                            id,
                            child: child.clone(),
                            text,
                            fence,
                        },
                    )
                    .await
                    .is_ok()
                    || self.runtime.lock().unwrap().notice_why.get(&parent) != before.get(&parent)
                {
                    self.changed(&child);
                }
            }
        }
        Ok(())
    }
}

impl Joined {
    // A preview is not a reservation. Another turn can spend the last
    // point between queueing and dispatch. Compete for the very same
    // claim as the writer, never touch a claimed or uncertain attempt.
    pub(super) fn defer_notices(&self) -> Result<()> {
        let waiting=self.db.read_with(|tx|{
            let mut q=tx.prepare(&format!("SELECT c.caller,c.call,o.attempt FROM {OWING} c JOIN service_ops o
                ON o.session=c.caller AND o.id='command:notice:'||c.call
                WHERE c.notice='queued' AND o.attempt IS NOT NULL AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=o.attempt)"))?;
            Ok(q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (parent, call, id) in waiting {
            let done = self.defer_notice(&parent, &call, &id);
            self.apart(&parent, "notices", done);
        }
        Ok(())
    }

    fn defer_notice(&self, parent: &str, call: &str, id: &str) -> Result<()> {
        if !self.owns(parent)? || (self.notice_gate)(parent) {
            return Ok(());
        }
        let Some(ticket) = self.reserve(parent)? else {
            return Ok(());
        };
        let a = &ticket.request().attempt;
        if ticket.by() != account_authority::By::Unasked || a.attempt_id != id {
            return Ok(());
        }
        let reference = a::AttemptRef {
            session: parent.into(),
            epoch: a.epoch,
            attempt_id: id.into(),
        };
        let result=self.db.claim_with(&self.scope,&ticket.actor,Some(&ticket.item),&reference,|tx,_|{
                ensure!(mark(tx,call,parent,"queued","owed")?,CHANGED);
                let op=format!("command:notice:{call}");
                ensure!(tx.execute("UPDATE service_ops SET attempt=NULL WHERE session=? AND id=? AND attempt=?",(parent,&op,id))?==1,CHANGED);
                tx.execute("INSERT INTO service_retired VALUES(?,?,?,'notice-deferred',1)",(id,parent,&op))?;
                Ok(())
            });
        if result.is_ok() {
            self.changed(parent)
        } else if self.db.attempt(id)?.is_none() {
            result?;
        }
        Ok(())
    }

    pub(super) fn withdraw_owed(
        &self,
        owner: &Principal,
        q: &Withdraw,
        call: &str,
    ) -> Result<Option<Response>> {
        ensure!(owner.signed_in(), "person required");
        if !self.db.read_with(|tx|Ok(tx.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {OWING} WHERE caller=? AND call=? AND notice IN ('owed','dropped'))"),
            (&q.session,call),|r|r.get::<_,bool>(0))?))? {return Ok(None)}
        ensure!(!self.db.needs_review(), "review required");
        let s = &q.session;
        let principal = receipt::Control::WithdrawNotice.encode(owner)?;
        let child=self.db.write_with(|tx|{
            if let Some((id,by))=tx.query_row("SELECT input_id,principal FROM service_reviews WHERE session=? AND operation=?",
                (s,&q.operation),|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()? {
                ensure!(id==q.prompt && by==principal,"operation conflict");
                return Ok(None)
            }
            ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                (s,command(&q.operation)),|r|r.get::<_,bool>(0))?,"operation conflict");
            ensure!(mark(tx,call,s,"owed","dropped")?,"not accepted: notice no longer owed");
            let child=tx.query_row(&format!("SELECT child FROM {OWING} WHERE call=?"),[call],|r|r.get::<_,String>(0))?;
            tx.execute("INSERT INTO service_reviews VALUES(?,?,?,?)",(s,&q.operation,&q.prompt,principal))?;
            Ok(Some(child))
        })?;
        if let Some(child) = child {
            self.changed(&child);
        }
        Ok(Some(Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            stopping: None,
            session: s.clone(),
            operation: q.operation.clone(),
            start: None,
        })))
    }
}

#[cfg(test)]
#[test]
fn refusal_order_and_spacing_survive_clock_rollback() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    tx.execute_batch("CREATE TABLE attempts(attempt_id TEXT PRIMARY KEY, number INTEGER);")?;
    obsolete::install(&tx)?;
    tx.execute_batch(include_str!("calls.sql"))?;
    fn resting(tx: &Transaction<'_>, parent: &str, call: &str, now: u64) -> Result<bool> {
        let last = last_refusal(tx, parent, call)?.context("missing refusal")?;
        last.resting(now, || last.reset(tx, now))
    }
    tx.execute("INSERT INTO attempts VALUES('first',1)", [])?;
    unsent(&tx, "p", "command:notice:c", "first", 1_000_000)?;
    assert!(resting(&tx, "p", "c", 400_000)?);
    tx.commit()?;
    let tx = db.transaction()?;
    assert!(resting(&tx, "p", "c", 404_999)?);
    assert!(!resting(&tx, "p", "c", 405_000)?);
    // Even if more refusals already accumulated under an older service,
    // the first, future timestamp must no longer determine the deadline.
    tx.execute("UPDATE agent_call_wait SET since_ms=1000000", [])?;
    for number in 2..=9 {
        let id = format!("try-{number}");
        let now = 400_000 + u64::from(number) * 1000;
        tx.execute("INSERT INTO attempts VALUES(?,?)", (&id, number))?;
        unsent(&tx, "p", "command:notice:c", &id, now)?;
        assert!(resting(&tx, "p", "c", now + 1000)?);
        assert!(resting(&tx, "p", "c", now + pause(number) - 1)?);
        assert!(!resting(&tx, "p", "c", now + pause(number))?);
    }
    Ok(())
}

#[test]
fn managed_notices_are_opt_in_and_native_calls_keep_their_notices() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE agent_calls(call,input_digest,state,ended_ms,notice_text,notice,
            caller,child,prompt,cancel_operation);
         CREATE TABLE service_runs(session,epoch,exited);
         CREATE TABLE service_ops(session,id);
         CREATE TABLE service_rest(session PRIMARY KEY,epoch);
         CREATE TABLE service_retired(effect);
         CREATE TABLE service_creation_titles(session); CREATE TABLE service_activity(session,title);
         INSERT INTO service_creation_titles VALUES('named'); INSERT INTO service_activity VALUES('named','A (b)\nc'),('task','private words');",
    )?;
    for (tag, want) in [
        ("silent:analysis:abc", "dropped"),
        ("notify:design_review:abc", "owed"),
        ("notify:image_generate:abc", "owed"),
        ("notify:image_edit:abc", "owed"),
        ("abcdef", "owed"),
    ] {
        tx.execute(
            "INSERT INTO agent_calls(call,input_digest,state,notice,child) VALUES(?1,?1,'open','none',?2)",
            (tag, if tag == "abcdef" { "named" } else { "task" }),
        )?;
        rest(&tx, tag, "finished", 1)?;
        rest(&tx, tag, "finished", 2)?;
        let text: String = tx.query_row(
            "SELECT notice_text FROM agent_calls WHERE call=?",
            [tag],
            |r| r.get(0),
        )?;
        let name = if tag == "abcdef" { " (A (b) c)" } else { "" };
        assert!(
            text.starts_with(&format!("Call {tag}{name} ended: finished. ")),
            "{text}"
        );
        let arguments = text
            .split_once(" and arguments ")
            .unwrap()
            .1
            .strip_suffix('.')
            .unwrap();
        let key = if tag.starts_with("notify:image_") {
            "call_id"
        } else {
            "call"
        };
        assert_eq!(
            serde_json::from_str::<Value>(arguments)?,
            json!({(key):tag})
        );
        assert_eq!(
            tx.query_row(
                "SELECT notice,ended_ms FROM agent_calls WHERE call=?",
                [tag],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?))
            )?,
            (want.into(), 1)
        );
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn launches_count_ten_minutes_over_every_restart() {
    const MIN: u64 = 60_000;
    let next = |clock, free, now| Clock::next(clock, MIN, free, 0, now);
    // Nothing held it: from its creation, also after a restart.
    let clock = next(None, false, 2 * MIN);
    assert!(!clock.late(MIN, 11 * MIN));
    assert!(clock.late(MIN, 11 * MIN + 1));
    assert_eq!(
        Clock::next(Some(clock), MIN, false, 9 * MIN, 9 * MIN),
        clock
    );
    // A place: from the end of the wait, each time anew.
    for end in [30 * MIN, 90 * MIN] {
        let clock = next(Some(clock), true, end - 1);
        assert!(!clock.late(MIN, end));
        let clock = next(Some(clock), false, end);
        assert!(!clock.late(MIN, end + 10 * MIN));
        assert!(clock.late(MIN, end + 10 * MIN + 1));
    }
    // A restart every 9 minutes, the Machine never back: one window, not many.
    let mut clock = Some(Clock::Waits);
    for n in 1..=3 {
        clock = Some(Clock::next(clock, MIN, false, n * 9 * MIN, n * 9 * MIN));
    }
    assert!(clock.is_some_and(|c| c.late(MIN, 27 * MIN)));
    // The release before kept nothing, so its calls begin anew once.
    let old = Clock::next(None, MIN, false, 100 * MIN, 100 * MIN);
    assert!(!old.late(MIN, 110 * MIN) && old.late(MIN, 111 * MIN));
}
