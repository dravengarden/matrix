//! Only bindings and the digest of verified evidence are durable.
use super::*;
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::Mutex;

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub(super) struct Binding {
    pub machine: String,
    pub provider: String,
    pub account_id: machine_wire::ProviderAccountId,
    pub method: String,
    pub provider_version: String,
    pub generation_digest: String,
    pub fingerprint: String,
}
impl Binding {
    pub fn new(a: &Account) -> Self {
        Self {
            machine: a.place.machine.clone(),
            provider: a.provider.clone(),
            account_id: a.provider_account_id.clone(),
            method: if a.provider == "antigravity" {
                "google-subscription"
            } else {
                "chatgpt-subscription"
            }
            .into(),
            provider_version: a.provider_version.clone(),
            generation_digest: a.provider_generation_digest.clone(),
            fingerprint: a.auth_contract_fingerprint.clone(),
        }
    }
}
pub(super) struct Row {
    pub id: String,
    pub who: String,
    pub generation: u64,
    pub created: u64,
    pub binding: Binding,
    pub state: String,
}
impl Row {
    pub fn open(&self) -> bool {
        matches!(self.state.as_str(), "sending" | "sent")
    }
}
struct Proof {
    id: String,
    generation: u64,
    hash: String,
}
pub(super) struct Records {
    db: Journal,
    scope: String,
    machine: String,
    proof: Arc<Mutex<Option<Proof>>>,
}
impl Records {
    pub fn install(db: Journal, scope: &str, machine: &str) -> Result<Self> {
        db.write_with(|tx| {
            tx.execute_batch(include_str!("schema.sql"))?;
            Ok(())
        })?;
        Ok(Self {
            db,
            scope: scope.into(),
            machine: machine.into(),
            proof: Arc::default(),
        })
    }
    // The authority's save is the single commit point. Never call back into
    // the authority here and never hold the proof mutex across logged_in.
    pub fn store(&self) -> Journal {
        let (scope, machine, proof) =
            (self.scope.clone(), self.machine.clone(), self.proof.clone());
        self.db.clone().with_snapshot(move |tx, key, state| {
            if key != scope {
                return Ok(());
            }
            let Some(login) = state.logins.get(&machine).filter(|s| s.usable) else {
                return Ok(());
            };
            let Some(p) = proof
                .lock()
                .unwrap()
                .take_if(|p| p.generation == login.generation)
            else {
                return Ok(());
            };
            let changed = tx.execute(
                "UPDATE native_logins SET state='completed', identity_hash=?
                 WHERE scope=? AND request=? AND generation=? AND state IN ('sending','sent')",
                params![p.hash, scope, p.id, p.generation],
            )?;
            ensure!(changed == 1, "receipt changed");
            #[cfg(test)]
            super::tests::cut("during");
            Ok(())
        })
    }
    pub fn complete(&self, authority: &Authority, row: &Row, hash: String) -> Result<()> {
        *self.proof.lock().unwrap() = Some(Proof {
            id: row.id.clone(),
            generation: row.generation,
            hash,
        });
        let result = authority.logged_in(
            &self.scope,
            ac::Login {
                machine: self.machine.clone(),
                generation: row.generation,
            },
        );
        let unused = self.proof.lock().unwrap().take();
        ensure!(
            unused.is_none() && matches!(result, Ok(ac::Answer::Done)),
            "receipt refused"
        );
        Ok(())
    }
    fn select(&self, tx: &Transaction, id: Option<&str>, completed: bool) -> Result<Option<Row>> {
        let record = tx
            .query_row(
                "SELECT request,generation,binding,who,created,state FROM native_logins
             WHERE scope=?1 AND (?2 IS NULL OR request=?2) AND (NOT ?3 OR state='completed')
             ORDER BY generation DESC LIMIT 1",
                params![self.scope, id, completed],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, String>(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        record
            .map(|(id, generation, text, who, created, state)| {
                Ok(Row {
                    id,
                    generation,
                    binding: serde_json::from_str(&text)?,
                    who,
                    created,
                    state,
                })
            })
            .transpose()
    }
    pub fn read(&self, id: Option<&str>) -> Result<Option<Row>> {
        self.db.read_with(|tx| self.select(tx, id, false))
    }
    pub fn current(&self, b: &Binding) -> Result<u64> {
        let row = self.db.read_with(|tx| self.select(tx, None, true))?;
        Ok(row
            .filter(|r| {
                r.binding.machine == b.machine
                    && r.binding.provider == b.provider
                    && r.binding.account_id == b.account_id
            })
            .map_or(0, |r| r.generation))
    }
    pub fn reserve(&self, id: &str, who: &str, b: &Binding, floor: u64) -> Result<Row> {
        self.db.write_with(|tx| {
            let last = self.select(tx, None, false)?;
            ensure!(!last.as_ref().is_some_and(Row::open), "login unconfirmed");
            let generation = last
                .map_or(0, |r| r.generation)
                .max(floor)
                .checked_add(1)
                .filter(|&n| n <= 9007199254740991)
                .context("generation exhausted")?;
            tx.execute(
                "INSERT INTO native_logins VALUES(?,?,?,?,?,?,'sending',NULL)",
                params![
                    self.scope,
                    id,
                    generation,
                    serde_json::to_string(b)?,
                    who,
                    now()
                ],
            )?;
            self.select(tx, Some(id), false)?.context("missing request")
        })
    }
    pub fn mark(&self, row: &Row, state: &str) -> Result<()> {
        self.db.write_with(|tx| {
            let changed = tx.execute(
                "UPDATE native_logins SET state=?
                 WHERE scope=? AND request=? AND state IN ('sending','sent')",
                params![state, self.scope, row.id],
            )?;
            ensure!(changed == 1, "inactive login");
            Ok(())
        })
    }
}
