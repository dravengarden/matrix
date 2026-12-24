//! The definitions of the experiments in the Home ledger, and the way there and
//! back.
//!
//! The assignments do not move: they are written in the transaction that creates
//! the session, and belong to the session. That transaction reads the running
//! experiments from the main Store, which therefore keeps a copy of the
//! definitions. The copy follows each commit of the ledger. A session created in
//! between equals one that was created just before that commit, and a stop still
//! reaches it, because each use asks the ledger.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::types::{
    ExperimentAuditRecord, ExperimentDecisionSnapshotRecord, ExperimentLayer,
    ExperimentProposalRecord, ExperimentRecord, ExperimentRevisionRecord, ExperimentState,
    ExposureState, ProposalState, SessionExperimentAdmission, SessionExperimentAssignmentRecord,
};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{Domain, DomainPlace, Home, Place, Return, Stay},
    },
};

pub(in crate::store) struct ExperimentTables;

impl CoreTables for ExperimentTables {
    const NAME: &'static str = "experiments";
    const STEPS: &'static [&'static str] = &["
        -- Each `record` is the JSON of the record that the API shows.
        CREATE TABLE core_experiments_definitions(
            id TEXT PRIMARY KEY,
            record TEXT NOT NULL,
            -- Assignments made before this revision are fenced for good.
            fenced_below INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE core_experiments_revisions(
            experiment TEXT NOT NULL,
            revision INTEGER NOT NULL,
            record TEXT NOT NULL,
            PRIMARY KEY(experiment, revision)
        ) STRICT;
        CREATE TABLE core_experiments_proposals(
            id TEXT PRIMARY KEY,
            operation TEXT UNIQUE,
            record TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_experiments_audit(
            id INTEGER PRIMARY KEY,
            experiment TEXT NOT NULL,
            record TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_experiments_snapshots(
            id TEXT PRIMARY KEY,
            experiment TEXT NOT NULL,
            record TEXT NOT NULL
        ) STRICT;
        -- Present once this ledger, and not the main Store, has them.
        CREATE TABLE core_experiments_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            experiments INTEGER NOT NULL,
            at_ms INTEGER NOT NULL,
            -- The newest ID of an audit entry ever, also of a removed one.
            last_audit INTEGER NOT NULL
        ) STRICT;
        -- Users that are deleted. `done` is 1 once their rows are gone here.
        CREATE TABLE core_experiments_deleted(
            user TEXT PRIMARY KEY,
            done INTEGER NOT NULL
        ) STRICT;
    "];
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Definition {
    pub(super) record: ExperimentRecord,
    pub(super) fenced_below: i64,
}

impl Definition {
    /// In the main Store each assignment has its own mark.
    pub(super) const fn in_main(record: ExperimentRecord) -> Self {
        Self {
            record,
            fenced_below: 0,
        }
    }

    /// No session may use it.
    fn is_fenced(&self) -> bool {
        self.record.safety_fenced || self.record.state == ExperimentState::HaltedSafety
    }

    /// A stop fences every assignment made before it, and that stays when the
    /// experiment is allowed to run again.
    pub(super) fn fence(&self, assignment: &mut SessionExperimentAssignmentRecord) {
        if assignment.arm_id.is_some() && assignment.experiment_revision < self.fenced_below {
            assignment.exposure_state = ExposureState::Fenced;
        }
    }
}

/// Every row, in the order of its key.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::store) struct Definitions {
    pub(super) experiments: Vec<Definition>,
    pub(super) revisions: Vec<ExperimentRevisionRecord>,
    pub(super) proposals: Vec<ExperimentProposalRecord>,
    pub(super) audit: Vec<ExperimentAuditRecord>,
    /// The Evals read the log by ID, so an ID is never used again.
    pub(super) last_audit: i64,
    pub(super) snapshots: Vec<ExperimentDecisionSnapshotRecord>,
}

impl Definitions {
    pub(super) fn sorted(mut self) -> Self {
        self.experiments
            .sort_by(|a, b| a.record.id.cmp(&b.record.id));
        self.revisions
            .sort_by(|a, b| (&a.experiment_id, a.revision).cmp(&(&b.experiment_id, b.revision)));
        self.proposals
            .sort_by(|a, b| a.proposal_id.cmp(&b.proposal_id));
        self.audit.sort_by_key(|row| row.id);
        self.snapshots
            .sort_by(|a, b| a.snapshot_id.cmp(&b.snapshot_id));
        self
    }
}

impl Domain for ExperimentTables {
    const FORMAT: u32 = ledger_format::EXPERIMENTS;
    type Rows = Definitions;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.experiments
    }

    async fn read_main(store: &Store) -> Result<Definitions> {
        match &store.backend {
            StorageBackend::Postgres(db) => db.all_definitions().await,
            StorageBackend::Sqlite(db) => db.all_definitions().await,
        }
    }

    fn read(db: &Connection) -> Result<Definitions> {
        Ok(Definitions {
            experiments: definitions(db)?,
            revisions: records(
                db,
                "SELECT record FROM core_experiments_revisions ORDER BY experiment,revision",
            )?,
            proposals: records(
                db,
                "SELECT record FROM core_experiments_proposals ORDER BY id",
            )?,
            audit: records(db, "SELECT record FROM core_experiments_audit ORDER BY id")?,
            last_audit: db.query_row(
                "SELECT last_audit FROM core_experiments_moved",
                [],
                |row| row.get(0),
            )?,
            snapshots: records(
                db,
                "SELECT record FROM core_experiments_snapshots ORDER BY id",
            )?,
        })
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Definitions, at_ms: i64) -> Result<()> {
        for definition in &rows.experiments {
            put_definition(tx, definition)?;
        }
        for revision in &rows.revisions {
            add_revision(tx, revision)?;
        }
        for proposal in &rows.proposals {
            put_proposal(tx, proposal)?;
        }
        for entry in &rows.audit {
            put_audit(tx, entry)?;
        }
        for snapshot in &rows.snapshots {
            add_snapshot(tx, snapshot)?;
        }
        tx.execute(
            "INSERT INTO core_experiments_moved VALUES(1,?,?,?)",
            params![rows.experiments.len(), at_ms, rows.last_audit],
        )?;
        Ok(())
    }
}

impl Return for ExperimentTables {
    async fn write_main(store: &Store, rows: Definitions) -> Result<()> {
        match &store.backend {
            StorageBackend::Postgres(db) => db.restore_definitions(&rows).await?,
            StorageBackend::Sqlite(db) => db.restore_definitions(&rows).await?,
        }
        let mut expected = rows;
        for definition in &mut expected.experiments {
            // Now each assignment has its own mark again.
            definition.fenced_below = 0;
        }
        ensure!(
            Self::read_main(store).await? == expected,
            "the returned experiments differ"
        );
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute_batch(
            "DELETE FROM core_experiments_definitions;
             DELETE FROM core_experiments_revisions;
             DELETE FROM core_experiments_proposals;
             DELETE FROM core_experiments_audit;
             DELETE FROM core_experiments_snapshots;
             DELETE FROM core_experiments_deleted;
             DELETE FROM core_experiments_moved;",
        )?;
        Ok(())
    }
}

fn records<T: DeserializeOwned>(db: &Connection, query: &str) -> Result<Vec<T>> {
    let mut query = db.prepare(query)?;
    let texts = query.query_map([], |row| row.get::<_, String>(0))?;
    texts
        .map(|text| Ok(serde_json::from_str(&text?)?))
        .collect()
}

fn text(record: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(record)?)
}

