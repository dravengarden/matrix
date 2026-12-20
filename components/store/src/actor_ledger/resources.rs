use super::{
    HomeWriter,
    ledger::{check_epoch, now_ms},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};

/// Keep the expired row as a generation high-water mark. A cleanup token
/// cannot become valid again after expiry, rebind or a writer replacement.
#[derive(Clone, Debug)]
pub struct ResourceBinding {
    pub object_ref: String,
    pub scope_ref: String,
    pub owner_actor: String,
    pub generation: i64,
    pub expires_at_ms: i64,
    pub home_epoch: i64,
}

fn validate(db: &Connection, b: &ResourceBinding, now: i64) -> Result<()> {
    check_epoch(db, b.home_epoch)?;
    ensure!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM bindings WHERE object_ref=? AND scope_ref=?
        AND owner_actor=? AND generation=? AND expires_at_ms=? AND expires_at_ms>?)",
            params![
                b.object_ref,
                b.scope_ref,
                b.owner_actor,
                b.generation,
                b.expires_at_ms,
                now
            ],
            |r| r.get::<_, bool>(0)
        )?,
        "stale or expired resource"
    );
    Ok(())
}

impl HomeWriter {
    pub fn bind(
        &mut self,
        epoch: i64,
        object: &str,
        scope: &str,
        owner: &str,
        expires_at_ms: i64,
    ) -> Result<ResourceBinding> {
        let tx = self.immediate()?;
        check_epoch(&tx, epoch)?;
        let now = now_ms();
        ensure!(
            !object.is_empty() && !scope.is_empty() && expires_at_ms > now,
            "invalid resource"
        );
        let generation = tx.query_row(
            "INSERT INTO bindings
            SELECT ?1,?2,?3,1,?4 WHERE NOT EXISTS(SELECT 1 FROM deleted WHERE actor=?3)
            ON CONFLICT(object_ref) DO UPDATE SET scope_ref=?2,owner_actor=?3,
            generation=generation+1,expires_at_ms=?4 WHERE expires_at_ms<=?5 RETURNING generation",
            params![object, scope, owner, expires_at_ms, now],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(ResourceBinding {
            object_ref: object.into(),
            scope_ref: scope.into(),
            owner_actor: owner.into(),
            generation,
            expires_at_ms,
            home_epoch: epoch,
        })
    }

    pub fn validate_binding(&self, b: &ResourceBinding) -> Result<()> {
        validate(&self.db, b, now_ms())
    }

    pub fn renew(&mut self, b: &ResourceBinding, expires_at_ms: i64) -> Result<ResourceBinding> {
        let tx = self.immediate()?;
        validate(&tx, b, now_ms())?;
        ensure!(
            expires_at_ms > b.expires_at_ms,
            "renewal must extend expiry"
        );
        tx.execute(
            "UPDATE bindings SET expires_at_ms=? WHERE object_ref=?",
            params![expires_at_ms, b.object_ref],
        )?;
        tx.commit()?;
        Ok(ResourceBinding {
            expires_at_ms,
            ..b.clone()
        })
    }

    pub fn revoke(&mut self, b: &ResourceBinding) -> Result<bool> {
        let tx = self.immediate()?;
        check_epoch(&tx, b.home_epoch)?;
        let released = tx.execute(
            "UPDATE bindings SET expires_at_ms=0 WHERE object_ref=? AND scope_ref=?
            AND owner_actor=? AND generation=? AND expires_at_ms=? AND expires_at_ms>0",
            params![
                b.object_ref,
                b.scope_ref,
                b.owner_actor,
                b.generation,
                b.expires_at_ms
            ],
        )?;
        tx.commit()?;
        Ok(released == 1)
    }
}
