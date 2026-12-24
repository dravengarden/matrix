use std::collections::BTreeMap;

use anyhow::{Result, bail};
use rusqlite::Connection;
use serde_json::{Value, json};

use super::record::{
    Body, Commit, Decision, DecisionKind, Owner, Reader, StoredSession, TranscriptRecord,
};
use super::sqlite::{self, TranscriptTables};
use super::writer::Observed;
use crate::actor_ledger::{CoreTx, HomeWriter, RecoveryEvidence, Startup};
use crate::agent_model::Event;

mod anchors;
mod crash;
mod decided;
mod deletes;
mod forks;
mod images;
mod import;
mod inbox;
mod ledger;
mod legacy_projection;
mod lifetime;
mod lineage;
mod moving;
mod notices;
mod position;
mod projection;
mod purges;
mod readers;
mod reads;
mod rehearsal;
mod returning;
mod writer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    /// The transaction rolls back.
    Before,
    /// The transaction commits, but the caller sees an error.
    LostReply,
}

/// A real home ledger.
struct TestRecord {
    /// A second connection that only reads.
    db: Connection,
    home: Option<HomeWriter>,
    dir: tempfile::TempDir,
    fault: Fault,
}

/// Memory if the host has it: thousands of durable commits need no disk.
fn directory() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm")
        .or_else(|_| tempfile::tempdir())
        .unwrap()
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
        let dir = directory();
        let home = open_home(dir.path());
        Self {
            db: Connection::open(dir.path().join("home.sqlite3")).unwrap(),
            home: Some(home),
            dir,
            fault: Fault::None,
        }
    }

    /// What a Controller restart does to the storage.
    fn reopen(&mut self) {
        drop(self.home.take());
        self.home = Some(open_home(self.dir.path()));
    }

    fn ledger(&mut self) -> &mut HomeWriter {
        self.home.as_mut().unwrap()
    }

    fn write<T>(&mut self, act: impl FnOnce(&CoreTx<'_, TranscriptTables>) -> Result<T>) -> T {
        self.ledger().core(act).unwrap()
    }

    fn page(&mut self, session: &str, reader: Reader<'_>) -> BTreeMap<u64, String> {
        let page = sqlite::page(&self.db, session, reader, 0..u64::MAX, u32::MAX).unwrap();
        let content = |body| match body {
            Body::Inline(payload) => payload.to_string(),
            Body::Object(digest) => {
                String::from_utf8(self.ledger().cas().read(&digest).unwrap()).unwrap()
            }
        };
        let mut content = content;
        page.into_iter()
            .map(|row| (row.seq, content(row.body)))
            .collect()
    }

    fn pending(&mut self, owner: Owner) -> Vec<Decision> {
        let cas = self.ledger().cas().clone();
        sqlite::pending(&self.db, &cas, owner, 0, 10).unwrap()
    }

    /// Every table without its timestamps and internal keys.
    fn dump(&self) -> Vec<String> {
        [
            "SELECT session_id,owner,importing,next_seq,freeze_floor,cleared_before,
                projection,deleted_at_ms FROM core_transcript_sessions ORDER BY 1",
            "SELECT session_id,seq,open_kind,anchor_key,worker_epoch,first_runtime_seq,
                last_runtime_seq,payload,object FROM core_transcript_rows ORDER BY 1,2",
            "SELECT * FROM core_transcript_images ORDER BY 1,2,3",
            "SELECT * FROM core_transcript_inbox_images ORDER BY 1,2,3",
            "SELECT session_id,worker_epoch,durable_seq FROM core_transcript_positions ORDER BY 1,2",
            "SELECT * FROM core_transcript_forks ORDER BY 1,2",
            "SELECT domain,holder,digest FROM core_objects ORDER BY 1,2,3",
            "SELECT session_id,worker_epoch,first_seq,through_seq,reason FROM core_transcript_skipped
                ORDER BY 1,2,3",
            "SELECT session_id,op_id,seq FROM core_transcript_ops ORDER BY session_id,id",
            "SELECT session_id,source,row_seq,decision,object FROM core_transcript_inbox ORDER BY session_id,id",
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
        let cas = self.ledger().cas().clone();
        sqlite::load(&self.db, &cas, session_id)
    }

    fn commit(&mut self, commit: &Commit) -> Result<()> {
        if self.fault == Fault::Before {
            // Fails after the rows were written, inside the transaction.
            let staged = sqlite::stage(self.ledger().cas(), commit)?;
            return self.ledger().atomically(|home| {
                home.core(|tx: &CoreTx<'_, TranscriptTables>| sqlite::apply(tx, commit, staged))?;
                bail!("injected failure")
            });
        }
        let staged = sqlite::stage(self.ledger().cas(), commit)?;
        self.ledger().atomically(|home| {
            home.core(|tx: &CoreTx<'_, TranscriptTables>| sqlite::apply(tx, commit, staged))?;
            Ok(())
        })?;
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

fn turn_started(turn: &str) -> Observed {
    Observed::Decision(DecisionKind::TurnStarted {
        turn_id: turn.to_owned(),
        command_id: format!("command-{turn}"),
    })
}