fn definitions(db: &Connection) -> Result<Vec<Definition>> {
    let mut query =
        db.prepare("SELECT record,fenced_below FROM core_experiments_definitions ORDER BY id")?;
    let rows = query.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?;
    rows.map(|row| {
        let (record, fenced_below) = row?;
        Ok(Definition {
            record: serde_json::from_str(&record)?,
            fenced_below,
        })
    })
    .collect()
}

/// The experiments of one owner.
pub(super) fn owned(db: &Connection, owner: &str) -> Result<Vec<ExperimentRecord>> {
    let all = definitions(db)?.into_iter().map(|row| row.record);
    Ok(all.filter(|row| row.owner_user_id == owner).collect())
}

pub(super) fn definition(db: &Connection, owner: &str, id: &str) -> Result<Option<Definition>> {
    Ok(definitions(db)?
        .into_iter()
        .find(|row| row.record.id == id && row.record.owner_user_id == owner))
}

pub(super) fn put_definition(tx: &CoreTx<'_, ExperimentTables>, row: &Definition) -> Result<()> {
    tx.execute(
        "INSERT INTO core_experiments_definitions VALUES(?,?,?) ON CONFLICT(id) DO UPDATE
         SET record=excluded.record,fenced_below=excluded.fenced_below",
        params![row.record.id, text(&row.record)?, row.fenced_below],
    )?;
    Ok(())
}

