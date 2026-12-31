//! Commands for split Antigravity. No Machine transport or worker grant is installed here.
mod end;
pub mod jobs;
mod rules;
mod types;
use anyhow::{Result, ensure};
use rusqlite::Transaction;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_background(
           call TEXT PRIMARY KEY, caller TEXT NOT NULL REFERENCES service_sessions(session),
           operation TEXT NOT NULL, owner TEXT NOT NULL, machine TEXT NOT NULL,
           created_ms INTEGER NOT NULL, record TEXT NOT NULL,
           active INTEGER NOT NULL CHECK(active IN (0,1)),
           held INTEGER NOT NULL CHECK(held IN (0,1) AND held>=active),
           notice TEXT NOT NULL DEFAULT 'none' CHECK(notice IN ('none','owed','queued','dropped')),
           notice_text TEXT, UNIQUE(caller,operation),
           CHECK(notice NOT IN ('owed','queued') OR notice_text IS NOT NULL)) STRICT;
         CREATE INDEX IF NOT EXISTS background_recent ON agent_background(caller,created_ms);
         CREATE INDEX IF NOT EXISTS background_owner ON agent_background(owner) WHERE active=1;
         CREATE INDEX IF NOT EXISTS background_held ON agent_background(machine) WHERE held=1;
         CREATE INDEX IF NOT EXISTS background_due ON agent_background(notice) WHERE notice='owed';",
    )?;
    Ok(())
}

pub(super) fn park(tx: &Transaction<'_>, _: u64) -> Result<()> {
    // A copy cannot know which completions were already delivered.
    tx.execute(
        "UPDATE agent_background SET notice='dropped' WHERE notice!='dropped'",
        [],
    )?;
    Ok(())
}

pub(super) fn busy(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(tx
        .prepare("SELECT 1 FROM agent_background WHERE caller=? AND (held=1 OR notice='owed')")?
        .exists([session])?)
}

pub(super) fn before_trash(tx: &Transaction<'_>, session: &str) -> Result<()> {
    ensure!(
        !busy(tx, session)?,
        "not accepted: a background command has not finished"
    );
    Ok(())
}

#[test]
fn background_cleanup_outlives_the_worker() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE service_sessions(session TEXT PRIMARY KEY);
        INSERT INTO service_sessions VALUES('s'),('other');",
    )?;
    install(&tx)?;
    tx.execute_batch("INSERT INTO agent_background(call,caller,operation,owner,machine,created_ms,record,active,held)
        VALUES('bg-1','s','op','owner','target',1,'{}',1,1)")?;
    before_trash(&tx, "other")?;
    assert!(before_trash(&tx, "s").is_err());
    tx.execute_batch("UPDATE agent_background SET active=0,notice='owed',notice_text='done'")?;
    park(&tx, 9)?;
    assert!(before_trash(&tx, "s").is_err());
    tx.execute_batch("UPDATE agent_background SET held=0")?;
    before_trash(&tx, "s")
}
#[cfg(test)]
mod tests;
