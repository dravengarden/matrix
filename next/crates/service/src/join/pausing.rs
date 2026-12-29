//! A person's pause of the queue. The Pack knows a hold only as `stopped`,
//! which also refuses answers, so the hold enters its state just before a
//! step which could send the next prompt.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

#[derive(PartialEq)]
pub(super) struct Mark {
    /// The one prompt a person sends in spite of the pause.
    pub(super) next: Option<String>,
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    queue_lease::install(tx)?;
    pause_mark::install(tx)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_paused(session TEXT PRIMARY KEY,since INTEGER NOT NULL,next TEXT) STRICT;",
    )?;
    Ok(())
}

pub(super) fn mark(tx: &Transaction<'_>, session: &str) -> Result<Option<Mark>> {
    Ok(tx
        .query_row(
            "SELECT next FROM service_paused WHERE session=?",
            [session],
            |r| Ok(Mark { next: r.get(0)? }),
        )
        .optional()?)
}

/// What the person saw of the queue when they pressed Send.
#[derive(Clone, Default)]
pub(super) struct Order {
    /// This text was sent into a paused queue and goes nowhere else.
    held: bool,
    /// The last hold the author saw, and the last one when it arrived here.
    seen: Option<(String, String)>,
    /// A Stop or Pause came after that press and nobody ended it since.
    pub(super) late: bool,
}

const RESUMED: &str =
    "not accepted: The queue was resumed. Nothing was sent. Check the queue before sending.";

/// Idle hibernation also stops the cursor, but no person asked for that.
fn stands(state: &Value) -> bool {
    state["cursor"]["stopped"] == true && state["normal_idle"] != true
}

impl Order {
    pub(super) fn of(tx: &Transaction<'_>, session: &str, q: &Prompt) -> Result<Self> {
        let mut order = Self {
            held: q.held == Some(true),
            ..Self::default()
        };
        let paused = mark(tx, session)?;
        ensure!(!order.held || paused.is_some(), RESUMED);
        // Continuing or dropping the stopped queue is a decision of its own.
        if let Some(seen) = q.pause_mark.as_ref().filter(|_| q.after_stop.is_none()) {
            let current = pause_mark::read(tx, session)?;
            let state = Journal::read_in(tx, &key(session), None)?
                .map_or(Ok(Value::Null), |t| serde_json::from_str(&t.proposal.state))?;
            order.late = *seen != current && (paused.is_some() || stands(&state));
            order.seen = Some((seen.clone(), current));
        }
        Ok(order)
    }

    /// The decision was made before this command took its turn.
    pub(super) fn check(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        state: &Value,
        paused: Option<&Mark>,
    ) -> Result<()> {
        ensure!(!self.held || paused.is_some(), RESUMED);
        if let Some((seen, current)) = &self.seen {
            let late = seen != current && (paused.is_some() || stands(state));
            ensure!(
                late == self.late && pause_mark::read(tx, session)? == *current,
                BUSY
            );
        }
        Ok(())
    }

    /// A Pause takes no turn, so it can still come first here.
    pub(super) fn commit(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        paused: Option<&Mark>,
    ) -> Result<()> {
        let current = mark(tx, session)?;
        ensure!(!self.held || current.is_some(), RESUMED);
        if let Some((_, hold)) = &self.seen {
            ensure!(
                current.as_ref() == paused && pause_mark::read(tx, session)? == *hold,
                BUSY
            );
        }
        Ok(())
    }
}

