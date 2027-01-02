//! Only bindings and the digest of verified evidence are durable.
use super::*;
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::Mutex;

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub(crate) struct Binding {
    pub machine: String,
    pub provider: String,
    pub account_id: machine_wire::ProviderAccountId,
    #[serde(default)]
    pub adopted: bool,
    pub method: String,
    pub provider_version: String,
    pub generation_digest: String,
    pub fingerprint: String,
}
impl Binding {
    // Package versions can change while an existing login stays in use.
    pub(super) fn same_shared_account(&self, b: &Self) -> bool {
        self.machine == b.machine && self.same_provider_account(b)
    }

    pub(super) fn same_provider_account(&self, b: &Self) -> bool {
        self.provider == b.provider && self.account_id == b.account_id && self.method == b.method
    }

    pub(super) fn automation_subscription(&self) -> bool {
        self.provider == "codex" && self.method == "chatgpt-subscription"
    }

    pub(super) fn new(a: &Account) -> Self {
        Self {
            machine: a.place.machine.clone(),
            provider: a.provider.clone(),
            account_id: a.provider_account_id.clone(),
            adopted: false,
            method: if a.provider == "claude-code" {
                "claude-subscription"
            } else if a.provider == "grok" {
                "xai-account"
            } else if matches!(
                a.provider.as_str(),
                "matrix-pi-anthropic"
                    | "matrix-pi-openai"
                    | "codex-deepseek"
                    | "deepseek-harness"
                    | "matrix-pi-deepseek"
                    | "claude-deepseek"
            ) {
                "api-key"
            } else if a.provider == "antigravity" {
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
    key: String,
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
    pub fn expired(&self, time: u64) -> bool {
        time >= self.created.saturating_add(900_000)
    }
}
#[derive(Debug)]
pub(super) struct IdentityConflict;
impl std::fmt::Display for IdentityConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Subscription identity conflicts with a previous sign-in")
    }
}
impl std::error::Error for IdentityConflict {}

struct Proof {
    conflict: Arc<std::sync::atomic::AtomicBool>,
    subscription: bool,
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
    pub fn store<'a>(db: Journal, records: impl Iterator<Item = &'a Self>) -> Journal {
        let pending: std::collections::BTreeMap<_, _> = records
            .map(|r| (r.scope.clone(), (r.machine.clone(), r.proof.clone())))
            .collect();
        db.with_snapshot(move |tx, scope, state| {
            let Some((machine, proof)) = pending.get(scope) else {
                return Ok(());
            };
            let Some(login) = state.logins.get(machine).filter(|s| s.usable) else {
                return Ok(());
            };
            let Some(p) = proof
                .lock()
                .unwrap()
                .take_if(|p| p.generation == login.generation)
            else {
                return Ok(());
            };
            // Serialize identity assignment with the receipt and authority update.
            if p.subscription {
                let conflict: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM native_logins WHERE state='completed'
                     AND json_extract(binding,'$.provider')='claude-code'
                     AND ((scope=?1 AND identity_hash<>?2) OR (scope<>?1 AND identity_hash=?2)))",
                    params![scope, p.hash],
                    |r| r.get(0),
                )?;
                if conflict {
                    // Authority maps transaction errors to Storage. Keep the reason
                    // private to this attempt, without classifying I/O failures.
                    p.conflict.store(true, Ordering::Release);
                    anyhow::bail!(IdentityConflict);
                }
            }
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
        let conflict = Arc::new(std::sync::atomic::AtomicBool::new(false));
        *self.proof.lock().unwrap() = Some(Proof {
            conflict: conflict.clone(),
            subscription: protected::admits(&row.binding.provider),
            id: row.key.clone(),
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
        if conflict.load(Ordering::Acquire) {
            anyhow::bail!(IdentityConflict);
        }
        ensure!(
            unused.is_none() && matches!(result, Ok(ac::Answer::Done)),
            "receipt refused"
        );
        Ok(())
    }
    // The wire ID is local to the Machine. Adoptions use their own
    // observation nonce and never issue a command with the imported ID.
    fn key(&self, id: &str, adopt: bool) -> String {
        if adopt {
            format!("adopt:{}:{id}", self.scope)
        } else {
            format!("native:{}:{id}", self.machine)
        }
    }
    fn select(&self, tx: &Transaction, id: Option<&str>, completed: bool) -> Result<Option<Row>> {
        let record = tx
            .query_row(
                "SELECT request,generation,binding,who,created,state,identity_hash FROM native_logins
             WHERE scope=?1 AND (?2 IS NULL OR request IN (?2,?4,?5)) AND (NOT ?3 OR state='completed')
             ORDER BY generation DESC LIMIT 1",
                params![self.scope, id, completed,id.map(|k|self.key(k,false)),id.map(|k|self.key(k,true))],
                |r| {
                    Ok((
                        r.get::<_,String>(0)?,
                        r.get(1)?,
                        r.get::<_, String>(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_,Option<String>>(6)?,
                    ))
                },
            )
            .optional()?;
        record
            .map(|(key, generation, text, who, created, state, hash)| {
                if state == "completed" {
                    ensure!(
                        hash.is_some_and(|s| s.len() == 64
                            && s.bytes()
                                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))),
                        "invalid receipt digest"
                    );
                }
                let binding: Binding = serde_json::from_str(&text)?;
                let wire = key
                    .rsplit(':')
                    .next()
                    .context("missing request")?
                    .to_owned();
                ensure!(
                    id.is_none_or(|original| original == wire)
                        && (key == wire || key == self.key(&wire, binding.adopted)),
                    "invalid request binding"
                );
                Ok(Row {
                    key,
                    id: wire,
                    generation,
                    binding,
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
    pub(super) fn latest_completed(&self) -> Result<Option<Row>> {
        self.db.read_with(|tx| self.select(tx, None, true))
    }
    fn current(&self, b: &Binding) -> Result<u64> {
        let row = self.latest_completed()?;
        Ok(row
            .filter(|r| r.binding.same_shared_account(b) && r.binding.fingerprint == b.fingerprint)
            .map_or(0, |r| r.generation))
    }
    pub fn check_identity(&self, hash: &str) -> Result<()> {
        self.db.read_with(|tx| {
            let same: bool = tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM native_logins
                 WHERE scope=? AND state='completed' AND identity_hash IS NOT ?)",
                params![self.scope, hash],
                |row| row.get(0),
            )?;
            ensure!(same, "subscription identity changed");
            Ok(())
        })
    }
    pub fn browser_reset(&self, pending: bool) -> Result<()> {
        self.db.write_with(|tx| {
            // Made by its first row: the release before deletes nothing for
            // good while this table is there.
            if pending {
                tx.execute_batch(include_str!("resets.sql"))?;
            } else if !tx.table_exists(None, "subscription_resets")? {
                return Ok(());
            }
            let sql = if pending {
                "INSERT OR IGNORE INTO subscription_resets(scope) VALUES(?)"
            } else {
                "DELETE FROM subscription_resets WHERE scope=?"
            };
            tx.execute(sql, [&self.scope])?;
            Ok(())
        })
    }
    pub fn reserve(
        &self,
        id: &str,
        who: &str,
        b: &Binding,
        floor: u64,
        adopt: Option<u64>,
    ) -> Result<Row> {
        self.db.write_with(|tx| {
            if protected::admits(&b.provider)
                && adopt.is_none()
                && tx.table_exists(None, "subscription_resets")?
            {
                let pending: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM subscription_resets WHERE scope=?)",
                    [&self.scope],
                    |r| r.get(0),
                )?;
                ensure!(!pending, "browser reset unconfirmed");
            }
            let last = self.select(tx, None, false)?;
            ensure!(!last.as_ref().is_some_and(Row::open), "login unconfirmed");
            let minimum = last
                .map_or(0, |r| r.generation)
                .max(floor)
                .checked_add(1)
                .filter(|&n| n <= 9007199254740991)
                .context("generation exhausted")?;
            let generation = adopt.unwrap_or(minimum);
            ensure!(
                generation >= minimum && generation <= 9007199254740991,
                "stale login"
            );
            if adopt.is_none() {
                // A version-one request had no Machine prefix.
                ensure!(
                    !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM native_logins WHERE request=?)",
                        [id],
                        |r| r.get::<_, bool>(0)
                    )?,
                    "request already used"
                );
            }
            let mut b = b.clone();
            b.adopted = adopt.is_some();
            tx.execute(
                "INSERT INTO native_logins VALUES(?,?,?,?,?,?,'sending',NULL)",
                params![
                    self.scope,
                    self.key(id, b.adopted),
                    generation,
                    serde_json::to_string(&b)?,
                    who,
                    now()
                ],
            )?;
            self.select(tx, Some(id), false)?.context("missing request")
        })
    }
    /// The completed adoption of a handover that was given back.
    pub fn forget_returned(&self, id: &str, generation: u64) -> Result<()> {
        self.db.write_with(|tx| {
            tx.execute(
                "DELETE FROM native_logins
                 WHERE scope=? AND request=? AND generation=? AND state='completed'",
                params![self.scope, self.key(id, true), generation],
            )?;
            Ok(())
        })
    }
    // An adoption only queried a profile. Its proposed generation and ID
    // were never issued by this service, so neither reserves a login slot.
    pub fn cancel_adoption(&self, row: &Row) -> Result<()> {
        ensure!(row.binding.adopted && row.open(), "inactive adoption");
        self.db.write_with(|tx| {
            let changed = tx.execute(
                "DELETE FROM native_logins
                 WHERE scope=? AND request=? AND generation=? AND who=?
                 AND state IN ('sending','sent') AND identity_hash IS NULL",
                params![self.scope, self.key(&row.id, true), row.generation, row.who],
            )?;
            ensure!(changed == 1, "adoption changed");
            Ok(())
        })
    }
    pub fn mark(&self, row: &Row, state: &str) -> Result<()> {
        self.db.write_with(|tx| {
            let changed = tx.execute(
                "UPDATE native_logins SET state=?
                 WHERE scope=? AND request=? AND state IN ('sending','sent')",
                params![state, self.scope, row.key],
            )?;
            ensure!(changed == 1, "inactive login");
            Ok(())
        })
    }
}

