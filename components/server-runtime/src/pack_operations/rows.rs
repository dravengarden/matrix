//! For a pure operation the entire durable turn is the checked reply.
//! The unique key arbitrates concurrent evaluations, even across a restart.
use crate::actor_ledger::{Connection, CoreTables, Ledger, WriteClass};
use anyhow::{Result, ensure};
use serde_json::Value;

struct Replies;
impl CoreTables for Replies {
    const NAME: &'static str = "pack_operations";
    const STEPS: &'static [&'static str] = &["CREATE TABLE core_pack_operations_replies(
            id TEXT PRIMARY KEY, request TEXT NOT NULL, answer BLOB NOT NULL
        ) WITHOUT ROWID;"];
}

pub(super) fn install(ledger: &Ledger) -> Result<()> {
    ledger.install_core::<Replies>()
}

#[derive(Clone)]
pub(super) struct Key {
    pub id: String,
    pub digest: String,
}

impl Key {
    fn lookup(&self, db: &Connection) -> Result<Option<Value>> {
        let mut stmt =
            db.prepare("SELECT request,answer FROM core_pack_operations_replies WHERE id=?")?;
        let mut rows = stmt.query([&self.id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        ensure!(
            row.get::<_, String>(0)? == self.digest,
            "operation conflict"
        );
        let bytes: Vec<u8> = row.get(1)?;
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    pub async fn read(&self, ledger: &Ledger) -> Result<Option<Value>> {
        let reader = ledger.clone();
        let key = self.clone();
        tokio::task::spawn_blocking(move || reader.read(|db| key.lookup(db))).await?
    }

    pub async fn commit(self, ledger: &Ledger, answer: Value) -> Result<Value> {
        ledger
            .core::<Replies, _>(WriteClass::Command, move |tx| {
                if let Some(saved) = self.lookup(tx)? {
                    return Ok(saved);
                }
                let bytes = serde_json::to_vec(&answer)?;
                tx.execute(
                    "INSERT INTO core_pack_operations_replies(id,request,answer) VALUES(?,?,?)",
                    (&self.id, &self.digest, &bytes),
                )?;
                Ok(answer)
            })
            .await
    }
}
