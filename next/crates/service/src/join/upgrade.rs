//! Before opening connections, repair a refusal recorded by an older service.
//! The broker reuses ensure:<session>. Never apply a historical ACK to a retry.
use super::*;

impl<R: MachineRoute> MachineJournal<R> {
    pub(crate) fn upgrade_workspace(&mut self) -> Result<()> {
        let scope = &self.service.scope;
        let candidates = self.db().read_with(|tx| {
            let mut q = tx.prepare("SELECT raw FROM link_private")?;
            let mut found = std::collections::BTreeMap::new();
            for row in q.query_map([], |r| r.get::<_, String>(0))? {
                let raw = row?;
                let Ok(machine_wire::MachineFrame::Runtime {
                    frame:
                        machine_wire::Frame::CommandAck {
                            accepted: false,
                            session_id: s,
                            command_id,
                            reason: Some(reason),
                            ..
                        },
                }) = machine_wire::decode_from(machine_wire::FromPeer::Machine, &raw)
                else {
                    continue;
                };
                if command_id != format!("ensure:{s}") {
                    continue;
                }
                let Some(v) = view(tx, &s)? else { continue };
                let b = &v.binding;
                let Some((id, detail)) = &v.start_failure else {
                    continue;
                };
                if b.account != *scope
                    || b.epoch != 1
                    || b.worker.is_some()
                    || v.previous_worker.is_some()
                    || v.worker_fault
                    || v.exited
                    || v.ready.is_some()
                    || b.launch.execution_binding.is_some()
                    || b.launch.cwd.is_empty()
                    || reason.strip_prefix(machine_link::UNTRUSTED_WORKSPACE)
                        != Some(b.launch.cwd.as_str())
                    || reason.chars().take(384).ne(detail.chars())
                    || start_id(tx, b)?.as_ref() != Some(id)
                {
                    continue;
                }
                if let Some(r) = receipt(tx, scope, id)?
                    && !r.reviewed
                    && r.worker.is_none()
                    && matches!(r.outcome, a::Outcome::Unknown(_))
                {
                    found.insert(id.clone(), (r.request.attempt, raw));
                }
            }
            Ok(found)
        })?;
        for (id, (attempt, raw)) in candidates {
            let report = ac::Report {
                session: attempt.session.clone(),
                id: id.clone(),
                number: attempt.number,
                what: ac::Reported::NotWritten,
            };
            self.settle(
                &attempt,
                &a::Outcome::NotWritten(a::NotWritten {
                    tag: a::NotWrittenTag::NotWritten,
                    proof: id,
                }),
                &raw,
                Some((self.service.scope.clone(), report)),
            )
            .map_err(|_| anyhow::anyhow!("workspace refusal settlement failed"))?;
        }
        // Settlement and report enqueue share a transaction. A crash before the
        // final marker simply leaves the durable report to be drained on reopen.
        while let Some(p) = self
            .pending_report()
            .map_err(|_| anyhow::anyhow!("missing report"))?
        {
            self.authority
                .report(&p.0, p.1.clone())
                .map_err(|_| anyhow::anyhow!("account report failed"))?;
            self.reported(&p)
                .map_err(|_| anyhow::anyhow!("account receipt failed"))?;
        }
        Ok(())
    }
}
