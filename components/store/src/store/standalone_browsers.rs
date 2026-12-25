//! Standalone Machine browsers (chg-9c8gx3): owner-created general-purpose
//! browsers that belong to no Provider account, browser share or legacy
//! card. The Machine keys each one by `browser_key(owner, browser_id)`, a
//! deterministic version 8 UUID under its own domain separator, so it never
//! equals a registry identity, a share key or a legacy card key. The key is
//! never stored or shown to clients; nothing in the Provider account tables
//! refers to a standalone browser, and nothing here refers to an account.
//!
//! Every owner mutation (create, update, delete) is serialized per owner,
//! revision-checked where it names a row, and recorded with an operation
//! receipt in the same transaction: a replay with the same request hash
//! answers the stored result, a different one is `operation_reused`.
use super::{
    StorageBackend, Store,
    ledger_place::from_place,
    tasks::{TaskTables, browsers as rows, steps::Change},
};
use crate::provider_account::ProviderAccountId;
use crate::store::observed_sql as sql;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest as _;

const KEY_DOMAIN: &[u8] = b"cowboy-standalone-browser-v1\0";
const REVOKE_DOMAIN: &[u8] = b"cowboy-standalone-browser-revoke-v1\0";
/// Standalone browsers per owner, deleting ones included.
pub const MAX_BROWSERS: usize = 8;
/// How long an operation receipt answers a replay.
pub const RECEIPT_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// The Machine browser key of `owner`'s standalone browser `browser_id`.
pub fn browser_key(owner: &str, browser_id: &str) -> ProviderAccountId {
    let mut hasher = sha2::Sha256::new();
    hasher.update(KEY_DOMAIN);
    hasher.update(owner.as_bytes());
    hasher.update([0]);
    hasher.update(browser_id.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // RFC 9562 version 8 (custom) with the RFC variant.
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    ProviderAccountId::try_from(uuid::Uuid::from_bytes(bytes).hyphenated().to_string())
        .expect("canonical lowercase UUID")
}

/// The Machine revoke operation id of a deletion that began at
/// `deleting_ms`: never a client operation id or a reset request id, so no
/// other receipt can pass as evidence of this revocation.
pub fn revoke_operation_id(owner: &str, browser_id: &str, deleting_ms: i64) -> String {
    let mut input = REVOKE_DOMAIN.to_vec();
    input.extend_from_slice(owner.as_bytes());
    input.push(0);
    input.extend_from_slice(browser_id.as_bytes());
    input.push(0);
    input.extend_from_slice(deleting_ms.to_string().as_bytes());
    format!("sbrv-{}", &crate::digest::hex_sha256(&input)[..16])
}

/// A standalone browser id: `brw-` and six Crockford Base32 characters.
pub fn browser_id_valid(id: &str) -> bool {
    crate::model::short_id::is_prefixed_crockford(id, "brw", crate::model::short_id::TIER_S)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StandaloneBrowser {
    pub browser_id: String,
    pub label: String,
    pub machine_id: String,
    pub instance_id: String,
    pub start_url: Option<String>,
    pub start_navigation_ms: Option<i64>,
    pub folder_id: Option<String>,
    pub position: i64,
    pub profile_revision: u64,
    pub pending_reset_request_id: Option<String>,
    pub pending_reset_expected_revision: Option<u64>,
    pub created_ms: i64,
    pub revision: u64,
    pub deleting_ms: Option<i64>,
    pub revoke_operation_id: Option<String>,
}

impl StandaloneBrowser {
    pub fn deleting(&self) -> bool {
        self.deleting_ms.is_some()
    }

    /// Rename or move it. It keeps its revision; the caller raises that.
    pub fn change(&mut self, update: &Update) -> std::result::Result<(), &'static str> {
        if self.deleting() {
            return Err("browser_deleting");
        }
        if let Some(label) = &update.label {
            self.label.clone_from(label);
        }
        if let Some(folder) = &update.folder_id {
            self.folder_id.clone_from(folder);
        }
        if let Some(position) = update.position {
            self.position = position;
        }
        Ok(())
    }

    /// A deletion that has begun goes on as it is.
    pub fn begin_delete(&mut self, owner: &str, now_ms: i64) {
        if !self.deleting() {
            self.deleting_ms = Some(now_ms);
            self.revoke_operation_id = Some(revoke_operation_id(owner, &self.browser_id, now_ms));
        }
    }
}

/// What an owner creates.
#[derive(Clone, Debug)]
pub struct NewBrowser {
    pub browser_id: String,
    pub label: String,
    pub machine_id: String,
    pub instance_id: String,
    pub start_url: Option<String>,
    pub folder_id: Option<String>,
    pub position: i64,
}

impl NewBrowser {
    pub fn row(&self, now_ms: i64) -> StandaloneBrowser {
        StandaloneBrowser {
            browser_id: self.browser_id.clone(),
            label: self.label.clone(),
            machine_id: self.machine_id.clone(),
            instance_id: self.instance_id.clone(),
            start_url: self.start_url.clone(),
            start_navigation_ms: None,
            folder_id: self.folder_id.clone(),
            position: self.position,
            profile_revision: 0,
            pending_reset_request_id: None,
            pending_reset_expected_revision: None,
            created_ms: now_ms,
            revision: 1,
            deleting_ms: None,
            revoke_operation_id: None,
        }
    }
}

/// A rename or move. `None` leaves a field unchanged; `Some(None)` clears
/// the folder (top level).
#[derive(Clone, Debug, Default)]
pub struct Update {
    pub label: Option<String>,
    pub folder_id: Option<Option<String>>,
    pub position: Option<i64>,
}

/// The outcome of an owner mutation.
#[derive(Clone, Debug, PartialEq)]
pub enum Mutated {
    /// Applied now, or replayed from its receipt: the stored result.
    Done(Value),
    /// Refused without effect.
    Refused(&'static str),
    /// The row's revision differs from the expected one: the current row.
    Conflict(StandaloneBrowser),
}

type Row = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    i64,
    i64,
    Option<String>,
    Option<i64>,
    i64,
    i64,
    Option<i64>,
    Option<String>,
);

const COLUMNS: &str = "browser_id,label,machine_id,instance_id,start_url,start_navigation_ms,folder_id,position,profile_revision,pending_reset_request_id,pending_reset_expected_revision,created_ms,revision,deleting_ms,revoke_operation_id";

fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn decode(row: Row) -> StandaloneBrowser {
    StandaloneBrowser {
        browser_id: row.0,
        label: row.1,
        machine_id: row.2,
        instance_id: row.3,
        start_url: row.4,
        start_navigation_ms: row.5,
        folder_id: row.6,
        position: row.7,
        profile_revision: unsigned(row.8),
        pending_reset_request_id: row.9,
        pending_reset_expected_revision: row.10.map(unsigned),
        created_ms: row.11,
        revision: unsigned(row.12),
        deleting_ms: row.13,
        revoke_operation_id: row.14,
    }
}

/// The JSON a mutation answers and its receipt stores.
pub fn row_value(row: &StandaloneBrowser) -> Value {
    serde_json::to_value(row).unwrap_or(Value::Null)
}

impl Store {
    /// The owner's standalone browsers, in creation order.
    pub async fn standalone_browsers(&self, owner: &str) -> Result<Vec<StandaloneBrowser>> {
        let of = owner.to_owned();
        from_place!(
            self,
            TaskTables,
            self.browsers_in_main(owner).await,
            move |db| rows::of_owner(db, &of)
        )
    }

    pub(in crate::store) async fn browsers_in_main(
        &self,
        owner: &str,
    ) -> Result<Vec<StandaloneBrowser>> {
        let query = format!(
            "SELECT {COLUMNS} FROM standalone_browsers WHERE owner_user_id=$1 ORDER BY created_ms,browser_id"
        );
        macro_rules! read {
            ($db:expr) => {
                sql::query_as::<_, Row>(&query)
                    .bind(owner)
                    .fetch_all(&$db.pool)
                    .await?
            };
        }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        Ok(rows.into_iter().map(decode).collect())
    }

    pub async fn standalone_browser(
        &self,
        owner: &str,
        browser_id: &str,
    ) -> Result<Option<StandaloneBrowser>> {
        let of = (owner.to_owned(), browser_id.to_owned());
        from_place!(
            self,
            TaskTables,
            self.browser_in_main(owner, browser_id).await,
            move |db| rows::one(db, &of.0, &of.1)
        )
    }

    pub(in crate::store) async fn browser_in_main(
        &self,
        owner: &str,
        browser_id: &str,
    ) -> Result<Option<StandaloneBrowser>> {
        let query = format!(
            "SELECT {COLUMNS} FROM standalone_browsers WHERE owner_user_id=$1 AND browser_id=$2"
        );
        macro_rules! read {
            ($db:expr) => {
                sql::query_as::<_, Row>(&query)
                    .bind(owner)
                    .bind(browser_id)
                    .fetch_optional(&$db.pool)
                    .await?
            };
        }
        let row = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        Ok(row.map(decode))
    }

    /// Every standalone browser placed on `machine_id`, across owners:
    /// `(owner, browser_id)`. Reconnect inventory and reconciliation.
    pub async fn standalone_browsers_on_machine(
        &self,
        machine_id: &str,
    ) -> Result<Vec<(String, String)>> {
        let machine = machine_id.to_owned();
        from_place!(
            self,
            TaskTables,
            self.browsers_on_machine_in_main(machine_id).await,
            move |db| rows::on_machine(db, &machine)
        )
    }

    pub(in crate::store) async fn browsers_on_machine_in_main(
        &self,
        machine_id: &str,
    ) -> Result<Vec<(String, String)>> {
        macro_rules! read { ($db:expr) => {
            sql::query_as::<_, (String, String)>("SELECT owner_user_id,browser_id FROM standalone_browsers WHERE machine_id=$1 ORDER BY owner_user_id,browser_id")
                .bind(machine_id).fetch_all(&$db.pool).await?
        }; }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        })
    }

    /// Every browser key placed on `machine_id`, `(owner, key)`: account and
    /// share placements, then standalone browsers (reconnect inventory).
    pub async fn browser_inventory_on_machine(
        &self,
        machine_id: &str,
    ) -> Result<Vec<(String, ProviderAccountId)>> {
        let mut keys = self.browser_placements_on_machine(machine_id).await?;
        for (owner, browser_id) in self.standalone_browsers_on_machine(machine_id).await? {
            let key = browser_key(&owner, &browser_id);
            keys.push((owner, key));
        }
        Ok(keys)
    }

    /// Browsers with unfinished owner work (a deletion or a Clear data
    /// request), across owners: `(owner, browser_id)`.
    pub async fn standalone_browsers_pending(&self) -> Result<Vec<(String, String)>> {
        from_place!(
            self,
            TaskTables,
            self.browsers_pending_in_main().await,
            rows::pending
        )
    }

    pub(in crate::store) async fn browsers_pending_in_main(&self) -> Result<Vec<(String, String)>> {
        macro_rules! read { ($db:expr) => {
            sql::query_as::<_, (String, String)>("SELECT owner_user_id,browser_id FROM standalone_browsers WHERE deleting_ms IS NOT NULL OR pending_reset_request_id IS NOT NULL ORDER BY owner_user_id,browser_id")
                .fetch_all(&$db.pool).await?
        }; }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        })
    }

    /// Create a browser under the owner's serialization, the per-owner
    /// limit and the operation receipt.
    pub async fn create_standalone_browser(
        &self,
        owner: &str,
        (operation_id, request_hash): (&str, &str),
        new: &NewBrowser,
        now_ms: i64,
    ) -> Result<Mutated> {
        let moved = self.create_moved_browser(owner, (operation_id, request_hash), new);
        if let Some(answer) = moved.await? {
            return Ok(answer);
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        let row = new.row(now_ms);
        let result = row_value(&row);
        macro_rules! receipt { ($tx:expr) => {{
            sql::query("DELETE FROM standalone_browser_operations WHERE owner_user_id=$1 AND created_ms<$2")
                .bind(owner).bind(now_ms.saturating_sub(RECEIPT_RETENTION_MS)).execute(&mut *$tx).await?;
            let old: Option<(String, String)> = sql::query_as("SELECT request_hash,result FROM standalone_browser_operations WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation_id).fetch_optional(&mut *$tx).await?;
            old.map(|(hash, stored)| if hash == request_hash {
                Mutated::Done(serde_json::from_str(&stored).unwrap_or(Value::Null))
            } else {
                Mutated::Refused("operation_reused")
            })
        }} }
        macro_rules! record { ($tx:expr, $result:expr) => {{
            sql::query("INSERT INTO standalone_browser_operations (owner_user_id,operation_id,request_hash,result,created_ms) VALUES ($1,$2,$3,$4,$5)")
                .bind(owner).bind(operation_id).bind(request_hash).bind(serde_json::to_string($result)?).bind(now_ms)
                .execute(&mut *$tx).await?;
        }} }
        macro_rules! write { ($tx:expr) => {{
            let mut tx = $tx;
            if let Some(done) = receipt!(tx) { return Ok(done); }
            let count: i64 = sql::query_scalar("SELECT COUNT(*) FROM standalone_browsers WHERE owner_user_id=$1")
                .bind(owner).fetch_one(&mut *tx).await?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_BROWSERS {
                return Ok(Mutated::Refused("browser_limit"));
            }
            sql::query("INSERT INTO standalone_browsers (owner_user_id,browser_id,label,machine_id,instance_id,start_url,folder_id,position,profile_revision,created_ms,revision) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,0,$9,1)")
                .bind(owner).bind(&row.browser_id).bind(&row.label).bind(&row.machine_id).bind(&row.instance_id)
                .bind(&row.start_url).bind(&row.folder_id).bind(row.position).bind(now_ms)
                .execute(&mut *tx).await?;
            record!(tx, &result);
            sql::commit(tx).await?;
        }} }
        match &self.backend {
            StorageBackend::Postgres(db) => write!(pg_owner_tx(&db.pool, owner).await?),
            StorageBackend::Sqlite(db) => {
                write!(sql::immediate(&db.pool, "standalone_browsers").await?);
            }
        }
        Ok(Mutated::Done(result))
    }

    /// Rename or move a browser that is not being deleted, at the expected
    /// revision.
    pub async fn update_standalone_browser(
        &self,
        owner: &str,
        (operation_id, request_hash): (&str, &str),
        (browser_id, expected_revision): (&str, u64),
        update: &Update,
        now_ms: i64,
    ) -> Result<Mutated> {
        let moved = self.update_moved_browser(
            owner,
            (operation_id, request_hash),
            (browser_id, expected_revision),
            update,
        );
        if let Some(answer) = moved.await? {
            return Ok(answer);
        }
        self.mutate_row(
            owner,
            (operation_id, request_hash),
            (browser_id, expected_revision),
            now_ms,
            |row| row.change(update),
        )
        .await
    }

    /// Raise the deletion fence at the expected revision. A browser already
    /// being deleted answers its current row (the deletion continues).
    pub async fn begin_standalone_browser_delete(
        &self,
        owner: &str,
        (operation_id, request_hash): (&str, &str),
        (browser_id, expected_revision): (&str, u64),
        now_ms: i64,
    ) -> Result<Mutated> {
        let moved = self.delete_moved_browser(
            owner,
            (operation_id, request_hash),
            (browser_id, expected_revision),
        );
        if let Some(answer) = moved.await? {
            return Ok(answer);
        }
        self.mutate_row(
            owner,
            (operation_id, request_hash),
            (browser_id, expected_revision),
            now_ms,
            |row| {
                row.begin_delete(owner, now_ms);
                Ok(())
            },
        )
        .await
    }

    async fn mutate_row(
        &self,
        owner: &str,
        (operation_id, request_hash): (&str, &str),
        (browser_id, expected_revision): (&str, u64),
        now_ms: i64,
        change: impl FnOnce(&mut StandaloneBrowser) -> std::result::Result<(), &'static str>,
    ) -> Result<Mutated> {
        let _here = self.change_in_main::<TaskTables>().await?;
        let select = format!(
            "SELECT {COLUMNS} FROM standalone_browsers WHERE owner_user_id=$1 AND browser_id=$2"
        );
        macro_rules! write { ($tx:expr) => {{
            let mut tx = $tx;
            sql::query("DELETE FROM standalone_browser_operations WHERE owner_user_id=$1 AND created_ms<$2")
                .bind(owner).bind(now_ms.saturating_sub(RECEIPT_RETENTION_MS)).execute(&mut *tx).await?;
            let old: Option<(String, String)> = sql::query_as("SELECT request_hash,result FROM standalone_browser_operations WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation_id).fetch_optional(&mut *tx).await?;
            if let Some((hash, stored)) = old {
                return Ok(if hash == request_hash {
                    Mutated::Done(serde_json::from_str(&stored).unwrap_or(Value::Null))
                } else {
                    Mutated::Refused("operation_reused")
                });
            }
            let Some(row) = sql::query_as::<_, Row>(&select).bind(owner).bind(browser_id)
                .fetch_optional(&mut *tx).await? else {
                return Ok(Mutated::Refused("browser_not_found"));
            };
            let mut row = decode(row);
            if row.revision != expected_revision {
                return Ok(Mutated::Conflict(row));
            }
            if let Err(code) = change(&mut row) {
                return Ok(Mutated::Refused(code));
            }
            row.revision = row.revision.saturating_add(1);
            sql::query("UPDATE standalone_browsers SET label=$3,folder_id=$4,position=$5,revision=$6,deleting_ms=$7,revoke_operation_id=$8 WHERE owner_user_id=$1 AND browser_id=$2")
                .bind(owner).bind(browser_id).bind(&row.label).bind(&row.folder_id).bind(row.position)
                .bind(signed(row.revision)).bind(row.deleting_ms).bind(&row.revoke_operation_id)
                .execute(&mut *tx).await?;
            let result = row_value(&row);
            sql::query("INSERT INTO standalone_browser_operations (owner_user_id,operation_id,request_hash,result,created_ms) VALUES ($1,$2,$3,$4,$5)")
                .bind(owner).bind(operation_id).bind(request_hash).bind(serde_json::to_string(&result)?).bind(now_ms)
                .execute(&mut *tx).await?;
            sql::commit(tx).await?;
            Ok(Mutated::Done(result))
        }} }
        match &self.backend {
            StorageBackend::Postgres(db) => write!(pg_owner_tx(&db.pool, owner).await?),
            StorageBackend::Sqlite(db) => {
                write!(sql::immediate(&db.pool, "standalone_browsers").await?)
            }
        }
    }

    /// Remove a deleted browser once the Machine confirmed the revocation
    /// named by `revoke_operation_id`. A row whose fence changed is kept.
    pub async fn finish_standalone_browser_delete(
        &self,
        owner: &str,
        browser_id: &str,
        revoke_operation_id: &str,
    ) -> Result<bool> {
        let change = Change::Deleted {
            revoke_operation: revoke_operation_id.into(),
        };
        if let Some(this) = self.told_moved_browser(owner, browser_id, change).await? {
            return Ok(this);
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        macro_rules! write { ($db:expr) => {
            sql::query("DELETE FROM standalone_browsers WHERE owner_user_id=$1 AND browser_id=$2 AND deleting_ms IS NOT NULL AND revoke_operation_id=$3")
                .bind(owner).bind(browser_id).bind(revoke_operation_id).execute(&$db.pool).await?
        }; }
        let done = match &self.backend {
            StorageBackend::Postgres(db) => write!(db).rows_affected(),
            StorageBackend::Sqlite(db) => write!(db).rows_affected(),
        };
        Ok(done == 1)
    }

    /// Persist a Clear data request before it is dispatched. Refused while
    /// another request is pending (`browser_busy`) or the browser is being
    /// deleted. Answers the pending request (this one, or the one already
    /// recorded under the same id).
    pub async fn begin_standalone_browser_reset(
        &self,
        owner: &str,
        browser_id: &str,
        (request_id, expected_revision): (&str, u64),
    ) -> Result<std::result::Result<StandaloneBrowser, &'static str>> {
        let request = (request_id, expected_revision);
        let moved = self.reset_moved_browser(owner, browser_id, request);
        if let Some(answer) = moved.await? {
            return Ok(answer);
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        macro_rules! write { ($db:expr) => {
            sql::query("UPDATE standalone_browsers SET pending_reset_request_id=$3,pending_reset_expected_revision=$4 WHERE owner_user_id=$1 AND browser_id=$2 AND deleting_ms IS NULL AND pending_reset_request_id IS NULL")
                .bind(owner).bind(browser_id).bind(request_id).bind(signed(expected_revision))
                .execute(&$db.pool).await?
        }; }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                write!(db);
            }
            StorageBackend::Sqlite(db) => {
                write!(db);
            }
        }
        let Some(row) = self.browser_in_main(owner, browser_id).await? else {
            return Ok(Err("browser_not_found"));
        };
        if row.deleting() {
            return Ok(Err("browser_deleting"));
        }
        if row.pending_reset_request_id.as_deref() != Some(request_id) {
            return Ok(Err("browser_busy"));
        }
        Ok(Ok(row))
    }

    /// Settle the pending Clear data request `request_id` (only that one),
    /// recording the profile revision the Machine reported.
    pub async fn settle_standalone_browser_reset(
        &self,
        owner: &str,
        browser_id: &str,
        request_id: &str,
        profile_revision: Option<u64>,
    ) -> Result<()> {
        let change = Change::ResetSettled {
            request: request_id.into(),
            profile_revision,
        };
        let moved = self.told_moved_browser(owner, browser_id, change);
        if moved.await?.is_some() {
            return Ok(());
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        macro_rules! write { ($db:expr) => {
            sql::query("UPDATE standalone_browsers SET pending_reset_request_id=NULL,pending_reset_expected_revision=NULL,profile_revision=COALESCE($4,profile_revision) WHERE owner_user_id=$1 AND browser_id=$2 AND pending_reset_request_id=$3")
                .bind(owner).bind(browser_id).bind(request_id).bind(profile_revision.map(signed))
                .execute(&$db.pool).await?
        }; }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                write!(db);
            }
            StorageBackend::Sqlite(db) => {
                write!(db);
            }
        }
        Ok(())
    }

    pub async fn record_standalone_profile_revision(
        &self,
        owner: &str,
        browser_id: &str,
        profile_revision: u64,
    ) -> Result<()> {
        let change = Change::Profile {
            revision: profile_revision,
        };
        let moved = self.told_moved_browser(owner, browser_id, change);
        if moved.await?.is_some() {
            return Ok(());
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        macro_rules! write { ($db:expr) => {
            sql::query("UPDATE standalone_browsers SET profile_revision=$3 WHERE owner_user_id=$1 AND browser_id=$2")
                .bind(owner).bind(browser_id).bind(signed(profile_revision))
                .execute(&$db.pool).await?
        }; }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                write!(db);
            }
            StorageBackend::Sqlite(db) => {
                write!(db);
            }
        }
        Ok(())
    }

    /// Durably claim the start page's single navigation: true only for the
    /// one caller that set the claim on a live browser.
    pub async fn claim_standalone_start_navigation(
        &self,
        owner: &str,
        browser_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let moved = self.told_moved_browser(owner, browser_id, Change::ClaimStart);
        if let Some(first) = moved.await? {
            return Ok(first);
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        macro_rules! write { ($db:expr) => {
            sql::query("UPDATE standalone_browsers SET start_navigation_ms=$3 WHERE owner_user_id=$1 AND browser_id=$2 AND start_url IS NOT NULL AND start_navigation_ms IS NULL AND deleting_ms IS NULL")
                .bind(owner).bind(browser_id).bind(now_ms).execute(&$db.pool).await?
        }; }
        let claimed = match &self.backend {
            StorageBackend::Postgres(db) => write!(db).rows_affected(),
            StorageBackend::Sqlite(db) => write!(db).rows_affected(),
        };
        Ok(claimed == 1)
    }
}

/// A PostgreSQL transaction holding the owner's standalone browser lock
/// until it ends, so the per-owner limit and receipts are read under it.
/// (SQLite serializes through `BEGIN IMMEDIATE`.)
async fn pg_owner_tx(
    pool: &::sqlx::PgPool,
    owner: &str,
) -> Result<::sqlx::Transaction<'static, ::sqlx::Postgres>> {
    let mut tx = sql::begin(pool).await?;
    sql::query("SELECT pg_advisory_xact_lock(hashtextextended('standalone_browsers:' || $1, 0))")
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

#[cfg(test)]
#[path = "standalone_browsers_tests.rs"]
mod tests;
