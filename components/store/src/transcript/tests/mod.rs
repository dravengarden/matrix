use anyhow::{Result, bail};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};

use super::record::{Commit, StoredSession, TranscriptRecord};
use super::sqlite::{self, TranscriptTables};
use crate::actor_ledger::{CoreTables as _, CoreTx, HomeWriter, RecoveryEvidence, Startup};
use crate::agent_model::Event;

mod crash;
mod inbox;
mod position;
mod writer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    /// The transaction rolls back.
    Before,
    /// The transaction commits, but the caller sees an error.
    LostReply,
}

/// A real home ledger, or the same tables in memory for many cheap cases.
struct TestRecord {
    /// The tables in memory, or a second connection that reads the ledger.
    db: Connection,
    home: Option<(tempfile::TempDir, Option<HomeWriter>)>,
    fault: Fault,
}

fn open_home(path: &std::path::Path) -> HomeWriter {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let mut home = HomeWriter::open(path, 10, 1_000, Startup::Live, evidence).unwrap();
    home.install_core::<TranscriptTables>().unwrap();
    home
}

impl TestRecord {
    fn new() -> Self {
        let mut db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "foreign_keys", "ON").unwrap();
        let tx = db.transaction().unwrap();
        for step in TranscriptTables::STEPS {
            tx.execute_batch(step).unwrap();
        }
        tx.commit().unwrap();
        Self {
            db,
            home: None,
            fault: Fault::None,
        }
    }

    fn in_ledger() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = open_home(dir.path());
        Self {
            db: Connection::open(dir.path().join("home.sqlite3")).unwrap(),
            home: Some((dir, Some(home))),
            fault: Fault::None,
        }
    }

    /// What a Controller restart does to the storage.
    fn reopen(&mut self) {
        if let Some((dir, home)) = &mut self.home {
            drop(home.take());
            *home = Some(open_home(dir.path()));
        }
    }

    fn ledger(&mut self) -> &mut HomeWriter {
        self.home.as_mut().unwrap().1.as_mut().unwrap()
    }

    fn write<T>(&mut self, act: impl FnOnce(&Connection) -> Result<T>) -> T {
        if self.home.is_some() {
            let write = |tx: &CoreTx<'_, TranscriptTables>| act(tx);
            return self.ledger().core(write).unwrap();
        }
        let tx = self.db.transaction().unwrap();
        let value = act(&tx).unwrap();
        tx.commit().unwrap();
        value
    }

    /// Every table without its timestamps and internal keys.
    fn dump(&self) -> Vec<String> {
        [
            "SELECT session_id,owner,next_seq,freeze_floor,cleared_before FROM core_transcript_sessions ORDER BY 1",
            "SELECT session_id,seq,open_kind,anchor_key,worker_epoch,first_runtime_seq,
                last_runtime_seq,payload FROM core_transcript_rows ORDER BY 1,2",
            "SELECT * FROM core_transcript_positions ORDER BY 1,2",
            "SELECT session_id,worker_epoch,first_seq,through_seq,reason FROM core_transcript_skipped
                ORDER BY 1,2,3",
            "SELECT session_id,op_id,seq FROM core_transcript_ops ORDER BY session_id,id",
            "SELECT session_id,source,row_seq,decision FROM core_transcript_inbox ORDER BY session_id,id",
        ]
        .into_iter()
        .flat_map(|sql| self.rows(sql))
        .collect()
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        let mut query = self.db.prepare(sql).unwrap();
        let columns = query.column_count();
        query
            .query_map([], |row| {
                (0..columns)
                    .map(|index| row.get::<_, rusqlite::types::Value>(index))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .map(|row| format!("{:?}", row.unwrap()))
            .collect()
    }

    fn payload(&self, session: &str, seq: u64) -> Option<Value> {
        let text: Option<String> = self
            .db
            .query_row(
                "SELECT payload FROM core_transcript_rows WHERE session_id=? AND seq=?",
                rusqlite::params![session, i64::try_from(seq).unwrap()],
                |row| row.get(0),
            )
            .ok();
        text.map(|text| serde_json::from_str(&text).unwrap())
    }

    fn durable(&self, session: &str, epoch: &str) -> u64 {
        self.db
            .query_row(
                "SELECT durable_seq FROM core_transcript_positions WHERE session_id=? AND worker_epoch=?",
                [session, epoch],
                |row| row.get::<_, i64>(0),
            )
            .map_or(0, |seq| u64::try_from(seq).unwrap())
    }
}

impl TranscriptRecord for TestRecord {
    fn load(&mut self, session_id: &str) -> Result<Option<StoredSession>> {
        if self.home.is_some() {
            return self.ledger().load(session_id);
        }
        sqlite::load(&self.db, session_id)
    }

    fn commit(&mut self, commit: &Commit) -> Result<()> {
        if self.home.is_some() {
            if self.fault == Fault::Before {
                // Fails after the rows were written, inside the transaction.
                return self.ledger().atomically(|home| {
                    home.core(|tx: &CoreTx<'_, TranscriptTables>| sqlite::apply(tx, commit))?;
                    bail!("injected failure")
                });
            }
            TranscriptRecord::commit(self.ledger(), commit)?;
            if self.fault == Fault::LostReply {
                bail!("injected lost reply");
            }
            return Ok(());
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        sqlite::apply(&tx, commit)?;
        if self.fault == Fault::Before {
            bail!("injected failure");
        }
        tx.commit()?;
        if self.fault == Fault::LostReply {
            bail!("injected lost reply");
        }
        Ok(())
    }
}

fn text(chunk: &str) -> Event {
    Event::Update {
        update: json!({"sessionUpdate": "agent_message_chunk", "messageId": "m",
            "content": {"type": "text", "text": chunk}}),
    }
}

fn tool(kind: &str, id: &str, status: &str) -> Event {
    Event::Update {
        update: json!({"sessionUpdate": kind, "toolCallId": id, "status": status}),
    }
}

fn turn_end() -> Event {
    Event::TurnEnd {
        stop_reason: "end_turn".to_owned(),
        usage: None,
    }
}
