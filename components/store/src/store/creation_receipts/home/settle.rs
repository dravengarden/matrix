//! Both sets are operation receipts. Neither is owned by a session. Deleting
//! a session cannot make a spent operation fresh. No request, key or proof
//! is shown in the choice or its copy.
use std::collections::BTreeMap;

use super::*;
use crate::actor_ledger::CoreTables as _;
use crate::{
    digest::hex_sha256,
    store::{
        Keep,
        ledger_place::{DROP_MARK, MARKS, PUT_MARK},
    },
};
use serde_json::{Value, json};

// A stable opaque label distinguishes the two versions of a conflicting row.
fn label(row: &impl serde::Serialize) -> String {
    hex_sha256(&serde_json::to_vec(row).expect("tuples of strings and integers"))
}

fn missing<T: serde::Serialize + Eq>(joined: &[T], sides: &[&Vec<T>]) -> Value {
    let gone = sides
        .iter()
        .flat_map(|side| side.iter())
        .filter(|r| !joined.contains(r));
    json!({"replaced":gone.map(label).collect::<Vec<_>>()})
}

fn pending(value: &str) -> bool {
    serde_json::from_str::<Value>(value).is_ok_and(|v| v["pending"] == true)
}

impl Settle for Keys {
    type With = ();
    const AFTER: &'static str = "All creation keys stay spent. A sealed answer takes precedence over a pending claim. Unfinished creations are reconciled without creating another session.";

    fn join(kept: Claims, other: Option<&Claims>, (): &()) -> Result<Claims> {
        let mut all: BTreeMap<_, _> = kept.into_iter().map(|row| (row.0.clone(), row)).collect();
        for row in other.into_iter().flatten() {
            let current = all.entry(row.0.clone()).or_insert_with(|| row.clone());
            if pending(&current.1) && !pending(&row.1) {
                current.clone_from(row);
            }
        }
        Ok(all.into_values().collect())
    }

    fn facts(rows: &Claims) -> Value {
        json!({"receipts":rows.iter().map(label).collect::<Vec<_>>(),
            "pending": rows.iter().filter(|r|pending(&r.1)).count()})
    }
    fn copy(rows: &Claims) -> Result<Value> {
        Ok(Self::facts(rows))
    }
    fn loses(joined: &Claims, sides: &[&Claims]) -> Value {
        missing(joined, sides)
    }
    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Claims) -> Result<()> {
        for (key, value, revision, at) in rows {
            sql::query("INSERT INTO settings(key,value,revision,updated_at_ms) VALUES($1,$2,$3,$4)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value,revision=excluded.revision,updated_at_ms=excluded.updated_at_ms")
                .bind(key).bind(value).bind(revision).bind(at).execute(&mut *db).await?;
        }
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute("DELETE FROM core_birth_receipts", [])?;
        tx.execute("DELETE FROM core_birth_moved", [])?;
        Ok(())
    }
}

impl Settle for Holds {
    type With = ();
    const AFTER: &'static str =
        "All owner and operation pairs remain reserved. No dispatch is retried.";
    fn join(kept: Reservations, other: Option<&Reservations>, (): &()) -> Result<Reservations> {
        let mut all = BTreeMap::new();
        for row in kept.into_iter().chain(other.into_iter().flatten().cloned()) {
            all.entry((row.0.clone(), row.1.clone())).or_insert(row);
        }
        Ok(all.into_values().collect())
    }
    fn facts(rows: &Reservations) -> Value {
        json!({"reserved":rows.iter().map(label).collect::<Vec<_>>()})
    }
    fn copy(rows: &Reservations) -> Result<Value> {
        Ok(Self::facts(rows))
    }
    fn loses(joined: &Reservations, sides: &[&Reservations]) -> Value {
        missing(joined, sides)
    }
    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Reservations) -> Result<()> {
        for (owner, op, recipient, proof) in rows {
            sql::query("INSERT INTO pi_dispatch_reservations(owner_user_id,operation_id,recipient_digest,dispatch_digest)
                VALUES($1,$2,$3,$4) ON CONFLICT(owner_user_id,operation_id) DO UPDATE SET
                recipient_digest=excluded.recipient_digest,dispatch_digest=excluded.dispatch_digest")
                .bind(owner).bind(op).bind(recipient).bind(proof).execute(&mut *db).await?;
        }
        Ok(())
    }
    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute("DELETE FROM core_dispatch_holds", [])?;
        tx.execute("DELETE FROM core_dispatch_moved", [])?;
        Ok(())
    }
}

/// Remove the guard only inside this transaction. The shared return then
/// rereads and compares every row on both sides before the deciding commit.
pub(in crate::store) async fn give_back<D: Settle>(store: &Store, rows: D::Rows) -> Result<()> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("SQLite only")
    };
    let mut tx = sql::immediate(&db.pool, "creation_receipts::give_back").await?;
    let mark:String=sql::query_scalar("SELECT request_hash FROM agent_api_operations WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2")
        .bind(MARKS).bind(D::NAME).fetch_one(&mut *tx).await?;
    let generation = mark.strip_prefix("moved:").context("not a finished move")?;
    sql::query(DROP_MARK)
        .bind(MARKS)
        .bind(D::NAME)
        .execute(&mut *tx)
        .await?;
    D::change_main(&mut tx, &rows).await?;
    sql::query(PUT_MARK)
        .bind(MARKS)
        .bind(format!("{}.returned", D::NAME))
        .bind(generation)
        .execute(&mut *tx)
        .await?;
    sql::query(PUT_MARK)
        .bind(MARKS)
        .bind(D::NAME)
        .bind(format!("moving:{generation}"))
        .execute(&mut *tx)
        .await?;
    #[cfg(test)]
    crate::store::preferences::faults::hit("before the main commit")?;
    sql::commit(tx).await?;
    Ok(())
}

macro_rules! handback {
    ($domain:ty) => {
        impl Return for $domain {
            async fn write_main(store:&Store,rows:Self::Rows)->Result<()> {
                give_back::<Self>(store,rows).await
            }
            fn clear(tx:&CoreTx<'_,Self>)->Result<()> {
                let sql=format!("INSERT OR REPLACE INTO core_{0}_returned SELECT singleton,generation FROM core_{0}_moved",Self::NAME);
                tx.execute(&sql,[])?;
                <Self as Settle>::clear(tx)
            }
        }
    };
}
handback!(Keys);
handback!(Holds);

pub(in crate::store) async fn choose<D: Settle<With = ()>>(
    store: &Store,
    keep: Keep,
    accept: &str,
) -> Result<()> {
    store.settle::<D>(keep, accept, &()).await?;
    if keep == Keep::Main
        && let Some(ledger) = D::place(store).opened()
        && let Some(generation) = last_return::<D>(&ledger).await?
    {
        store
            .set_mark(&format!("{}.returned", D::NAME), Some(&generation))
            .await?;
    }
    Ok(())
}

impl ReceiptDomain {
    /// # Errors
    /// A database cannot be inspected.
    pub async fn doubt(self, store: &Store) -> Result<Option<Value>> {
        match self {
            Self::Births => store.doubt::<Keys>(&()).await,
            Self::Dispatch => store.doubt::<Holds>(&()).await,
        }
    }

    /// # Errors
    /// Only a person's choice for the exact facts just shown can proceed.
    pub async fn settle(self, store: &Store, keep: Keep, accept: &str) -> Result<()> {
        match self {
            Self::Births => choose::<Keys>(store, keep, accept).await,
            Self::Dispatch => choose::<Holds>(store, keep, accept).await,
        }
    }
}