pub(super) fn add_revision(
    tx: &CoreTx<'_, ExperimentTables>,
    row: &ExperimentRevisionRecord,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_experiments_revisions VALUES(?,?,?)",
        params![row.experiment_id, row.revision, text(row)?],
    )?;
    Ok(())
}

pub(super) fn proposal(db: &Connection, id: &str) -> Result<Option<ExperimentProposalRecord>> {
    let record: Option<String> = db
        .query_row(
            "SELECT record FROM core_experiments_proposals WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(record
        .map(|record| serde_json::from_str(&record))
        .transpose()?)
}

pub(super) fn proposal_of_operation(
    db: &Connection,
    operation: &str,
) -> Result<Option<ExperimentProposalRecord>> {
    let id: Option<String> = db
        .query_row(
            "SELECT id FROM core_experiments_proposals WHERE operation=?",
            [operation],
            |row| row.get(0),
        )
        .optional()?;
    id.map_or(Ok(None), |id| proposal(db, &id))
}

pub(super) fn put_proposal(
    tx: &CoreTx<'_, ExperimentTables>,
    row: &ExperimentProposalRecord,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_experiments_proposals VALUES(?,?,?) ON CONFLICT(id) DO UPDATE
         SET operation=excluded.operation,record=excluded.record",
        params![row.proposal_id, row.operation_id, text(row)?],
    )?;
    Ok(())
}

/// Store an entry under its own ID.
fn put_audit(tx: &CoreTx<'_, ExperimentTables>, row: &ExperimentAuditRecord) -> Result<()> {
    tx.execute(
        "INSERT INTO core_experiments_audit VALUES(?,?,?)",
        params![row.id, row.experiment_id, text(row)?],
    )?;
    Ok(())
}

/// Store an entry under the next ID.
pub(super) fn add_audit(
    tx: &CoreTx<'_, ExperimentTables>,
    mut row: ExperimentAuditRecord,
) -> Result<()> {
    serde_json::from_str::<Value>(&row.origin_principal_json).context("invalid principal")?;
    row.id = tx.query_row(
        "UPDATE core_experiments_moved SET last_audit=last_audit+1 RETURNING last_audit",
        [],
        |row| row.get(0),
    )?;
    put_audit(tx, &row)
}

pub(super) fn add_snapshot(
    tx: &CoreTx<'_, ExperimentTables>,
    row: &ExperimentDecisionSnapshotRecord,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_experiments_snapshots VALUES(?,?,?)",
        params![row.snapshot_id, row.experiment_id, text(row)?],
    )?;
    Ok(())
}

/// The reads of the definitions, as in the main Store.
impl Home {
    pub(super) async fn definition(
        self: &Arc<Self>,
        owner: &str,
        id: &str,
    ) -> Result<Option<Definition>> {
        let (owner, id) = (owner.to_owned(), id.to_owned());
        self.read::<ExperimentTables, _>(move |db| definition(db, &owner, &id))
            .await
    }

    /// Every definition by its ID.
    pub(super) async fn definitions(self: &Arc<Self>) -> Result<BTreeMap<String, Definition>> {
        let all = self.read::<ExperimentTables, _>(definitions).await?;
        Ok(all
            .into_iter()
            .map(|row| (row.record.id.clone(), row))
            .collect())
    }

