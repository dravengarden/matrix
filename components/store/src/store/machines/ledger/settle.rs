//! Which Machines go on after a restore left nobody certain about them. One that either
//! side revoked stays revoked.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{COLUMNS, Machine, MachineTables, Result, Rows, Store, Token, Tx, sql};
use crate::store::ledger_place::{Keep, Settle};

/// When a side has revoked the key that `kept` has. An enrolment replaces a key only after
/// its revocation, so if both sides have one, the older one is revoked. No clock says for
/// certain which that is, so neither goes on.
fn revoked(kept: &Machine, other: &Machine) -> Option<i64> {
    if kept.revoked_at_ms.is_some() {
        return None;
    }
    let both = kept.public_key.is_some() && other.public_key.is_some();
    let replaced = both && other.public_key != kept.public_key;
    let last = kept.updated_at_ms.max(other.updated_at_ms);
    other.revoked_at_ms.or(replaced.then_some(last))
}

fn joined(mut kept: Rows, other: Option<&Rows>) -> Rows {
    let theirs: BTreeMap<_, _> = other
        .iter()
        .flat_map(|other| &other.machines)
        .map(|row| (&row.id, row))
        .collect();
    for row in &mut kept.machines {
        let Some(at) = theirs.get(&row.id).and_then(|other| revoked(row, other)) else {
            continue;
        };
        row.revoked_at_ms = Some(at);
        "offline".clone_into(&mut row.status);
        row.connection_epoch = None;
        row.reconnect_deadline_at_ms = None;
    }
    for row in theirs.into_values() {
        let known = kept.machines.iter().any(|own| own.id == row.id);
        if row.revoked_at_ms.is_some() && !known {
            kept.machines.push(row.clone());
        }
    }
    // A revocation removes a token, also a used one. So an open token that the other side
    // does not have may be used, and only one that is open on both sides is open.
    kept.tokens.retain_mut(|token| {
        let mut theirs = other.iter().flat_map(|other| &other.tokens);
        let same = theirs.find(|other| other.hash == token.hash);
        token.used_at_ms = token.used_at_ms.or(same.and_then(|same| same.used_at_ms));
        token.used_at_ms.is_some() || same.is_some()
    });
    kept
}

/// Both sides can have the same one.
fn once<'a>(rows: impl Iterator<Item = &'a Machine>) -> Vec<Value> {
    let rows: BTreeMap<_, _> = rows.map(|row| (&row.id, &row.display_name)).collect();
    let rows = rows.into_iter();
    rows.map(|(id, name)| json!({"id": id, "name": name}))
        .collect()
}

impl Settle for MachineTables {
    type With = ();

    const AFTER: &'static str = "A Machine that either side has revoked stays revoked, and one \
         that has another key on each side has to enrol again. A token goes on only if it is \
         open on both sides. A revocation that neither side has is not \
         known: compare the list with the Machines that may connect, and revoke the others.";

    fn join(kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        Ok(joined(kept, other))
    }

    /// Without a key or a token, also not as a digest.
    fn facts(rows: &Rows) -> Value {
        let machines = rows.machines.iter().map(|row| {
            json!({"id": row.id, "name": row.display_name, "enrolled_at_ms": row.enrolled_at_ms,
                "revoked_at_ms": row.revoked_at_ms, "updated_at_ms": row.updated_at_ms})
        });
        let tokens = rows.tokens.iter().map(|row| {
            json!({"machine": row.machine_id, "created_at_ms": row.created_at_ms,
                "expires_at_ms": row.expires_at_ms, "used_at_ms": row.used_at_ms})
        });
        json!({
            "machines": machines.collect::<Vec<_>>(),
            "enrollments": tokens.collect::<Vec<_>>(),
        })
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        let own: BTreeMap<_, _> = joined.machines.iter().map(|row| (&row.id, row)).collect();
        let active = || {
            let all = sides.iter().flat_map(|side| &side.machines);
            all.filter(|row| row.revoked_at_ms.is_none())
        };
        let missing = active().filter(|row| !own.contains_key(&row.id));
        // It is revoked, or has another key than the one that goes on.
        let ended = active().filter(|row| {
            own.get(&row.id)
                .is_some_and(|own| own.revoked_at_ms.is_some() || own.public_key != row.public_key)
        });
        let tokens = sides.iter().flat_map(|side| &side.tokens);
        let open = |token: &&Token| token.used_at_ms.is_none();
        let tokens: BTreeSet<_> = tokens
            .filter(open)
            .filter(|token| {
                let mut goes_on = joined.tokens.iter().filter(open);
                goes_on.all(|own| own.hash != token.hash)
            })
            .map(|token| &token.hash)
            .collect();
        json!({
            "machines": once(missing),
            "enrol_again": once(ended),
            "open_enrollments": tokens.len(),
        })
    }

