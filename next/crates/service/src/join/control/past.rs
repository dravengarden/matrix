//! `force` and `interrupt`: a message that does not wait for the turn or the
//! pause before it. The message is stored first in the queue, with its receipt.
//! Then the turn is stopped as the page stops it. A service that dies between
//! the two leaves a message which runs first after that turn.
use super::*;
use std::time::Duration;

pub(crate) const TURN_CHANGED: &str = "not accepted: the captured turn has changed";
pub(crate) const NOT_CANCELLED: &str = "not accepted: the captured turn could not be cancelled";
pub(crate) const NEEDS_PERSON: &str = "This queue is paused because its prompts may already have been sent. A person must look at it and resume it in the app. Nothing was changed.";
/// Reasons that the old Matrix said without a prefix.
pub(crate) fn is_reason(said: &str) -> bool {
    [TURN_CHANGED, NOT_CANCELLED]
        .iter()
        .any(|known| known.ends_with(said))
        || said == NEEDS_PERSON
}
const TRIES: [u64; 4] = [0, 200, 500, 1000];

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
fn uncertain(state: &Value) -> bool {
    state["restored"] == true
        || state["cursor"]["phase"] == "uncertain"
        || state["cursor"]["missing_until"]
            .as_u64()
            .is_some_and(|n| n > 0)
}

impl Joined {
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
                uncertain(&state(tx, &target)?),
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

    /// The prompt whose turn has to end for this message, if one runs.
    pub(super) fn before(
        &self,
        session: &str,
        captured: Option<&DeliveryTarget>,
    ) -> Result<Option<String>> {
        self.db.read_with(|tx| {
            let state = state(tx, session)?;
            ensure!(!uncertain(&state), "not accepted: {NEEDS_PERSON}");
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
            Ok(now.map(|(prompt, _)| prompt))
        })
    }

    /// After the message is stored. It only helps the message forward: what
    /// fails here leaves it first in the queue.
    pub(super) async fn push(&self, session: &str, prompt: &str, turn: Option<&str>) {
        for wait in TRIES {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            match self.push_once(session, prompt, turn).await {
                Err(error) if again(&error.to_string()) => {}
                _ => return,
            }
        }
    }

    async fn push_once(&self, session: &str, prompt: &str, turn: Option<&str>) -> Result<()> {
        // Stopping and sending past a pause belong to the owner of both. The
        // record names the session that sent the message.
        let Principal::Agent(caller) = self.command_sender(session, &command(prompt), None)? else {
            bail!("unknown sender")
        };
        let order = Order {
            helps: true,
            plain: true,
            caller,
            operation: prompt.into(),
            digest: String::new(),
            receipt: Value::Null,
            watch: None,
            turn: None,
            asleep: None,
            place: None,
        };
        let (state, held) = self
            .db
            .read_with(|tx| Ok((state(tx, session)?, pausing::mark(tx, session)?.is_some())))?;
        let cursor = &state["cursor"];
        if !cursor["queue"]
            .as_array()
            .is_some_and(|queue| queue.iter().any(|id| id == prompt))
        {
            return Ok(());
        }
        // The others behind it stay paused.
        if held || state["paused_by_stop"] == true {
            let now = Request::SendNow(SendNow {
                tag: SendNowTag::SendNow,
                operation: format!("now-{prompt}"),
                session: session.into(),
                prompt: prompt.into(),
            });
            self.act(session, &now, &order).await?;
        }
        if let Some(turn) = turn
            && cursor["current"] == turn
            && cursor["stop_id"].is_null()
        {
            let stop = Request::Stop(Stop {
                tag: StopTag::Stop,
                operation: format!("stop-{prompt}"),
                session: session.into(),
                prompt: turn.into(),
                turn_only: Some(true),
            });
            self.act(session, &stop, &order).await?;
        }
        Ok(())
    }

    /// The old `queue.options`, with what this service knows.
    pub(crate) fn queue_options(&self, session: &str) -> Result<Value> {
        let reg = self.registration(session)?;
        let status = self.summary(session, &reg)?.activity;
        let steer = self.steer_target(session, &reg)?;
        self.db.read_with(|tx| {
            Ok(json!({
                "target":running(tx, session)?.map(|(_, target)| target),
                "controls":{"next_checkpoint":steer.as_ref().is_some_and(|s| s.checkpoint == Some(true))},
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