    pub(super) async fn revision(
        self: &Arc<Self>,
        owner: &str,
        id: &str,
        revision: i64,
    ) -> Result<Option<ExperimentRevisionRecord>> {
        let (owner, id) = (owner.to_owned(), id.to_owned());
        self.read::<ExperimentTables, _>(move |db| {
            if definition(db, &owner, &id)?.is_none() {
                return Ok(None);
            }
            let record: Option<String> = db
                .query_row(
                    "SELECT record FROM core_experiments_revisions WHERE experiment=? AND revision=?",
                    params![id, revision],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(record
                .map(|record| serde_json::from_str(&record))
                .transpose()?)
        })
        .await
    }

    /// Newest change first.
    pub(super) async fn experiments(
        self: &Arc<Self>,
        owner: Option<&str>,
        state: Option<ExperimentState>,
        layer: Option<ExperimentLayer>,
    ) -> Result<Vec<ExperimentRecord>> {
        let mut rows: Vec<_> = self
            .definitions()
            .await?
            .into_values()
            .map(|row| row.record)
            .filter(|row| owner.is_none_or(|owner| row.owner_user_id == owner))
            .filter(|row| state.is_none_or(|state| row.state == state))
            .filter(|row| layer.is_none_or(|layer| row.layer == layer))
            .collect();
        // Stable: equal times stay in the order of the ID.
        rows.sort_by_key(|row| std::cmp::Reverse(row.updated_at_ms));
        Ok(rows)
    }

    pub(super) async fn audit(
        self: &Arc<Self>,
        owner: &str,
        id: &str,
    ) -> Result<Vec<ExperimentAuditRecord>> {
        let (owner, id) = (owner.to_owned(), id.to_owned());
        self.read::<ExperimentTables, _>(move |db| {
            if definition(db, &owner, &id)?.is_none() {
                return Ok(Vec::new());
            }
            let mut rows: Vec<ExperimentAuditRecord> =
                records(db, "SELECT record FROM core_experiments_audit ORDER BY id")?;
            rows.retain(|row| row.experiment_id == id);
            rows.sort_by_key(|row| std::cmp::Reverse((row.ts_ms, row.id)));
            Ok(rows)
        })
        .await
    }

    /// The audit entries after an ID, for the Evals.
    pub(in crate::store) async fn audit_after(
        self: &Arc<Self>,
        after: i64,
        limit: i64,
    ) -> Result<Vec<ExperimentAuditRecord>> {
        self.read::<ExperimentTables, _>(move |db| {
            let mut query = db.prepare(
                "SELECT record FROM core_experiments_audit WHERE id>? ORDER BY id LIMIT ?",
            )?;
            let texts = query.query_map([after, limit], |row| row.get::<_, String>(0))?;
            texts
                .map(|text| Ok(serde_json::from_str(&text?)?))
                .collect()
        })
        .await
    }

    pub(super) async fn proposals(
        self: &Arc<Self>,
        owner: &str,
        id: Option<&str>,
        state: Option<ProposalState>,
    ) -> Result<Vec<ExperimentProposalRecord>> {
        let mut rows: Vec<ExperimentProposalRecord> = self
            .read::<ExperimentTables, _>(|db| {
                records(
                    db,
                    "SELECT record FROM core_experiments_proposals ORDER BY id",
                )
            })
            .await?;
        rows.retain(|row| {
            row.owner_user_id == owner
                && id.is_none_or(|id| row.experiment_id == id)
                && state.is_none_or(|state| row.state == state)
        });
        rows.sort_by_key(|row| std::cmp::Reverse(row.created_at_ms));
        Ok(rows)
    }

    pub(super) async fn snapshots(
        self: &Arc<Self>,
        id: &str,
        owner_hash: &str,
    ) -> Result<Vec<ExperimentDecisionSnapshotRecord>> {
        let mut rows: Vec<ExperimentDecisionSnapshotRecord> = self
            .read::<ExperimentTables, _>(|db| {
                records(
                    db,
                    "SELECT record FROM core_experiments_snapshots ORDER BY id",
                )
            })
            .await?;
        rows.retain(|row| row.experiment_id == id && row.owner_user_hash == owner_hash);
        rows.sort_by_key(|row| std::cmp::Reverse(row.created_at_ms));
        Ok(rows)
    }

    /// Set the fence of each assignment from its experiment. Read the
    /// assignments first: then a stop before this read always counts.
    pub(super) async fn fenced(
        self: &Arc<Self>,
        mut assignments: Vec<SessionExperimentAssignmentRecord>,
    ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
        if assignments.is_empty() {
            return Ok(assignments);
        }
        let definitions = self.definitions().await?;
        for assignment in &mut assignments {
            find(&definitions, assignment)?.fence(assignment);
        }
        Ok(assignments)
    }

    /// The experiments that fence a session in `layer`, with what they fence.
    pub(super) async fn fences(
        self: &Arc<Self>,
        assignments: &[SessionExperimentAssignmentRecord],
        layer: ExperimentLayer,
    ) -> Result<Vec<(String, Option<String>)>> {
        let definitions = self.definitions().await?;
        let mut fences = Vec::new();
        for assignment in in_layer(assignments, layer) {
            let definition = find(&definitions, assignment)?;
            let mut assignment = assignment.clone();
            definition.fence(&mut assignment);
            if definition.is_fenced() || assignment.exposure_state == ExposureState::Fenced {
                let capability = definition.record.fenced_capability_json.clone();
                fences.push((assignment.experiment_id, capability));
            }
        }
        Ok(fences)
    }

    pub(super) async fn admission(
        self: &Arc<Self>,
        assignments: &[SessionExperimentAssignmentRecord],
        layer: ExperimentLayer,
    ) -> Result<SessionExperimentAdmission> {
        if !self.fences(assignments, layer).await?.is_empty() {
            return Ok(SessionExperimentAdmission::Fenced);
        }
        // They come oldest first.
        Ok(in_layer(assignments, layer)
            .last()
            .map_or(SessionExperimentAdmission::Unassigned, |assignment| {
                SessionExperimentAdmission::Active(assignment.clone())
            }))
    }
}

fn in_layer(
    assignments: &[SessionExperimentAssignmentRecord],
    layer: ExperimentLayer,
) -> impl Iterator<Item = &SessionExperimentAssignmentRecord> {
    assignments
        .iter()
        .filter(move |row| row.layer == layer && row.arm_id.is_some())
}

/// The main Store has the assignment, so an unknown experiment is damage.
fn find<'a>(
    definitions: &'a BTreeMap<String, Definition>,
    assignment: &SessionExperimentAssignmentRecord,
) -> Result<&'a Definition> {
    definitions
        .get(&assignment.experiment_id)
        .with_context(|| format!("unknown experiment {}", assignment.experiment_id))
}

