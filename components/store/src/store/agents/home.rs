//! The catalog in the Home ledger: its rows, what a change makes of them, and
//! the import. Nothing in the product uses this yet. The main Store has the
//! catalog, and the import refuses until a release puts its format in use.
use crate::{
    actor_ledger::{Ledger, WriteClass},
    ledger_format,
    store::{
        StorageBackend, Store, observed_sql as sql, policy_profiles::registry::Selection,
        policy_profiles::registry::approved_adoption,
    },
};
use anyhow::{Context as _, Result, bail, ensure};
use rows::{CatalogTables, Cell, Domain, Rows, TABLES, Table};
use serde::{Deserialize, Serialize};
use sqlx::Row as _;
use std::path::Path;

pub mod change;
#[cfg(any(test, feature = "test-support"))]
pub mod observed;
pub mod rows;

use change::{Change, Done, Outside};

/// A command for one owner's actor.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub change: Change,
    /// The new IDs, in the order in which the caller's decision took them.
    pub ids: Vec<String>,
    /// Digest of the adoption that the caller has an approval for.
    pub approval: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Stored(Done),
    /// The rules or the present rows refuse it. Nothing was written.
    Refused(String),
}

/// What an actor has from outside its rows: only what the command carries.
struct Carried<'a> {
    owner: &'a str,
    ids: std::slice::Iter<'a, String>,
    approval: Option<&'a str>,
}

impl Outside for Carried<'_> {
    fn id(&mut self, prefix: &str) -> Result<String> {
        let id = self.ids.next().context("missing ID")?;
        ensure!(
            id.strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('-')),
            "unexpected ID"
        );
        Ok(id.clone())
    }

    fn approved(&mut self, agent: &str, expected: i64, set: &[Selection]) -> Result<()> {
        use crate::store::policy_profiles::registry::adoption_digest;
        let digest = adoption_digest(self.owner, agent, expected, set);
        ensure!(self.approval == Some(&digest), "step_up_required");
        Ok(())
    }
}

/// What the caller's decision needs. It asks for the approval where the SQL
/// tables ask for it, with the same check.
struct Caller<'a> {
    owner: &'a str,
    ids: Vec<String>,
    approval: Option<String>,
    /// What a test saw of the check, whose request is gone.
    checked: Option<bool>,
}

impl<'a> Caller<'a> {
    fn new(owner: &'a str, checked: Option<bool>) -> Self {
        Self {
            owner,
            ids: Vec::new(),
            approval: None,
            checked,
        }
    }

    fn command(self, change: Change) -> Command {
        Command {
            change,
            ids: self.ids,
            approval: self.approval,
        }
    }
}

impl Outside for Caller<'_> {
    fn id(&mut self, prefix: &str) -> Result<String> {
        let id = crate::model::short_id::mint_m(prefix);
        self.ids.push(id.clone());
        Ok(id)
    }

    fn approved(&mut self, agent: &str, expected: i64, set: &[Selection]) -> Result<()> {
        use crate::store::policy_profiles::registry::adoption_digest;
        match self.checked {
            None => approved_adoption(self.owner, agent, expected, set)?,
            Some(approved) => ensure!(approved, "step_up_required"),
        }
        self.approval = Some(adoption_digest(self.owner, agent, expected, set));
        Ok(())
    }
}

/// Decide `change` on what the caller read, and make the command for the
/// owner's actor, which decides again.
///
/// # Errors
/// When the rules, the rows or a missing approval refuse the change.
pub fn command(owner: &str, mut rows: Rows, change: Change) -> Result<(Command, Done)> {
    let mut caller = Caller::new(owner, None);
    let done = rows.decide(owner, &change, &mut caller)?;
    Ok((caller.command(change), done))
}

/// The decision of the owner's actor: its answer, and the new rows if there
/// are any to store.
#[must_use]
pub fn decide(owner: &str, before: &Rows, command: &Command) -> (Reply, Option<Rows>) {
    let mut after = before.clone();
    let mut carried = Carried {
        owner,
        ids: command.ids.iter(),
        approval: command.approval.as_deref(),
    };
    match after.decide(owner, &command.change, &mut carried) {
        Ok(done) => (Reply::Stored(done), (after != *before).then_some(after)),
        Err(error) => (Reply::Refused(error.to_string()), None),
    }
}

