//! Messages between sessions, as the next release writes them. This one only
//! keeps their tables and delivers what is already stored, so that a return
//! to it loses nothing. Watches that are still open wait for that release.
use super::*;
use rusqlite::Transaction;

/// Prompts under this prefix come from a session, never from a person.
const PREFIX: &str = "agent-";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_operations(
          caller TEXT NOT NULL REFERENCES service_sessions(session),
          operation TEXT NOT NULL, digest TEXT NOT NULL, created_ms INTEGER NOT NULL,
          receipt TEXT NOT NULL, PRIMARY KEY(caller,operation)) STRICT;
         CREATE TABLE IF NOT EXISTS agent_watches(
          call TEXT PRIMARY KEY,
          caller TEXT NOT NULL REFERENCES service_sessions(session),
          child TEXT NOT NULL REFERENCES service_sessions(session),
          prompt TEXT NOT NULL, created_ms INTEGER NOT NULL,
          state TEXT NOT NULL DEFAULT 'open' CHECK(state IN ('open','ended')),
          notice_text TEXT,
          notice TEXT NOT NULL DEFAULT 'none' CHECK(notice IN ('none','owed','queued','dropped')),
          CHECK(caller<>child), CHECK((state='open')=(notice='none')),
          CHECK(notice NOT IN ('owed','queued') OR notice_text IS NOT NULL)) STRICT;
         CREATE INDEX IF NOT EXISTS agent_watch_open ON agent_watches(created_ms) WHERE state='open';
         CREATE INDEX IF NOT EXISTS agent_watch_caller ON agent_watches(caller,child);
         CREATE INDEX IF NOT EXISTS agent_watch_child ON agent_watches(child);
         CREATE INDEX IF NOT EXISTS agent_watch_due ON agent_watches(notice) WHERE notice='owed';",
    )?;
    Ok(())
}

/// In a copy of a lost service. Nobody is told by itself, as for calls.
pub(super) fn park(tx: &Transaction<'_>, _: u64) -> Result<()> {
    tx.execute(
        "UPDATE agent_watches SET state='ended',notice='dropped' WHERE state='open' OR notice='owed'",
        [],
    )?;
    Ok(())
}

pub(super) fn is_message(id: &str) -> bool {
    id.strip_prefix("command:")
        .is_some_and(|id| id.starts_with(PREFIX))
}
