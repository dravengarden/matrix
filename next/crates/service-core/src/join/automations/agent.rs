use super::*;
impl Joined {
    pub(crate) fn automations_enabled(&self) -> bool {
        self.offers.automations && !self.db.needs_review()
    }

    pub(crate) fn agent_automation(
        &self,
        owner: &str,
        machine: &str,
        operation: &str,
        mut q: Option<AutomationCommand>,
        allowed: impl Fn(&Transaction<'_>) -> Result<bool>,
    ) -> Result<Value> {
        ensure!(self.automations_enabled(), "unavailable");
        let operation = format!("mcp:{operation}");
        let lookup = |tx: &Transaction<'_>| -> Result<Option<(String, AutomationResult)>> {
            ensure!(allowed(tx)?, "permission_denied");
            let raw = tx
                .query_row(
                    "SELECT digest,result FROM automation_ops WHERE owner=? AND operation=?",
                    (owner, &operation),
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?;
            raw.map(|(hash, bytes)| Ok((hash, serde_json::from_slice(&bytes)?)))
                .transpose()
        };
        let Some(ref mut cmd) = q else {
            return self.db.read_with(|tx| {
                Ok(if lookup(tx)?.is_some() {
                    json!({"status":"committed"})
                } else {
                    json!({"status":"unknown"})
                })
            });
        };
        ensure!(
            matches!(cmd.action, A::Stage | A::Pause | A::Seen | A::Run),
            "permission_denied"
        );
        let id = cmd.id.clone().context("id")?;
        ensure!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "invalid slug"
        );
        let hash = digest(&serde_json::to_vec(cmd)?);
        let response = |r: AutomationResult, replayed: bool| json!({"status":"committed","replayed":replayed,"automation":r.rows.first(),"run":r.runs.first()});
        let replay = |tx: &Transaction<'_>| -> Result<Option<Value>> {
            if let Some((old, row)) = lookup(tx)? {
                ensure!(hash == old, "operation conflict");
                return Ok(Some(response(row, true)));
            }
            Ok(None)
        };
        if let Some(old) = self.db.read_with(replay)? {
            return Ok(old);
        }
        let binding = if cmd.action == A::Stage {
            let p = cmd.plan.as_ref().context("plan")?;
            ensure!(p.machine == machine, "placement");
            let (provider, service) = self.members.get(&p.account).context("account")?;
            ensure!(provider == "codex", "provider");
            timing::check(p)?;
            Some(service.binding(p)?)
        } else {
            None
        };
        let result = self.db.write_with(|tx| {
            if let Some(old) = replay(tx)? {
                return Ok(old);
            }
            let current = tx
                .query_row(
                    "SELECT revision,plan FROM automations WHERE owner=? AND id=?",
                    (owner, &id),
                    |r| Ok((r.get::<_, u64>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?;
            if let Some((_, bytes)) = &current {
                ensure!(
                    serde_json::from_slice::<AutomationPlan>(bytes)?.machine == machine,
                    "placement"
                );
            }
            if cmd.action == A::Run {
                ensure!(current.is_some(), "not_found");
                schedule::run_by_agent(tx, owner, &id, (self.now)())?;
            } else {
                cmd.expected = Some(current.map_or(0, |v| v.0));
                change(tx, owner, &id, cmd, (self.now)(), false, binding)?;
            }
            let mut result = read(tx, owner, cmd, false)?;
            result.plan = None;
            result.proposed_plan = None;
            result
                .runs
                .truncate(usize::from(matches!(cmd.action, A::Seen | A::Run)));
            tx.execute(
                "INSERT INTO automation_ops VALUES(?,?,?,?)",
                (owner, &operation, &hash, serde_json::to_vec(&result)?),
            )?;
            Ok(response(result, false))
        })?;
        for (_, service) in self.members.values() {
            service.wake_dispatch();
        }
        Ok(result)
    }
}
