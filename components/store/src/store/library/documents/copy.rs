//! All drafts as rows, to move them from the main Store into the ledger.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, ensure};
use rusqlite::params;
use serde::Serialize;

use super::{
    LibraryTables, Origin, Stored, head_of, json, legacy_stored, put, put_version, stored,
    tombstone,
};
use crate::{
    actor_ledger::{Connection, CoreTx},
    store::{
        StorageBackend, Store,
        draft_documents::{DraftDocument, DraftTombstone},
        observed_sql as sql,
    },
};

/// Owner and ID.
type Key = (String, String);

/// Every draft, with all that belongs to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Drafts {
    documents: BTreeMap<Key, Stored>,
    /// Hash, draft, and the last revision if that was deleted for ever.
    receipts: BTreeMap<Key, (String, String, Option<i64>)>,
    history: BTreeMap<(Key, i64), DraftDocument>,
    tombstones: BTreeMap<Key, DraftTombstone>,
    /// The folder that replaced a draft folder.
    imports: BTreeMap<Key, String>,
}

impl Drafts {
    /// Documents, versions, receipts and tombstones.
    #[must_use]
    pub fn counts(&self) -> [usize; 4] {
        [
            self.documents.len(),
            self.history.len(),
            self.receipts.len(),
            self.tombstones.len(),
        ]
    }

    /// How many rows of each kind are not the same in both. Shows no content.
    #[must_use]
    pub fn differences(&self, other: &Self) -> [(&'static str, usize); 5] {
        fn count<K: Ord, V: PartialEq>(a: &BTreeMap<K, V>, b: &BTreeMap<K, V>) -> usize {
            let changed = a.iter().filter(|(key, row)| b.get(key) != Some(row));
            changed.count() + b.keys().filter(|key| !a.contains_key(key)).count()
        }
        [
            ("documents", count(&self.documents, &other.documents)),
            ("operations", count(&self.receipts, &other.receipts)),
            ("versions", count(&self.history, &other.history)),
            ("tombstones", count(&self.tombstones, &other.tombstones)),
            ("folder imports", count(&self.imports, &other.imports)),
        ]
    }

    /// Of every row, to compare two copies without showing one.
    ///
    /// # Errors
    /// When a draft cannot be written as JSON.
    pub fn digest(&self) -> Result<String> {
        fn list<K: Serialize, V: Serialize>(rows: &BTreeMap<K, V>) -> Vec<(&K, &V)> {
            rows.iter().collect()
        }
        let rows = (
            list(&self.documents),
            list(&self.receipts),
            list(&self.history),
            list(&self.tombstones),
            list(&self.imports),
        );
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(&rows)?))
    }

    /// Set every time of a write to zero. Two stores that got the same changes
    /// then have the same drafts.
    #[cfg(any(test, feature = "test-support"))]
    pub fn forget_times(&mut self) {
        for draft in self.documents.values_mut() {
            draft.document.updated_at_ms = 0;
            draft.document.trashed_at_ms = draft.document.trashed_at_ms.map(|_| 0);
        }
        for version in self.history.values_mut() {
            version.updated_at_ms = 0;
        }
        for gone in self.tombstones.values_mut() {
            gone.purged_at_ms = 0;
            gone.restore_expected_trashed_at_ms = gone.restore_expected_trashed_at_ms.map(|_| 0);
        }
    }

    /// # Errors
    /// When the ledger cannot be read.
    pub fn read(db: &Connection) -> Result<Self> {
        fn keys(db: &Connection, table: &str) -> Result<Vec<Key>> {
            Ok(db
                .prepare(table)?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?)
        }
        let mut drafts = Self::default();
        for key in keys(db, "SELECT owner,id FROM core_library_documents")? {
            let draft = stored(db, &key.0, &key.1)?.context("a draft disappeared")?;
            drafts.documents.insert(key, draft);
        }
        for key in keys(
            db,
            "SELECT owner,document FROM core_library_document_tombstones",
        )? {
            let gone = tombstone(db, &key.0, &key.1)?.context("a tombstone disappeared")?;
            drafts.tombstones.insert(key, gone);
        }
        drafts.receipts = db
            .prepare(
                "SELECT owner,operation,request_hash,document,purged_revision
                 FROM core_library_document_receipts",
            )?
            .query_map([], |row| {
                let receipt = (row.get(2)?, row.get(3)?, row.get(4)?);
                Ok(((row.get(0)?, row.get(1)?), receipt))
            })?
            .collect::<Result<_, _>>()?;
        drafts.history = db
            .prepare("SELECT value,owner,document,revision FROM core_library_document_history")?
            .query_map([], |row| {
                let key = ((row.get(1)?, row.get(2)?), row.get(3)?);
                Ok((key, json(row, 0)?))
            })?
            .collect::<Result<_, _>>()?;
        drafts.imports = db
            .prepare("SELECT owner,document,folder FROM core_library_folder_imports")?
            .query_map([], |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        Ok(drafts)
    }

    /// Store these drafts and compare them.
    ///
    /// # Errors
    /// When the ledger has drafts already, or has others afterwards.
    pub fn import(&self, tx: &CoreTx<'_, LibraryTables>) -> Result<()> {
        ensure!(
            Self::read(tx)? == Self::default(),
            "the ledger already has drafts"
        );
        for ((owner, _), draft) in &self.documents {
            put(tx, owner, draft)?;
        }
        for (((owner, document), revision), version) in &self.history {
            ensure!(
                (&version.id, version.revision) == (document, *revision),
                "a version of a draft names another one"
            );
            put_version(tx, owner, version)?;
        }
        for ((owner, operation), (hash, document, purged)) in &self.receipts {
            tx.execute(
                "INSERT INTO core_library_document_receipts VALUES(?,?,?,?,?)",
                params![owner, operation, hash, document, purged],
            )?;
        }
        for ((owner, document), gone) in &self.tombstones {
            tx.execute(
                "INSERT INTO core_library_document_tombstones VALUES(?,?,?,?,?,?,?,?,?)",
                params![
                    owner,
                    document,
                    gone.revision,
                    gone.purged_at_ms,
                    gone.restore_op_id,
                    gone.restored_row_id,
                    gone.restore_session_id,
                    gone.restore_expected_revision,
                    gone.restore_expected_trashed_at_ms
                ],
            )?;
        }
        for ((owner, document), folder) in &self.imports {
            tx.execute(
                "INSERT INTO core_library_folder_imports VALUES(?,?,?)",
                [owner, document, folder],
            )?;
        }
        let stored = Self::read(tx)?;
        ensure!(
            stored == *self,
            "the imported drafts differ: {:?}",
            stored.differences(self)
        );
        Ok(())
    }
}

