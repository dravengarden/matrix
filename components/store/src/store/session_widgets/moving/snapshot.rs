//! A private, ordered snapshot for offline moves and restore review. Each row
//! has a logical digest independent of whether its document lives in an Object.
use super::{Arc, Clear, Interaction, ObjectRef, Result, Serialize, Value, WidgetRow};
use rusqlite::{Connection, params};
use sha2::{Digest as _, Sha256};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

#[derive(serde::Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Row {
    Clear(Clear),
    Document(WidgetRow),
    Click(Interaction),
}

pub(super) struct Builder {
    db: Connection,
    hash: Sha256,
    pins: Vec<ObjectRef>,
}

impl Builder {
    pub(super) fn new() -> Result<Self> {
        // Private SQLite temporary database, automatically removed on close.
        let db = Connection::open("")?;
        db.execute_batch(
            "PRAGMA cache_size=-512;
            CREATE TABLE snapshot(digest BLOB PRIMARY KEY, line TEXT, object TEXT);
            BEGIN",
        )?;
        Ok(Self {
            db,
            hash: Sha256::new(),
            pins: Vec::new(),
        })
    }

    pub(super) fn pin(&mut self, pin: ObjectRef) -> String {
        let digest = pin.digest().to_owned();
        self.pins.push(pin);
        digest
    }

    pub(super) fn push(&mut self, row: &Row, object: Option<&str>) -> Result<()> {
        let line = serde_json::to_string(row)?;
        let digest = Sha256::digest(line.as_bytes());
        self.hash.update(digest);
        self.db
            .prepare_cached("INSERT INTO snapshot VALUES(?,?,?)")?
            .execute(params![&digest[..], line, object])?;
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Rows> {
        self.db.execute_batch("COMMIT")?;
        Ok(Rows {
            digest: format!("{:x}", self.hash.finalize()),
            db: Arc::new(parking_lot::Mutex::new(self.db)),
            _pins: Arc::new(self.pins),
            losses: Value::Null,
        })
    }
}

#[derive(Clone, Serialize)]
pub(in crate::store) struct Rows {
    digest: String,
    #[serde(skip)]
    db: Arc<parking_lot::Mutex<Connection>>,
    // Only an actual move pins new Objects. Choice copies use existing holders.
    #[serde(skip)]
    _pins: Arc<Vec<ObjectRef>>,
    #[serde(skip)]
    pub(super) losses: Value,
}

impl PartialEq for Rows {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest
    }
}

impl Rows {
    pub(super) fn visit(
        &self,
        mut visit: impl FnMut(Row, Option<String>) -> Result<()>,
    ) -> Result<()> {
        let db = self.db.lock();
        let mut query = db.prepare("SELECT line,object FROM snapshot ORDER BY rowid")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            visit(
                serde_json::from_str(row.get_ref(0)?.as_str()?)?,
                row.get(1)?,
            )?;
        }
        Ok(())
    }

    pub(super) fn contains(&self, row: &Row) -> Result<bool> {
        let digest = Sha256::digest(serde_json::to_vec(row)?);
        Ok(self
            .db
            .lock()
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM snapshot WHERE digest=?)")?
            .query_row([&digest[..]], |row| row.get(0))?)
    }

    pub(super) fn save(&self, path: &Path) -> Result<()> {
        let mut output = BufWriter::new(File::create_new(path)?);
        self.visit(|row, _| {
            serde_json::to_writer(&mut output, &row)?;
            output.write_all(b"\n")?;
            Ok(())
        })?;
        output.flush()?;
        output.get_ref().sync_all()?;
        Ok(())
    }

    pub(super) fn transformed(&self, settle: bool) -> Result<Self> {
        let mut builder = Builder::new()?;
        self.visit(|mut row, object| {
            match &mut row {
                Row::Document(doc) if doc.lost_object.is_some() => {
                    doc.lost_object = None;
                    doc.closed = true;
                    doc.document = serde_json::json!({
                        "schema": super::super::interactions::DOCUMENT_SCHEMA,
                        "title": "Widget document lost",
                        "root": {"type": "text", "text": "The stored document is missing or damaged."}
                    }).to_string();
                }
                Row::Click(click) if settle => click.delivery_settled = true,
                _ => {}
            }
            builder.push(&row,object.as_deref())
        })?;
        builder.finish()
    }
}
