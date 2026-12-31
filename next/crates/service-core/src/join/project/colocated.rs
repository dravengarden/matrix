//! Only the authenticated Machine can attest an existing private Git checkout.
//! Keep the same preparation identity over reply loss and person-directed retry.
use super::*;
use machine_wire::{
    ProviderAccountId, StartSession,
    execution::{ColocatedBindingV1, ColocatedPendingV1, LaunchBinding},
};

pub(crate) struct Attestation {
    pub pending: ColocatedPendingV1,
    pub cwd: String,
}

fn stored(tx: &Transaction<'_>, s: &str) -> Result<Option<ColocatedBindingV1>> {
    let bytes: Option<Vec<u8>> = tx
        .query_row(
            "SELECT binding FROM service_colocated WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?;
    bytes
        .map(|raw| serde_json::from_slice(&raw).map_err(Into::into))
        .transpose()
}

fn current(tx: &Transaction<'_>, p: &ColocatedPendingV1, cwd: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_projects
         WHERE session=? AND machine=? AND root=? AND cwd=?)",
        (&p.session_id, &p.machine_id, &p.source_path, cwd),
        |r| r.get(0),
    )?)
}

impl Joined {
    pub(crate) fn attestation(
        &self,
        s: &str,
        machine: &str,
        account: &ProviderAccountId,
        cwd: String,
    ) -> Result<Option<Attestation>> {
        let (source_path, name, bound) = self.db.read_with(|tx| {
            let (source, name): (String, String) = tx.query_row(
                "SELECT root,name FROM service_projects JOIN service_worktrees USING(session)
                 WHERE session=? AND machine=? AND cwd=?",
                (s, machine, &cwd),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok((source, name, stored(tx, s)?))
        })?;
        let workspace_id = {
            let roots = self.roots.read().unwrap();
            let mut ids = roots
                .iter()
                .flat_map(|r| &r.workspaces)
                .filter(|w| w.canonical_path == source_path);
            let id = ids.next().map(|w| w.id.clone()).unwrap_or_default();
            if ids.next().is_some() {
                String::new()
            } else {
                id
            }
        };
        let pending = ColocatedPendingV1 {
            schema: 1,
            phase: "colocated_pending_v1".into(),
            session_id: s.into(),
            preparation_id: format!("colocated-{s}"),
            machine_id: machine.into(),
            account_id: account.clone(),
            source_path,
            workspace_id,
        };
        if let Some(b) = bound {
            ensure!(
                b.matches(&pending, &cwd),
                "colocated project identity changed"
            );
            return Ok(None);
        }
        let request = Attestation { pending, cwd };
        if name != s || !request.pending.valid() {
            let reason =
                "A unique registered workspace and a private session-named checkout are required.";
            request.finish(&self.db, Err(reason.into()))?;
            bail!("invalid colocated checkout")
        }
        Ok(Some(request))
    }
}

impl Attestation {
    pub(crate) fn finish(
        &self,
        db: &Journal,
        result: Result<&serde_json::Value, String>,
    ) -> Result<()> {
        let p = &self.pending;
        let reply = result.and_then(|v| {
            serde_json::from_value::<ColocatedBindingV1>(v.clone())
                .ok()
                .filter(|b| b.matches(p, &self.cwd))
                .ok_or_else(|| "Invalid Machine checkout attestation.".to_string())
        });
        db.write_with(|tx| {
            let s = &p.session_id;
            if crate::join::purge::deleted(tx, s)? {
                return Ok(());
            }
            ensure!(
                current(tx, p, &self.cwd)? && stored(tx,s)?.is_none(),
                "stale checkout attestation"
            );
            match reply {
                Ok(binding) => {
                    tx.execute(
                        "INSERT INTO service_colocated(session,binding) VALUES(?,?)",
                        (s, serde_json::to_vec(&binding)?),
                    )?;
                }
                Err(reason) => {
                    let why: String = format!(
                        "Checkout attestation failed. Fix the cause and retry with the issue ID. {reason}"
                    ).chars().take(512).collect();
                    tx.execute(
                        "UPDATE service_projects SET failure=?,cwd=NULL WHERE session=?",
                        (&why, s),
                    )?;
                    tx.execute(
                        "UPDATE service_worktrees SET candidate=NULL,
                         ticket='worktree-'||lower(hex(randomblob(16))) WHERE session=?",
                        [s],
                    )?;
                }
            }
            Ok(())
        })
    }
}

pub(in crate::join) fn selection(
    tx: &Transaction<'_>,
    machine: &str,
    launch: &StartSession,
) -> Result<Option<Box<LaunchBinding>>> {
    if let Some(pin) = crate::join::calls::images::pin(tx, &launch.session_id)? {
        ensure!(
            launch.provider == "codex"
                && !launch.system
                && pin.generation == launch.provider_generation_digest
                && pin
                    .binding
                    .accepts(&launch.session_id, machine, &launch.cwd),
            "image profile changed"
        );
        return Ok(Some(Box::new(LaunchBinding::Image(pin.binding))));
    }
    let bound = stored(tx, &launch.session_id)?;
    if launch.provider != "antigravity" {
        ensure!(bound.is_none(), "unexpected colocated checkout");
        return Ok(None);
    }
    let b = bound.context("checkout not attested")?;
    let p = &b.pending;
    ensure!(
        !launch.system
            && p.machine_id == machine
            && p.session_id == launch.session_id
            && p.account_id == launch.provider_account_id
            && b.matches(p, &launch.cwd)
            && current(tx, p, &launch.cwd)?,
        "checkout identity changed"
    );
    Ok(Some(Box::new(LaunchBinding::Colocated(b))))
}

#[cfg(test)]
mod tests;