type DocumentRow = (
    String,
    String,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i32>,
);
/// Owner, document, revision, time, source session, content, origin, recovery.
type TrashRow = (
    String,
    String,
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    i32,
);
type TombstoneRow = (
    String,
    String,
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
);

/// Every row of a query, from either database.
macro_rules! all {
    ($store:expr, $type:ty, $query:literal) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as::<_, $type>($query)
                    .fetch_all(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as::<_, $type>($query)
                    .fetch_all(&db.pool)
                    .await?
            }
        }
    };
}

/// The rows of the main Store for the same drafts.
#[derive(Default)]
pub(in crate::store::library) struct MainRows {
    pub owners: BTreeSet<String>,
    /// Owner, ID, document, and the document without its text.
    pub documents: Vec<(String, String, String, String)>,
    pub trash: Vec<TrashRow>,
    pub history: Vec<(String, String, i64, String)>,
    /// Owner, operation, hash, document.
    pub operations: Vec<(String, String, String, String)>,
    pub purged: Vec<(String, String, String, String, i64)>,
    pub tombstones: Vec<TombstoneRow>,
    pub imports: Vec<(String, String, String)>,
}

impl Drafts {
    /// # Errors
    /// When a draft cannot be written as JSON.
    pub(in crate::store::library) fn main_rows(&self) -> Result<MainRows> {
        let mut rows = MainRows::default();
        for ((owner, id), Stored { document, origin }) in &self.documents {
            rows.owners.insert(owner.clone());
            let text = legacy_stored(document);
            let (value, head) = (serde_json::to_string(&text)?, head_of(&text)?);
            let row = (owner.clone(), id.clone(), value, head);
            rows.documents.push(row);
            if let Some(trashed_at_ms) = document.trashed_at_ms {
                rows.trash.push((
                    owner.clone(),
                    id.clone(),
                    document.revision,
                    trashed_at_ms,
                    document.source_session_id.clone(),
                    origin.raw_content_json.clone(),
                    origin.source_origin_json.clone(),
                    origin.is_recovery.into(),
                ));
            }
        }
        for (((owner, id), revision), version) in &self.history {
            let value = serde_json::to_string(&legacy_stored(version))?;
            let row = (owner.clone(), id.clone(), *revision, value);
            rows.history.push(row);
        }
        for ((owner, operation), (hash, id, purged)) in self.receipts.clone() {
            match purged {
                None => rows.operations.push((owner, operation, hash, id)),
                Some(revision) => rows.purged.push((owner, operation, hash, id, revision)),
            }
        }
        for ((owner, id), gone) in self.tombstones.clone() {
            rows.tombstones.push((
                owner,
                id,
                gone.revision,
                gone.purged_at_ms,
                gone.restore_op_id,
                gone.restored_row_id,
                gone.restore_session_id,
                gone.restore_expected_revision,
                gone.restore_expected_trashed_at_ms,
            ));
        }
        for ((owner, id), folder) in self.imports.clone() {
            rows.imports.push((owner, id, folder));
        }
        Ok(rows)
    }
}

