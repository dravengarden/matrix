//! A lost keeper is replaced only on a person's request. The Machine keys
//! its recovery journal by operation, so even after a lost reply we must
//! keep the exact predecessor and operation until the successor commits.
use super::*;
use anyhow::Context;
use rusqlite::{OptionalExtension, Transaction, params};

impl Relay {
    pub(super) fn has_loss(&self) -> Result<bool> {
        self.db.read_with(|tx| {
            Ok(tx
                .prepare("SELECT 1 FROM execution_recovery WHERE session=?")?
                .exists([&self.session])?)
        })
    }

    pub(in crate::execution) fn install_recovery(
        &mut self,
        intent: &RecoveryV1,
        next: BindingV1,
    ) -> Result<()> {
        self.state = State::Held(Reason::Storage);
        self.db.write_with(|tx| {
            let previous = serde_json::to_vec(&intent.previous)?;
            ensure!(
                tx.execute(
                    "DELETE FROM execution_recovery WHERE session=? AND previous=? AND operation=?",
                    params![self.session, previous, intent.operation_id]
                )? == 1,
                "stale workspace recovery"
            );
            ensure!(
                tx.execute(
                    "UPDATE execution_sessions SET state=?,binding=?,epoch=NULL
                 WHERE session=? AND binding=?",
                    params![
                        serde_json::to_vec(&State::Dormant)?,
                        serde_json::to_vec(&next)?,
                        self.session,
                        previous
                    ]
                )? == 1,
                "workspace changed"
            );
            Ok(())
        })?;
        // The new lifetime still needs a fresh Describe and a new worker.
        // No operation or uncertainty is consumed by replacing the keeper.
        self.state = State::Dormant;
        self.binding = Some(next);
        self.worker = None;
        Ok(())
    }
}

impl Network {
    pub(crate) fn recovery_id(&self, s: &str) -> Result<Option<String>> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT operation FROM execution_recovery WHERE session=?",
                    [s],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }

    pub(crate) fn recover_workspace(
        &self,
        s: &str,
        id: &str,
        record: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        let mut t = self
            .table
            .lock()
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?;
        ensure!(!self.db.needs_review(), "review required");
        let target = self.target(s)?.context("placement changed")?;
        let worker = t
            .lines
            .current(&target.worker)
            .context("worker Machine offline")?;
        let code = t
            .lines
            .current(&target.code)
            .context("code Machine offline")?;
        let mut relay = self
            .saved(s, &worker)
            .map_err(|_| anyhow::anyhow!("placement changed"))?
            .context("missing execution owner")?;
        ensure!(
            matches!(relay.state, State::Dormant | State::Held(_))
                && (relay.state == State::Dormant
                    || relay
                        .worker
                        .as_ref()
                        .is_some_and(|(_, epoch)| epoch.is_empty())),
            "worker not resolved"
        );
        if let Some(entry) = t.sessions.get(s) {
            ensure!(
                matches!(entry,Entry::Active(r) if matches!(r.state,State::Held(_)) && r.pending.is_empty()),
                "execution still active"
            );
        } else {
            ensure!(t.sessions.len() < 64, "execution full");
        }
        let intent = RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: id.into(),
            previous: relay.binding.clone().context("missing execution binding")?,
        };
        ensure!(intent.validate().is_ok(), "wrong held input");
        self.db.write_with(|tx| {
            ensure!(tx.prepare(
                "SELECT 1 FROM execution_recovery WHERE session=? AND operation=? AND previous=?"
            )?.exists(params![s,id,serde_json::to_vec(&intent.previous)?])?,"wrong held input");
            record(tx)
        })?;
        relay.worker = Some((worker, String::new()));
        relay.code = Some(code);
        relay.state = State::Recovering;
        relay.dispatch(
            &mut t.lines,
            Action::Recover {
                session_id: s.into(),
                intent: Box::new(intent.clone()),
            },
            Kind::Recover(Box::new(intent)),
        )?;
        t.sessions.insert(s.into(), Entry::Active(Box::new(relay)));
        self.wake(&t, s);
        Ok(())
    }
}
