//! Offline restore rehearsal. Never admits clients or resolves effects.
//! The closing proof must replace the domain checks before a serving start.
use std::collections::BTreeMap;

use anyhow::{Context as _, Result, ensure};

use crate::{
    actor_ledger::Connection,
    core::{ActorRows, ActorView},
    ledger_format,
    serve_args::ServeArgs,
    server::session_actor,
    session_rows,
};

fn require_domains(db: &Connection) -> Result<()> {
    // The six independently movable domains. A format high-water mark
    // alone does not imply that any particular domain was moved.
    let present: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_placement_record WHERE singleton=1)
            AND EXISTS(SELECT 1 FROM core_receipts_moved WHERE singleton=1)
            AND EXISTS(SELECT 1 FROM core_experiments_moved WHERE singleton=1)
            AND EXISTS(SELECT 1 FROM core_catalog_moved WHERE singleton=1 AND generation<>'')
            AND EXISTS(SELECT 1 FROM core_pins_moved WHERE singleton=1)
            AND EXISTS(SELECT 1 FROM core_signal_moved WHERE singleton=1)",
        [],
        |row| row.get(0),
    )?;
    ensure!(present, "incomplete Home domain moves");
    let orphan: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM actors a WHERE a.actor GLOB 'session:*'
          AND NOT EXISTS(SELECT 1 FROM deleted d WHERE d.actor=a.actor)
          AND NOT EXISTS(SELECT 1 FROM core_session_owners o
              WHERE o.session_id=substr(a.actor,9) AND o.owner='actor'))",
        [],
        |row| row.get(0),
    )?;
    ensure!(!orphan, "session actor without ownership");
    Ok(())
}

pub(in crate::server) fn restore(
    args: &ServeArgs,
) -> Result<BTreeMap<String, (ActorView, ActorRows)>> {
    let dir = super::home_directory(args)?.context("Home is required")?;
    let floor = args
        .ledger_reader_floor
        .as_deref()
        .context("missing reader floor")?;
    ledger_format::rehearsal(&dir, floor, |db, cas| {
        require_domains(db)?;
        let mut restored = BTreeMap::new();
        let mut owners = db.prepare(
            "SELECT session_id, owner, generation FROM core_session_owners o
             WHERE NOT EXISTS(SELECT 1 FROM deleted d WHERE d.actor='session:'||o.session_id)",
        )?;
        let mut actors = db.prepare(
            "SELECT a.state FROM actors a JOIN log l USING(actor,revision)
             WHERE a.actor=? AND a.owner_scope<>''",
        )?;
        let mut rows = owners.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let owner: String = row.get(1)?;
            let generation: u64 = row.get(2)?;
            ensure!(
                !id.is_empty() && owner == "actor" && generation > 0,
                "unsettled session"
            );
            let bytes: Vec<u8> = actors.query_row([format!("session:{id}")], |r| r.get(0))?;
            let (view, texts) = session_actor::read_projection(
                db,
                cas,
                &id,
                generation,
                serde_json::from_slice(&bytes)?,
                true,
            )?;
            let mut texts = texts.context("missing session rows")?;
            ensure!(
                texts.all_mut().all(|item| item.text),
                "missing session text"
            );
            ensure!(
                session_rows::item_ids(db, &id)?.len() == texts.all_mut().count(),
                "unmatched session items"
            );
            restored.insert(id, (view, texts));
        }
        Ok(restored)
    })
}