/// One of the tables in the main Store, as the ledger would store it.
async fn main_rows(
    store: &Store,
    table: &'static Table,
    kind: &'static str,
) -> Result<Vec<(&'static str, &'static str, Vec<Cell>)>> {
    // The booleans and numbers of both databases as text.
    let number =
        |name: &str| name == "archived" || name == "schema_version" || name.ends_with("revision");
    let columns: Vec<_> = table
        .columns
        .iter()
        .map(|(_, name)| match *name {
            "archived" => "CAST(CAST(archived AS INTEGER) AS TEXT)".into(),
            name => format!("CAST({name} AS TEXT)"),
        })
        .collect();
    let query = format!("SELECT {} FROM {}", columns.join(","), table.main(kind));
    macro_rules! read {
        ($db:expr) => {{
            let mut rows = Vec::new();
            for row in sql::query(&query).fetch_all(&$db.pool).await? {
                let mut cells = Vec::with_capacity(columns.len());
                for (index, (_, name)) in table.columns.iter().enumerate() {
                    let text: Option<String> = row.try_get(index)?;
                    cells.push(match text {
                        None => Cell::Null,
                        Some(text) if number(name) => Cell::Number(text.parse()?),
                        Some(text) => Cell::Text(text),
                    });
                }
                rows.push((table.ledger, kind, cells));
            }
            rows
        }};
    }
    Ok(match &store.backend {
        StorageBackend::Postgres(db) => read!(db),
        StorageBackend::Sqlite(db) => read!(db),
    })
}

impl Store {
    /// The catalog of all owners in the main Store.
    ///
    /// # Errors
    /// When a row cannot be read.
    pub async fn main_catalog(&self) -> Result<Domain> {
        let mut rows = Vec::new();
        for table in &TABLES {
            for &kind in table.kinds() {
                rows.extend(main_rows(self, table, kind).await?);
            }
        }
        Ok(Domain::new(rows))
    }

    /// Copy the catalog of all owners into the ledger of the open Home. Its
    /// commit decides; a failure before leaves the ledger without a catalog,
    /// and it can be repeated. Does nothing if the ledger has it. The old rows
    /// stay as they are. Refused until this release puts the format in use and
    /// the host refuses every release that cannot find the catalog there.
    ///
    /// Not a move yet: readers and writers go on with the main Store, so no
    /// product code calls this before they can be switched with it.
    ///
    /// # Errors
    /// When the import is refused or fails.
    pub async fn import_catalog(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.import_catalog_as(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The import of a later release, which writes the format.
    ///
    /// # Errors
    /// Like the import.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn import_catalog_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.import_catalog_as(home, ledger, floor, &[ledger_format::CATALOG])
            .await
    }

    async fn import_catalog_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        const FORMAT: u32 = ledger_format::CATALOG;
        ensure!(
            writes.contains(&FORMAT) && ledger_format::reader_floor(floor) >= FORMAT,
            "rollback_release_unverified"
        );
        let _barrier = self.portolan.admit().await?;
        let file = home.to_owned();
        let has_it = || {
            let file = file.clone();
            tokio::task::spawn_blocking(move || rows::ledger_has_it(&file))
        };
        if has_it().await?? {
            return Ok(());
        }
        let install = ledger.clone();
        tokio::task::spawn_blocking(move || install.install_core::<CatalogTables>()).await??;
        let failure = self.copy_catalog(ledger, floor, writes).await.err();
        match (has_it().await??, failure) {
            (true, failure) => {
                if let Some(error) = failure {
                    tracing::warn!(%error, "the catalog was imported, but the answer was lost");
                }
                Ok(())
            }
            (false, Some(error)) => Err(error),
            (false, None) => bail!("the import left no trace"),
        }
    }

    async fn copy_catalog(
        &self,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        let domain = self.main_catalog().await?;
        // The tables are read one after the other.
        ensure!(self.main_catalog().await? == domain, "the catalog changes");
        #[cfg(any(test, feature = "test-support"))]
        crate::store::preferences::faults::hit("before the ledger commit")?;
        let (floor, at_ms) = (floor.to_owned(), chrono::Utc::now().timestamp_millis());
        ledger
            .core::<CatalogTables, _>(WriteClass::Control, move |tx| {
                domain.import(tx, at_ms)?;
                ledger_format::mark_as(tx, &floor, ledger_format::CATALOG, writes)?;
                #[cfg(any(test, feature = "test-support"))]
                crate::store::preferences::faults::hit("inside the ledger commit")?;
                Ok(())
            })
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        crate::store::preferences::faults::hit("after the ledger commit")?;
        Ok(())
    }
}