    /// The keys and tokens stay out of the file. A Machine without its key enrols again.
    fn copy(rows: &Rows) -> Result<Value> {
        Ok(Self::facts(rows))
    }

    /// Other tables refer to a Machine, so none is removed.
    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        let query = format!(
            "INSERT INTO machines({COLUMNS}) \
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18) \
             ON CONFLICT(id) DO UPDATE SET status=excluded.status, \
                 revoked_at_ms=excluded.revoked_at_ms, \
                 connection_epoch=excluded.connection_epoch, \
                 reconnect_deadline_at_ms=excluded.reconnect_deadline_at_ms"
        );
        for row in &rows.machines {
            let write = sql::query(&query).bind(&row.id).bind(&row.display_name);
            let write = write.bind(&row.connection_mode).bind(&row.platform);
            let write = write.bind(&row.architecture).bind(&row.status);
            let write = write.bind(row.protocol_min).bind(row.protocol_max);
            let write = write.bind(&row.inventory).bind(row.last_seen_at_ms);
            let write = write.bind(row.created_at_ms).bind(row.updated_at_ms);
            let write = write.bind(&row.public_key).bind(row.enrolled_at_ms);
            let write = write.bind(row.revoked_at_ms).bind(&row.connection_epoch);
            let write = write.bind(row.reconnect_deadline_at_ms);
            let write = write.bind(&row.encryption_public_key);
            write.execute(&mut *db).await?;
        }
        let kept: Vec<_> = rows.tokens.iter().map(|token| &token.machine_id).collect();
        sql::query(
            "DELETE FROM machine_enrollment_tokens \
             WHERE machine_id NOT IN (SELECT value FROM json_each($1))",
        )
        .bind(serde_json::to_string(&kept)?)
        .execute(&mut *db)
        .await?;
        for token in &rows.tokens {
            sql::query("UPDATE machine_enrollment_tokens SET used_at_ms=$2 WHERE machine_id=$1")
                .bind(&token.machine_id)
                .bind(token.used_at_ms)
                .execute(&mut *db)
                .await?;
        }
        Ok(())
    }

    fn clear(tx: &Tx<'_>) -> Result<()> {
        for table in ["rows", "tokens", "moved"] {
            tx.execute(&format!("DELETE FROM core_machines_{table}"), [])?;
        }
        Ok(())
    }
}

impl Store {
    /// Whether anybody can say which Machines may connect. If not, none may.
    pub async fn machines_available(&self) -> bool {
        self.is_available::<MachineTables>().await
    }

    /// What a person has to choose about the Machines, `None` while nothing is in doubt.
    /// Works without an open Home, and shows no key or token.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn machines_doubt(&self) -> Result<Option<Value>> {
        self.doubt::<MachineTables>(&()).await
    }

    /// Go on with the Machines of one side. `accept` is what `machines_doubt` said.
    ///
    /// # Errors
    /// When nothing is in doubt, or the Machines are not those any more. After any other
    /// failure no Machine may connect.
    pub async fn settle_machines(&self, keep: Keep, accept: &str) -> Result<()> {
        // Refuse before changing either copy when Usage still needs these Machines.
        if keep == Keep::Main
            && self.moved.writes().contains(&crate::ledger_format::USAGE)
            && let Some(ledger) = self.moved.machines.opened()
        {
            let used = tokio::task::spawn_blocking(move || {
                ledger.read(|db| crate::store::ledger_place::says(db, "core_usage_moved"))
            })
            .await??;
            anyhow::ensure!(
                used != Some(true),
                "return or settle usage on Main before Machines"
            );
        }
        self.settle::<MachineTables>(keep, accept, &()).await
    }
}
