//! Writes after the all-session move. A click is recorded first. Its delivery
//! uses normal prompt intake, and settles the click in that very commit.
use super::*;
use crate::actor_ledger::CoreTx;
use crate::store::session_widgets::{
    PublishOutcome, UpdateOutcome,
    home::{self, WidgetTables},
    interactions::StoredInteraction,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    pub movement: String,
    pub admitted: i64,
    pub action: Action,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Publish {
        id: String,
        document: Value,
    },
    Update {
        id: String,
        expected: i64,
        document: Value,
        close: bool,
        retire: Vec<String>,
    },
    Click {
        id: String,
        record: StoredInteraction,
    },
    Deliver {
        cmid: String,
        message: String,
        item: String,
        open: bool,
        unread: bool,
        context: Context,
    },
    Clear,
}

impl Write {
    pub(super) fn check(&self, db: &Connection) -> Result<()> {
        #[cfg(not(test))]
        ensure!(
            crate::ledger_format::WRITES.contains(&crate::ledger_format::WIDGETS),
            "widget writer is disabled"
        );
        let current: String =
            db.query_row("SELECT generation FROM core_widgets_moved", [], |r| {
                r.get(0)
            })?;
        ensure!(
            !current.is_empty() && current == self.movement,
            "widgets have moved"
        );
        Ok(())
    }

    pub(super) fn submit(&self) -> Option<Command> {
        let Action::Deliver {
            cmid,
            message,
            item,
            open,
            unread,
            context,
        } = &self.action
        else {
            return None;
        };
        Some(Command::Decide {
            rule: Rule::Submit {
                new: New {
                    id: item.clone(),
                    cmid: Some(cmid.clone()),
                    kind: Kind::Prompt,
                    text: Given::Given,
                },
                origin: Some(Origin::Owner),
                by: Origin::Owner,
                front: false,
                managed: false,
            },
            open: *open,
            unread: *unread,
            context: context.clone(),
            text: Some(Text {
                text: message.clone(),
                content: vec![],
            }),
            request: None,
            again: false,
        })
    }

    fn commit(
        &self,
        tx: &CoreTx<'_, WidgetTables>,
        cas: &LocalCas,
        id: &str,
        body: Option<Body>,
        now: i64,
    ) -> Result<()> {
        self.check(tx)?;
        let order = (id, self.admitted);
        match &self.action {
            Action::Publish { id, .. } => {
                let outcome =
                    home::publish(tx, cas, order, id, body.context("missing document")?, now)?;
                ensure!(
                    matches!(outcome, PublishOutcome::Committed(_)),
                    "widget publication refused"
                );
            }
            Action::Update {
                id,
                expected,
                close,
                retire,
                ..
            } => {
                let document = body.context("missing document")?;
                let outcome =
                    home::update(tx, cas, order, (id, *expected), (document, *close), now)?;
                ensure!(
                    matches!(outcome, UpdateOutcome::Committed(_)),
                    "widget update refused"
                );
                home::retire(tx, order.0, id, retire)?;
            }
            Action::Click { id, record } => {
                ensure!(
                    home::click(tx, cas, order, id, record)?.is_some(),
                    "widget click refused"
                );
            }
            Action::Deliver { cmid, message, .. } => {
                ensure!(
                    home::deliverable(tx, id, self.admitted, cmid)?,
                    "widget click is no longer pending"
                );
                let record = home::interaction(tx, id, cmid)?.context("missing widget click")?;
                ensure!(record.message == *message, "widget message differs");
                ensure!(home::settle(tx, id, cmid)?, "missing widget click");
            }
            Action::Clear => home::cleared(tx, id, self.admitted)?,
        }
        Ok(())
    }
}

impl SessionActor {
    pub(super) fn widget(
        &self,
        call: ActorCall<'_>,
        state: Option<Value>,
        write: Write,
        known: Known,
    ) -> Result<Decision<Value, Reply>> {
        let generation = known.generation.context("the Hub has this session")?;
        let id = session(call.actor)?.to_owned();
        let mut decision = if let Some(command) = write.submit() {
            // A replay is not a new owner turn that may lift a Stop or pause.
            let before = self.before(&id, state.clone())?;
            ensure!(
                !before.stop_asked
                    && !before.is_paused()
                    && !before.restart.as_ref().is_some_and(|restart| restart.held),
                "widget recovery is held"
            );
            self.apply(call, state, ActorInput::Command(command), known)?
        } else {
            self.before(&id, state)?;
            Decision::keep(done())
        };
        let cas = self.cas.clone();
        let body = match &write.action {
            Action::Publish { document, .. } | Action::Update { document, .. } => {
                Some(Body::stage(&cas, serde_json::to_string(document)?)?)
            }
            _ => None,
        };
        let now = call.now_ms;
        let queue = decision.rows.take();
        decision.rows = Some(Box::new(move |writer, receipt| {
            writer.core::<WidgetTables, _>(|tx| {
                ensure!(
                    rows::generation(tx, &id)? == Some(generation),
                    "the session has moved"
                );
                write.commit(tx, &cas, &id, body, now)
            })?;
            if let Some(queue) = queue {
                queue(writer, receipt)?;
            }
            Ok(())
        }));
        Ok(decision)
    }
}