/// The records of an account with one sign-in. They have scopes of their own,
/// so a service that does not know the vault never takes one for a native
/// sign-in of its Machine.
impl Records {
    /// The digest of who signed in last.
    pub fn identity(&self) -> Result<Option<String>> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT identity_hash FROM native_logins
                     WHERE scope=? AND state='completed' ORDER BY generation DESC LIMIT 1",
                    [&self.scope],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }
    /// The last sign-in of the account, here or native, named the same person.
    pub fn agrees(&self, native: &str, hash: &str) -> Result<bool> {
        self.db.read_with(|tx| {
            let last: Option<String> = tx
                .query_row(
                    "SELECT identity_hash FROM native_logins
                     WHERE scope IN (?,?) AND state='completed' ORDER BY generation DESC LIMIT 1",
                    [&self.scope, native],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(last.is_none_or(|last| last == hash))
        })
    }
    // The previous native Login::begin allocates above the last attempt.
    // A failed marker carries no identity and never replaces a completed login.
    pub fn native_floor(&self, binding: &Binding, number: u64, sign_ins: &Self) -> Result<()> {
        if binding.automation_subscription() {
            return Ok(());
        }
        let key = self.key(&format!("control-back-{}", self.scope), false);
        self.db.write_with(|tx| {
            if let Some(last) = self.select(tx, None, false)? {
                // The old sign-in cannot complete once the shared account owns
                // delivery. Keep its operation closed, even after a rollback.
                if last.open() {
                    ensure!(
                        last.binding.same_shared_account(binding) && !last.binding.adopted,
                        "different native account"
                    );
                    let changed = tx.execute(
                        "UPDATE native_logins SET state='cancelled'
                         WHERE scope=? AND request=? AND state IN ('sending','sent')",
                        params![self.scope, last.key],
                    )?;
                    ensure!(changed == 1, "native login changed");
                }
                if last.generation >= number {
                    return Ok(());
                }
            }
            // Native status checks the requester even on a failed attempt.
            // No credential or identity hash is copied into this marker.
            let who = sign_ins
                .select(tx, None, true)?
                .filter(|r| r.binding.same_provider_account(binding))
                .map(|r| r.who)
                .unwrap_or_default();
            ensure!(
                tx.execute(
                    "INSERT INTO native_logins VALUES(?,?,?,?,?,?,'failed',NULL)
                 ON CONFLICT(request) DO UPDATE SET generation=excluded.generation, who=excluded.who,
                    binding=excluded.binding, created=excluded.created
                 WHERE native_logins.scope=excluded.scope AND native_logins.state='failed'",
                    params![
                        self.scope,
                        key,
                        number,
                        serde_json::to_string(binding)?,
                        who,
                        now()
                    ],
                )? == 1,
                "native login floor unavailable"
            );
            Ok(())
        })
    }
    // A removed secondary place still has its immutable route in the ledger.
    pub fn removed_floor(
        &self,
        b: &Binding,
        machine: &str,
        number: u64,
        sign_ins: &Self,
    ) -> Result<()> {
        if b.automation_subscription() {
            return Ok(());
        }
        let id = format!("{}@{machine}", b.account_id.as_str());
        let scope: String = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT scope FROM service_routes WHERE account=? AND provider=? AND machine=?",
                params![id, b.provider, machine],
                |row| row.get(0),
            )?)
        })?;
        let mut binding = b.clone();
        binding.machine = machine.to_owned();
        Self::install(self.db.clone(), &scope, machine)?.native_floor(&binding, number, sign_ins)
    }
    /// Keep `number` if it is the highest one so far.
    pub fn above(&self, b: &Binding, number: u64) -> Result<()> {
        if self.read(None)?.is_some_and(|row| row.generation >= number) {
            return Ok(());
        }
        let key = self.key(&format!("{}-{number}", self.scope.replace(':', "-")), false);
        let binding = serde_json::to_string(b)?;
        self.db.write_with(|tx| {
            tx.execute(
                "DELETE FROM native_logins WHERE scope=? AND generation<=?",
                params![self.scope, number],
            )?;
            tx.execute(
                "INSERT INTO native_logins VALUES(?,?,?,?,'',?,'failed',NULL)",
                params![self.scope, key, number, binding, now()],
            )?;
            Ok(())
        })
    }
    /// End the open key entry, if there is one. At most one row is open.
    pub fn end_entry(&self) -> Result<()> {
        self.db.write_with(|tx| {
            tx.execute(
                "UPDATE native_logins SET state='cancelled'
                 WHERE scope=? AND state IN ('sending','sent')",
                [&self.scope],
            )?;
            Ok(())
        })
    }
    pub fn finish(&self, row: &Row, hash: &str) -> Result<()> {
        self.settle(row, "completed", Some(hash))
    }
    /// Also after `finish`: the vault did not take the credential.
    pub fn fail(&self, row: &Row) -> Result<()> {
        self.settle(row, "failed", None)
    }
    fn settle(&self, row: &Row, state: &str, hash: Option<&str>) -> Result<()> {
        self.db.write_with(|tx| {
            let changed = tx.execute(
                "UPDATE native_logins SET state=?,identity_hash=? WHERE scope=? AND request=?",
                params![state, hash, self.scope, row.key],
            )?;
            ensure!(changed == 1, "unknown login");
            Ok(())
        })
    }
    /// What the Machine of `scope`, enrolled as `enrolment`, confirmed first.
    pub fn place(
        &self,
        b: &Binding,
        scope: &str,
        enrolment: &str,
        generation: u64,
        hash: &str,
    ) -> Result<()> {
        let key = self.key(&format!("at-{scope}-{generation}"), false);
        let binding = serde_json::to_string(b)?;
        self.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO native_logins VALUES(?,?,?,?,?,?,'completed',?)
                 ON CONFLICT(scope,generation) DO UPDATE SET who=excluded.who, binding=excluded.binding",
                params![self.scope, key, generation, binding, enrolment, now(), hash],
            )?;
            Ok(())
        })
    }
}

impl Records {
    pub fn uncertain(&self) -> Result<bool> {
        self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM settings_logout WHERE scope=? AND confirmed=0)",
                [&self.scope],
                |r| r.get(0),
            )?)
        })
    }
    pub fn reserve_logout(&self, generation: u64, operation: &str) -> Result<()> {
        self.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO settings_logout(scope,generation,operation) VALUES(?,?,?)",
                (&self.scope, generation, operation),
            )?;
            Ok(())
        })
    }
    pub fn confirm_logout(&self, generation: u64, operation: &str) -> Result<()> {
        self.db.write_with(|tx|{
            tx.execute("UPDATE settings_logout SET confirmed=1 WHERE scope=? AND generation=? AND operation=?",(&self.scope,generation,operation))?;
            Ok(())
        })
    }
}

impl Records {
    pub fn active(&self, b: &Binding) -> Result<u64> {
        let n = self.current(b)?;
        self.db.read_with(|tx|Ok(tx.query_row("SELECT CASE WHEN EXISTS(SELECT 1 FROM settings_logout WHERE scope=?1 AND generation=?2) THEN 0 ELSE ?2 END",(&self.scope,n),|r|r.get(0))?))
    }
}
