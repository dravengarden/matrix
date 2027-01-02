//! `force` and `interrupt`: a message that does not wait for the turn or the
//! pause before it. The message is stored first in the queue, with its receipt.
//! Then the turn is stopped as the page stops it. The receipt names that turn
//! until then, so a service that dies between the two stops it later.
use super::*;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub(crate) const TURN_CHANGED: &str = "not accepted: the captured turn has changed";
pub(crate) const NOT_CANCELLED: &str = "not accepted: the captured turn could not be cancelled";
pub const NEEDS_PERSON: &str = "This queue is paused because its prompts may already have been sent. A person must look at it and resume it in the app. Nothing was changed.";
/// The worker has the last message and has not reported its turn yet. This is
/// over in a moment, unlike what only a person can clear.
pub const ON_ITS_WAY: &str =
    "not accepted: the session still works, its last message is on its way; try again in a moment";
/// Reasons that the old Matrix said without a prefix.
pub fn is_reason(said: &str) -> bool {
    [TURN_CHANGED, NOT_CANCELLED]
        .iter()
        .any(|known| known.ends_with(said))
        || said == NEEDS_PERSON
}
const TRIES: [u64; 4] = [0, 200, 500, 1000];

/// What is still to do for a stored message, as part of its receipt.
#[derive(Serialize, Deserialize)]
pub(super) struct Past {
    session: String,
    prompt: String,
    /// The turn to stop, with its prompt. Never a later one.
    pub(super) turn: Option<(String, DeliveryTarget)>,
    /// The queue was paused when the message came.
    held: bool,
    /// Who sends it past the others and the number of that, if the message is
    /// not one that this session sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) by: Option<(String, String)>,
}

/// The turn that runs now, with its prompt.
pub(super) fn running(tx: &Transaction<'_>, s: &str) -> Result<Option<(String, DeliveryTarget)>> {
    Ok(tx
        .query_row(
            "SELECT substr(o.id,9),c.active,r.worker FROM service_cursor c JOIN service_runs r USING(session)
             JOIN service_ops o ON o.session=c.session AND o.attempt=c.active
             WHERE c.session=? AND r.exited=0 AND r.worker IS NOT NULL
             AND NOT EXISTS(SELECT 1 FROM service_ends WHERE session=c.session AND epoch=r.epoch)",
            [s],
            |r| {
                Ok((
                    r.get(0)?,
                    DeliveryTarget {
                        turn_id: r.get(1)?,
                        worker_epoch: r.get(2)?,
                    },
                ))
            },
        )
        .optional()?)
}

pub(super) fn state(tx: &Transaction<'_>, session: &str) -> Result<Value> {
    Journal::read_in(tx, &key(session), None)?.map_or(Ok(Value::Null), |t| {
        Ok(serde_json::from_str(&t.proposal.state)?)
    })
}

/// Something was sent there and nobody knows what became of it.
pub(super) fn uncertain(state: &Value) -> bool {
    state["restored"] == true
        || state["cursor"]["phase"] == "uncertain"
        || state["cursor"]["missing_until"]
            .as_u64()
            .is_some_and(|n| n > 0)
}

impl Joined {
    /// Why nothing may be sent or stopped there now, if anybody has to wait.
    pub(super) fn doubt(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        state: &Value,
    ) -> Result<Option<&'static str>> {
        if !uncertain(state) {
            return Ok(None);
        }
        let cursor = &state["cursor"];
        let lost = state["restored"] == true || cursor["missing_until"].as_u64().unwrap_or(0) > 0;
        let Some(id) = cursor["attempt_id"].as_str().filter(|_| !lost) else {
            return Ok(Some(NEEDS_PERSON));
        };
        // Written or refused for certain: the session takes that over next.
        let settled = || -> Result<bool> {
            let outcome: Option<Option<Vec<u8>>> = tx
                .query_row(
                    "SELECT outcome FROM attempts WHERE attempt_id=?",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(match outcome.flatten() {
                Some(raw) => !matches!(serde_json::from_slice(&raw)?, a::Outcome::Unknown(_)),
                None => false,
            })
        };
        Ok(Some(if self.delivery_wait(session, id) || settled()? {
            ON_ITS_WAY
        } else {
            NEEDS_PERSON
        }))
    }

