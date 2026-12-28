//! Last worker observation per named account, committed with its source cursor.
use crate::account_contract::TurnReading;
use anyhow::Result;
use machine_link::{Source, View};
use machine_wire::RuntimeEvent;
use rusqlite::Transaction;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS settings_turn(scope TEXT PRIMARY KEY, generation INTEGER NOT NULL, reading TEXT NOT NULL) STRICT;")?;
    Ok(())
}

pub(super) fn record(
    tx: &Transaction<'_>,
    source: &Source<'_>,
    view: &View,
    now: u64,
) -> Result<()> {
    let Some(RuntimeEvent::TurnEnded { usage: Some(u), .. }) = source.event else {
        return Ok(());
    };
    let binding = &view.binding;
    let Some(generation) = binding.launch.provider_auth_generation else {
        return Ok(());
    };
    if binding.launch.provider != "codex" || binding.worker.as_deref() != Some(source.epoch) {
        return Ok(());
    }
    let reading = TurnReading {
        read_ms: now,
        total: u.total_tokens,
        input: u.input_tokens,
        output: u.output_tokens,
        cached: u.cached_input_tokens,
        reasoning: u.reasoning_tokens,
    };
    let text = serde_json::to_string(&reading)?;
    if serde_json::from_str::<TurnReading>(&text).is_ok() {
        tx.execute("INSERT INTO settings_turn VALUES(?,?,?) ON CONFLICT(scope) DO UPDATE SET generation=excluded.generation,reading=excluded.reading WHERE generation<=excluded.generation",(&binding.account,generation,text))?;
    }
    Ok(())
}