impl Store {
    /// The drafts of the main Store.
    ///
    /// An earlier release leaves rows that today's reads repair: a draft in the
    /// Trash without its time, and a new one under a deleted ID. The repair runs
    /// first, so that the ledger never has such rows.
    ///
    /// # Errors
    /// When a row cannot be read, or was changed meanwhile.
    pub async fn main_drafts(&self) -> Result<Drafts> {
        let owners = all!(
            self,
            (String,),
            "SELECT DISTINCT owner_user_id FROM draft_documents"
        );
        for (owner,) in owners {
            // Never ask for the side here: a move holds its lock meanwhile.
            self.main_draft_documents(&owner).await?;
        }
        let mut drafts = Drafts {
            documents: self.main_documents().await?,
            ..Drafts::default()
        };
        for (owner, operation, hash, document) in all!(
            self,
            (String, String, String, String),
            "SELECT owner_user_id, operation_id, request_hash, document_id
             FROM draft_document_operations"
        ) {
            let receipt = (hash, document, None);
            drafts.receipts.insert((owner, operation), receipt);
        }
        for (owner, operation, hash, document, revision) in all!(
            self,
            (String, String, String, String, i64),
            "SELECT owner_user_id, operation_id, request_hash, document_id, purged_revision
             FROM draft_document_purged_ops"
        ) {
            let receipt = (hash, document, Some(revision));
            drafts.receipts.insert((owner, operation), receipt);
        }
        for (owner, document, revision, text) in all!(
            self,
            (String, String, i64, String),
            "SELECT owner_user_id, document_id, revision, value FROM draft_document_history"
        ) {
            let version = serde_json::from_str(&text)?;
            let key = ((owner, document), revision);
            drafts.history.insert(key, version);
        }
        for row in all!(
            self,
            TombstoneRow,
            "SELECT owner_user_id, document_id, revision, purged_at_ms, restore_op_id,
                    restored_row_id, restore_session_id, restore_expected_revision,
                    restore_expected_trashed_at_ms
             FROM draft_document_tombstones"
        ) {
            let gone = DraftTombstone {
                revision: row.2,
                purged_at_ms: row.3,
                restore_op_id: row.4,
                restored_row_id: row.5,
                restore_session_id: row.6,
                restore_expected_revision: row.7,
                restore_expected_trashed_at_ms: row.8,
            };
            drafts.tombstones.insert((row.0, row.1), gone);
        }
        for (owner, document, folder) in all!(
            self,
            (String, String, String),
            "SELECT owner_user_id, document_id, folder_id FROM draft_workspace_folder_imports"
        ) {
            drafts.imports.insert((owner, document), folder);
        }
        Ok(drafts)
    }

    async fn main_documents(&self) -> Result<BTreeMap<Key, Stored>> {
        let mut documents = BTreeMap::new();
        for (owner, text, revision, trashed_at, source, raw, origin, recovery) in all!(
            self,
            DocumentRow,
            "SELECT d.owner_user_id, d.value, m.revision, m.trashed_at_ms, m.source_session_id,
                    m.raw_content_json, m.source_origin_json, m.source_is_recovery
             FROM draft_documents d LEFT JOIN draft_document_trash_meta m
               ON m.owner_user_id = d.owner_user_id AND m.document_id = d.id"
        ) {
            let mut document: DraftDocument = serde_json::from_str(&text)?;
            let mut from = Origin::default();
            if document.deleted {
                ensure!(
                    revision == Some(document.revision),
                    "a draft in the Trash changed meanwhile"
                );
                document.trashed_at_ms = trashed_at;
                document.source_session_id = source;
                from = Origin {
                    raw_content_json: raw,
                    source_origin_json: origin,
                    is_recovery: recovery.is_some_and(|flag| flag != 0),
                };
            }
            let key = (owner, document.id.clone());
            let origin = from;
            documents.insert(key, Stored { document, origin });
        }
        Ok(documents)
    }
}