impl Store {
    /// Where the definitions are now. Hold it until the answer is complete.
    pub(super) async fn experiments_place(&self) -> Result<Stay<'_>> {
        let place = self.stay::<ExperimentTables>().await?;
        if place.home().is_none() {
            // Another process may have moved them.
            self.still_in_main::<ExperimentTables>().await?;
        }
        Ok(place)
    }

    /// Bring the copy in the main Store up to date, and there the fences of the
    /// assignments. The copy only decides which experiments a new session joins,
    /// and what a start knows without the ledger, so the change itself has succeeded
    /// already. A failure is repaired by the next change, or by the next start.
    pub(super) async fn copy_definitions(&self, home: &Arc<Home>) {
        let copied = async {
            self.settle_deletions(home).await?;
            let rows: Vec<_> = home.definitions().await?.into_values().collect();
            match &self.backend {
                StorageBackend::Postgres(db) => db.copy_definitions(&rows).await,
                StorageBackend::Sqlite(db) => db.copy_definitions(&rows).await,
            }
        };
        if let Err(error) = copied.await {
            tracing::error!(
                error = format!("{error:#}"),
                "new sessions do not see the last change of an experiment yet"
            );
        }
    }

    /// Find out where the definitions are, before anything reads them. `home`
    /// is the state directory of the configured Home.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_experiments(&self, home: Option<PathBuf>) -> Result<()> {
        self.locate_domain::<ExperimentTables>(home).await
    }

    pub async fn definitions_place(&self) -> DomainPlace {
        self.place_of::<ExperimentTables>().await
    }

    /// Give definitions that are in the ledger the open Home.
    ///
    /// # Errors
    /// When they are lost.
    pub async fn connect_experiments(&self, ledger: &Ledger) -> Result<()> {
        self.connect_domain::<ExperimentTables>(ledger).await?;
        let place = self.stay::<ExperimentTables>().await?;
        if let Some(home) = place.home() {
            self.copy_definitions(home).await;
        }
        Ok(())
    }

    /// Move the definitions into the ledger.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow
    /// it. A failure leaves them in the main Store. While an experiment runs, they stay.
    pub async fn move_experiments(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        let running = self.list_running_experiments_all_owners().await?;
        if let Some(experiment) = running.first() {
            bail!(
                "the experiment {} is running; pause it first",
                experiment.id
            );
        }
        self.move_domain::<ExperimentTables>(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_experiments`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_experiments_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_domain::<ExperimentTables>(home, ledger, floor, &[ledger_format::EXPERIMENTS])
            .await
    }

    /// Move the definitions back into the main Store, with all changes since.
    ///
    /// # Errors
    /// A failure leaves them where the next start finds them.
    pub async fn return_experiments(&self, ledger: &Ledger) -> Result<()> {
        if let Some(home) = self.stay::<ExperimentTables>().await?.home() {
            // The main Store takes no experiment of a user who is gone.
            self.settle_deletions(home).await?;
        }
        self.return_domain::<ExperimentTables>(ledger).await
    }
}