    /// The same as the answer to an operation.
    pub(super) fn free(&self, tx: &Transaction<'_>, session: &str, state: &Value) -> Result<()> {
        match self.doubt(tx, session, state)? {
            None => Ok(()),
            Some(ON_ITS_WAY) => bail!(ON_ITS_WAY),
            Some(doubt) => bail!("not accepted: {doubt}"),
        }
    }

    /// What is known about a message that replaces a turn. Only a write that
    /// the worker got counts as submitted.
    pub(super) fn past_outcome(&self, receipt: &mut Value) -> Result<()> {
        let target = receipt["target"].as_str().unwrap_or_default().to_owned();
        let prompt = receipt["domain_operation"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let id = command(&prompt);
        let service = self.select_account(&Request::Info(Info {
            tag: InfoTag::Info,
            session: target.clone(),
        }))?;
        let (stored, dropped, steered, held) = self.db.read_with(|tx| {
            let exists = |table: &str| -> Result<bool> {
                Ok(tx
                    .prepare(&format!("SELECT 1 FROM {table} WHERE session=? AND id=?"))?
                    .exists((&target, &id))?)
            };
            Ok((
                exists("service_ops")?,
                exists("service_dropped")?,
                steered_into(tx, &target, &prompt)?,
                service.doubt(tx, &target, &state(tx, &target)?)? == Some(NEEDS_PERSON),
            ))
        })?;
        let (status, error) = match (stored, steered) {
            (false, _) => ("unknown", None),
            // A person put it into the turn that ran.
            (_, Some((state, _))) if state == "taken" => ("submitted", None),
            (_, Some((state, _))) if state == "unclear" => ("unknown", None),
            (_, Some(_)) => return Ok(()),
            _ if dropped => (
                "not_delivered",
                Some("the message left the queue without running"),
            ),
            _ => match service.prompt_status(&target, &id)? {
                ledger::Status::Recorded(_, a::Outcome::Written(_)) => ("submitted", None),
                ledger::Status::Recorded(_, a::Outcome::NotWritten(_)) => {
                    ("not_delivered", Some("the message was not sent"))
                }
                ledger::Status::Recorded(_, a::Outcome::Unknown(_)) => ("unknown", None),
                _ if held => ("unknown", Some("Turn settlement is unknown; queue held.")),
                _ => return Ok(()),
            },
        };
        receipt["status"] = json!(status);
        if let Some(error) = error {
            receipt["error"] = json!(error);
        }
        if status != "unknown" {
            receipt
                .as_object_mut()
                .context("receipt")?
                .remove("outcome");
        }
        Ok(())
    }

    /// The turn that has to end for this message, if one runs, and the pause
    /// that it passes.
    pub(super) fn before(
        &self,
        session: &str,
        prompt: &str,
        captured: Option<&DeliveryTarget>,
    ) -> Result<Past> {
        self.db.read_with(|tx| {
            let state = state(tx, session)?;
            self.free(tx, session, &state)?;
            let now = running(tx, session)?;
            if let Some(captured) = captured {
                ensure!(
                    now.as_ref().is_some_and(|(_, now)| now == captured),
                    TURN_CHANGED
                );
                // A person stopped it, and with it the queue.
                ensure!(
                    state["cursor"]["stopped"] != true && state["cursor"]["stop_id"].is_null(),
                    NOT_CANCELLED
                );
            }
            Ok(Past {
                session: session.into(),
                prompt: prompt.into(),
                turn: now,
                held: pausing::mark(tx, session)?.is_some() || state["paused_by_stop"] == true,
                by: None,
            })
        })
    }

    /// After the message is stored. It only helps the message forward: what
    /// fails here leaves it first in the queue.
    pub(super) async fn push(&self, caller: &str, operation: &str, past: &Past) {
        for wait in TRIES {
            clock::sleep(Duration::from_millis(wait)).await;
            if self.pushed(caller, operation, past).await {
                return;
            }
        }
    }

    /// Whether nothing is left to do. Then the receipt forgets it.
    async fn pushed(&self, caller: &str, operation: &str, past: &Past) -> bool {
        if let Err(error) = self.push_once(past).await {
            // One that only waited too long was not refused.
            let said = error.to_string();
            if again(&said) || said == PENDING {
                return false;
            }
        }
        self.db
            .write_with(|tx| {
                tx.execute(
                    "UPDATE agent_operations SET receipt=json_remove(receipt,'$.past') WHERE caller=? AND operation=?",
                    (caller, operation),
                )?;
                Ok(())
            })
            .is_ok()
    }

    /// What a crash or a busy session left. Every act has the number of its
    /// message, so it happens once.
    pub(crate) async fn push_rest(&self) -> Result<()> {
        let rest = self.db.read_with(|tx| {
            let mut stmt = tx.prepare(
                "SELECT caller,operation,json_extract(receipt,'$.past') FROM agent_operations
                 WHERE json_extract(receipt,'$.past') IS NOT NULL",
            )?;
            Ok(stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<(String, String, String)>>>()?)
        })?;
        for (caller, operation, past) in rest {
            // One that cannot be read never holds up the others.
            let Ok(past) = serde_json::from_str::<Past>(&past) else {
                continue;
            };
            if self.owns(&past.session).unwrap_or(false) {
                Box::pin(self.pushed(&caller, &operation, &past)).await;
            }
        }
        Ok(())
    }

    async fn push_once(&self, past: &Past) -> Result<()> {
        let (session, prompt) = (past.session.as_str(), past.prompt.as_str());
        // Stopping and sending past a pause belong to the owner of both. The
        // record names the session that sent the message.
        let (caller, number) = match &past.by {
            Some((caller, number)) => (caller.clone(), number.as_str()),
            None => match self.command_sender(session, &command(prompt), None)? {
                Principal::Agent(caller) => (caller, prompt),
                _ => bail!("unknown sender"),
            },
        };
        let order = Order::helping(caller, prompt);
        let (state, held, now) = self.db.read_with(|tx| {
            Ok((
                state(tx, session)?,
                pausing::mark(tx, session)?.is_some(),
                running(tx, session)?,
            ))
        })?;
        let cursor = &state["cursor"];
        if !cursor["queue"]
            .as_array()
            .is_some_and(|queue| queue.iter().any(|id| id == prompt))
        {
            return Ok(());
        }
        // The others behind it stay paused. A later pause stays too.
        if past.held && (held || state["paused_by_stop"] == true) {
            let now = Request::SendNow(SendNow {
                tag: SendNowTag::SendNow,
                operation: format!("now-{number}"),
                session: session.into(),
                prompt: prompt.into(),
                wrap: None,
            });
            self.act(session, &now, &order).await?;
        }
        if let Some((turn, _)) = &past.turn
            && past.turn == now
            && cursor["current"] == *turn
            && cursor["stop_id"].is_null()
        {
            let stop = Request::Stop(Stop {
                tag: StopTag::Stop,
                operation: format!("stop-{number}"),
                session: session.into(),
                prompt: turn.clone(),
                turn_only: Some(true),
            });
            self.act(session, &stop, &order).await?;
        }
        Ok(())
    }

    /// The old `queue.options`, with what this service knows.
    pub fn queue_options(&self, session: &str) -> Result<Value> {
        let reg = self.registration(session)?;
        let status = self.summary(session, &reg)?.activity;
        let steer = self.steer_target(session, &reg)?;
        let wrap = self.wrap_target(session, &reg)?;
        self.db.read_with(|tx| {
            Ok(json!({
                "target":running(tx, session)?.map(|(_, target)| target),
                "wrap_up_steering":wrap.is_some(),
                "controls":{"version":1,"next_checkpoint":steer.as_ref().is_some_and(|s| s.checkpoint == Some(true))},
                "steer":steer.is_some_and(|s| s.target.is_some()),
                "editing":queue_lease::current(tx, session, (self.now)())?.is_some(),
                "status":status,
                "paused":pausing::mark(tx, session)?.is_some()
                    || state(tx, session)?["paused_by_stop"] == true,
                "policy":delivery_policy::read(tx, session)?,
            }))
        })
    }
}
