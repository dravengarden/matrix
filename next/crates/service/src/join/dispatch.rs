use super::*;
use a::{AttemptRef, EffectClass, Outcome, WorkerLink};
use machine_link::Action;

/// A unique native reservation. Losing this value allows lookup only.
pub struct Reservation {
    request: machine_link::Request,
    by: account_authority::By,
    scope: String,
    db: Journal,
}

impl Reservation {
    pub fn request(&self) -> &machine_link::Request {
        &self.request
    }
    pub fn by(&self) -> account_authority::By {
        self.by
    }
    /// Only for the link with the account gate installed at its writer.
    pub async fn send(self, link: &impl WorkerLink) -> Result<Outcome> {
        let attempt = self.request.attempt;
        let result = match self.request.action {
            Action::Start => link.start(&attempt).await,
            Action::Prompt(text) => link.write(&attempt, &text).await,
            Action::Cancel => link.stop(&attempt).await,
            Action::Permission {
                request,
                option,
                answer,
            } => {
                link.answer(&a::AnswerPermission {
                    tag: a::AnswerPermissionTag::AnswerPermission,
                    attempt: attempt.clone(),
                    request_id: request,
                    option_id: option,
                    answer_id: answer,
                })
                .await
            }
            _ => bail!("unsupported action"),
        };
        self.db.settle(&self.scope, &attempt, &result)?;
        Ok(result)
    }
}

fn string<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field].as_str().context("missing effect field")
}

struct Checked {
    reference: AttemptRef,
    action: Action,
    item: Option<String>,
}

impl Joined {
    pub(super) fn message(&self, session: &str, id: &str) -> Result<Value> {
        let item = self.db.item(&key(session), id)?.context("missing input")?;
        let a::Input::Message(m) = item.input else {
            bail!("expected command")
        };
        Ok(serde_json::from_str(&m.payload)?)
    }

    fn check(&self, session: &str, turn: &a::Turn) -> Result<Checked> {
        let reg = self.registration(session)?;
        let effect = turn.proposal.effects.first().context("no effect")?;
        let data: Value = serde_json::from_str(&effect.payload)?;
        let mut item = None;
        let id = &effect.effect_id;
        let kind = effect.kind.as_str();
        let expected = if matches!(kind, "start_worker" | "write_prompt") {
            EffectClass::Lookup
        } else {
            EffectClass::NeverRepeat
        };
        ensure!(effect.class == expected, "wrong effect class");
        let (epoch, action) = if kind == "answer_permission" {
            let answer: a::AnswerIntent = a::decode(effect.payload.as_bytes())?;
            let input = self.message(session, &turn.input_id)?;
            ensure!(
                reg.owner.sender() == "person"
                    && answer.attempt.session == session
                    && answer.answer_id == *id
                    && input["tag"] == "approve"
                    && input["request"] == answer.request_id
                    && input["option"] == answer.option_id
                    && input["epoch"] == answer.attempt.epoch,
                "unbound answer"
            );
            let (_, running, _) = self
                .db
                .attempt(&answer.attempt.attempt_id)?
                .context("unknown turn")?;
            ensure!(
                running.session == session && running.epoch == answer.attempt.epoch,
                "wrong turn"
            );
            (
                running.epoch,
                Action::Permission {
                    request: answer.request_id,
                    option: answer.option_id,
                    answer: answer.answer_id,
                },
            )
        } else {
            ensure!(
                data["session"] == session && data["attempt_id"] == *id,
                "wrong destination"
            );
            let epoch = data["epoch"].as_u64().context("missing epoch")?;
            let action = match kind {
                "start_worker" => {
                    ensure!(
                        turn.input_id == command(&reg.creation)
                            && data["provider"]
                                == json!({"id":reg.provider,"digest":reg.digest,"enabled":true}),
                        "wrong start"
                    );
                    Action::Start
                }
                "write_prompt" => {
                    let prompt = &data["prompt"];
                    let original = command(string(prompt, "id")?);
                    let input = self.message(session, &original)?;
                    ensure!(
                        (input["tag"] == "create" && input["first"] == *prompt)
                            || (input["tag"] == "submit" && input["prompt"] == *prompt),
                        "changed prompt"
                    );
                    item = Some(original);
                    Action::Prompt(string(prompt, "text")?.into())
                }
                "stop" => {
                    let input = self.message(session, &turn.input_id)?;
                    ensure!(input["tag"] == "stop", "unexpected stop");
                    let target = self
                        .db
                        .item(&key(session), &command(string(&input, "prompt")?))?
                        .context("unknown target")?;
                    let ledger::Status::Recorded(a, Outcome::Written(_)) = target.status else {
                        bail!("not running")
                    };
                    ensure!(
                        data["running"] == a.attempt_id && a.epoch == epoch,
                        "wrong stop target"
                    );
                    Action::Cancel
                }
                _ => bail!("unsupported effect"),
            };
            (epoch, action)
        };
        Ok(Checked {
            reference: AttemptRef {
                attempt_id: id.clone(),
                session: session.into(),
                epoch,
            },
            action,
            item,
        })
    }

    pub(super) fn validate_effect(&self, session: &str, turn: &a::Turn) -> Result<()> {
        self.check(session, turn).map(drop)
    }

    /// Claim only a committed effect. Duplicate claims cannot yield bytes.
    pub fn reserve(&self, session: &str) -> Result<Option<Reservation>> {
        let actor = key(session);
        let turn = self.db.read(&actor, None)?.context("missing turn")?;
        let Some(effect) = turn.proposal.effects.first() else {
            return Ok(None);
        };
        if self.db.attempt(&effect.effect_id)?.is_some() {
            return Ok(None);
        }
        let reg = self.registration(session)?;
        let _pin = self.provider(&reg)?;
        let checked = self.check(session, &turn)?;
        let (attempt, stored) = self.db.claim(
            &self.scope,
            &actor,
            checked.item.as_deref(),
            &checked.reference,
        )?;
        ensure!(stored == *effect, "changed effect");
        Ok(Some(Reservation {
            request: machine_link::Request {
                attempt,
                action: checked.action,
            },
            by: reg.owner.by(),
            scope: self.scope.clone(),
            db: self.db.clone(),
        }))
    }

    /// Native results enter the inbox separately. Reconciliation can repeat this
    /// step after a kill without acquiring a second reservation.
    pub fn record_result(&self, attempt: &a::Attempt, outcome: &Outcome) -> Result<()> {
        self.db.settle(&self.scope, attempt, outcome)?;
        let tag = match outcome {
            Outcome::Written(_) => "written",
            Outcome::NotWritten(_) => "refused",
            Outcome::Unknown(_) => "unknown",
        };
        self.db.accept(
            &key(&attempt.session),
            &format!("result:{tag}:{}", attempt.attempt_id),
            &a::Input::EffectResult(a::EffectResult {
                tag: a::EffectResultTag::EffectResult,
                attempt_id: attempt.attempt_id.clone(),
                outcome: outcome.clone(),
            }),
        )?;
        Ok(())
    }
}