fn queue(state: &Value) -> &[Value] {
    state["cursor"]["queue"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

/// More than one prompt waits for a person.
pub(super) fn others(state: &Value) -> bool {
    state["cursor"]["stopped"] == true && queue(state).len() > 1
}

/// Held by the pause alone. A Stop keeps its own decision.
fn released(state: &Value) -> bool {
    state["cursor"]["stopped"] == true
        && state["paused_by_stop"] != true
        && match state["cursor"]["phase"].as_str() {
            // The held prompts may all have left the queue meanwhile.
            Some("ready") => true,
            // Without a prompt no worker has to start. The next one starts it.
            Some("cold") => !queue(state).is_empty(),
            _ => false,
        }
}

fn message(input: &a::Input) -> Result<Option<Value>> {
    Ok(match input {
        a::Input::Message(m) => Some(serde_json::from_str(&m.payload)?),
        _ => None,
    })
}

impl Mark {
    pub(super) fn holds(&self, state: &mut Value, input: &a::Input) -> Result<bool> {
        let cursor = &state["cursor"];
        let phase = cursor["phase"].as_str();
        if let Some(body) = message(input)? {
            ensure!(body["tag"] != "idle_wake", CHANGED);
            if body["tag"] != "submit"
                || (cursor["stopped"] != true && !matches!(phase, Some("ready" | "cold")))
            {
                return Ok(false);
            }
            state["normal_idle"] = json!(false);
            state
                .as_object_mut()
                .context("invalid state")?
                .remove("paused_by_stop");
        } else {
            let ends = match input {
                a::Input::WorkerEvent(w) => {
                    serde_json::from_str::<Value>(&w.payload)?["tag"] == "finished"
                }
                a::Input::EffectResult(r) => {
                    phase == Some("starting")
                        || (matches!(r.outcome, a::Outcome::NotWritten(_))
                            && cursor["current"]
                                .as_str()
                                .is_some_and(|id| id.starts_with("notice:")))
                }
                _ => false,
            };
            let Some(head) = queue(state).first().filter(|_| ends) else {
                return Ok(false);
            };
            if head.as_str() == self.next.as_deref() {
                return Ok(false);
            }
        }
        state["cursor"]["stopped"] = json!(true);
        Ok(true)
    }
}

impl Intake {
    fn body(&self) -> Value {
        message(&self.input).ok().flatten().unwrap_or_default()
    }

    pub(super) fn submits(&self) -> bool {
        self.body()["tag"] == "submit"
    }

    /// The pause changes in the same write as the command which needs it.
    pub(super) fn save_pause(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        held: bool,
        now: u64,
    ) -> Result<()> {
        if self.order.late {
            // The text waits like every other one, until a person resumes.
            tx.execute(
                "INSERT OR IGNORE INTO service_paused VALUES(?,?,NULL)",
                (session, now),
            )?;
        }
        let body = self.body();
        let sent = match body["tag"].as_str() {
            Some("send_now") => body["prompt"].as_str(),
            Some("resume") if !self.id.starts_with("command:reload/") => match body["now"].as_str()
            {
                None => {
                    tx.execute("DELETE FROM service_paused WHERE session=?", [session])?;
                    if let Some(op) = self.id.strip_prefix("command:unpause/") {
                        receipt(tx, &self.caller, &unpause(session, op))?;
                    }
                    None
                }
                sent => sent,
            },
            _ => None,
        };
        if held && let Some(sent) = sent {
            tx.execute(
                "INSERT INTO service_paused VALUES(?,?,?)
 ON CONFLICT(session) DO UPDATE SET next=excluded.next",
                (session, now, sent),
            )?;
        }
        Ok(())
    }
}

fn unpause(session: &str, operation: &str) -> Pause {
    Pause {
        pause_mark: None,
        tag: PauseTag::Pause,
        operation: operation.into(),
        session: session.into(),
        paused: false,
    }
}

const KIND: &str = "pause";

fn receipt(tx: &Transaction<'_>, caller: &Principal, q: &Pause) -> Result<()> {
    tx.execute(
        "INSERT INTO service_reviews VALUES(?,?,?,?)",
        (
            &q.session,
            &q.operation,
            KIND,
            serde_json::to_vec(&(KIND, caller, q))?,
        ),
    )?;
    Ok(())
}

impl Joined {
    pub(super) fn latest(&self, session: &str) -> Result<(u64, Value)> {
        let turn = self
            .db
            .read(&key(session), None)?
            .context("unknown session")?;
        Ok((
            turn.expected_rev + 1,
            serde_json::from_str(&turn.proposal.state)?,
        ))
    }

    pub(super) async fn pause(&self, caller: &Principal, q: &Pause) -> Result<Response> {
        self.check_person(caller, &q.session)?;
        ensure!(
            self.offers.queue_control,
            "not accepted: queue control is not available"
        );
        let stored = self.review_exists(&q.session, &q.operation)?;
        if !q.paused
            && !stored
            && released(&self.latest(&q.session)?.1)
            && self
                .db
                .read_with(|tx| queue_lease::current(tx, &q.session, (self.now)()))?
                .is_none()
        {
            // Its commit also ends the pause and stores this receipt.
            let resume = Request::Resume(Resume {
                tag: ResumeTag::Resume,
                pause_mark: q.pause_mark.clone(),
                operation: format!("unpause/{}", q.operation),
                session: q.session.clone(),
            });
            self.accept(caller.clone(), &resume).await?;
        }
        let (revision, state) = self.latest(&q.session)?;
        let receipt = Pause {
            pause_mark: None,
            ..q.clone()
        };
        self.store_once(caller, (KIND, &q.operation, &q.session), &receipt, |tx| {
            if q.paused {
                tx.execute(
                    "INSERT OR IGNORE INTO service_paused VALUES(?,?,NULL)",
                    (&q.session, (self.now)()),
                )?;
                return Ok(());
            }
            pause_mark::check(tx, &q.session, q.pause_mark.as_deref())?;
            if released(&state) {
                ensure!(
                    queue_lease::current(tx, &q.session, (self.now)())?.is_some(),
                    BUSY
                );
                queue_lease::remember(tx, &q.session)?;
            }
            ensure!(
                tx.query_row(
                    "SELECT max(revision)=? FROM log WHERE actor=?",
                    (revision, key(&q.session)),
                    |r| r.get::<_, bool>(0)
                )?,
                BUSY
            );
            tx.execute("DELETE FROM service_paused WHERE session=?", [&q.session])?;
            Ok(())
        })
    }

    /// The stored command of a cold session is a person's Resume, which every
    /// release can start a worker for.
    pub(super) fn send_now(
        &self,
        reg: &mut Registration,
        q: &SendNow,
    ) -> Result<(Value, Option<resume::Restart>)> {
        let resume =
            |start: &Value| json!({"tag":"resume","by":"person","now":q.prompt,"start":start});
        let body = json!({"tag":"send_now","by":"person","prompt":q.prompt});
        if self
            .db
            .item(&key(&q.session), &command(&q.operation))?
            .is_some()
        {
            let old = self.message(&q.session, &command(&q.operation))?;
            return Ok((old.get("start").map_or(body, resume), None));
        }
        self.check_login(&q.session, reg)?;
        if self.latest(&q.session)?.1["cursor"]["phase"] == "cold" {
            let restart = self
                .resume_start(&q.session, reg)?
                .context(CHANGED)?
                .after(&body);
            return Ok((resume(restart.gate()), Some(restart)));
        }
        ensure!(
            self.db
                .read_with(|tx| waking::unconfirmed(tx, &q.session))?
                .is_none(),
            BUSY
        );
        Ok((body, None))
    }
}
