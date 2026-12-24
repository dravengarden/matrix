//! The catalog in the Home ledger: its rows, what a change makes of them, the
//! way there and back, and the copy that stays in the main Store. A person
//! moves it, and only once a release puts its format in use.
use crate::store::{
    policy_profiles::registry::{Selection, approved_adoption},
    preferences::rows::{Approval, Audit},
};
use anyhow::{Context as _, Result, ensure};
use rows::Rows;
use serde::{Deserialize, Serialize};

pub mod change;
pub(in crate::store) mod copy;
#[cfg(any(test, feature = "test-support"))]
pub mod observed;
pub mod place;
pub mod restored;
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

/// What a change also writes in the main Store. The ledger has it until the
/// main Store does.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owed {
    /// By operation.
    pub approvals: Vec<(String, Approval)>,
    pub audits: Vec<OwedAudit>,
    pub folders: Vec<OwedFolder>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwedAudit {
    pub operation: String,
    pub audit: Audit,
}

/// The defaults of a folder, at the revision that they make.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwedFolder {
    pub id: String,
    pub revision: i64,
    pub defaults: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    /// Of this attempt.
    pub id: String,
    pub command: Command,
    pub owed: Owed,
}

/// What an owner's actor takes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Order {
    Write(Box<Write>),
    /// The main Store has what this write owed it.
    Settled {
        write: String,
    },
    /// Changes nothing. The answer comes after every turn that was running.
    Finished,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Stored(Done),
    /// The rules or the present rows refuse it. Nothing was written.
    Refused(String),
    /// Nothing is owed any more.
    Settled,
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

/// Give the ledger the rows while the main Store goes on having the catalog,
/// to compare what both make of the same changes.
///
/// # Errors
/// When the ledger has a catalog, or cannot be written.
#[cfg(any(test, feature = "test-support"))]
pub async fn lend_for_test(
    store: &crate::store::Store,
    ledger: &crate::actor_ledger::Ledger,
) -> Result<()> {
    use crate::actor_ledger::WriteClass;
    let install = ledger.clone();
    tokio::task::spawn_blocking(move || install.install_core::<rows::CatalogTables>()).await??;
    let domain = store.main_catalog().await?;
    ledger
        .core::<rows::CatalogTables, _>(WriteClass::Control, move |tx| domain.import(tx, 0))
        .await
}
