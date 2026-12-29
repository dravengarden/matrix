//! Last worker observation per named account, committed with its source cursor.
use crate::account_contract::TurnReading;
use anyhow::Result;
use machine_link::{Source, View};
use machine_wire::RuntimeEvent;
use rusqlite::Transaction;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS settings_turn(scope TEXT PRIMARY KEY, generation INTEGER NOT NULL, reading TEXT NOT NULL) STRICT;")?;
    super::quota::install(tx)?;
    super::usage_totals::install(tx)
}

pub(super) fn record(
    tx: &Transaction<'_>,
    source: &Source<'_>,
    view: &View,
    now: u64,
) -> Result<()> {
    let binding = &view.binding;
    let Some(generation) = binding.launch.provider_auth_generation else {
        return Ok(());
    };
    if binding.launch.provider != "codex" || binding.worker.as_deref() != Some(source.epoch) {
        return Ok(());
    }
    if let Some(RuntimeEvent::TurnEnded { usage, .. }) = source.event {
        super::usage_totals::add(tx, &binding.account, generation, now, usage.as_ref())?;
    }
    let reading = match source.event {
        Some(RuntimeEvent::TurnEnded { usage: Some(u), .. }) => TurnReading {
            read_ms: now,
            total: u.total_tokens,
            context_size: None,
            input: Some(u.input_tokens),
            output: Some(u.output_tokens),
            cached: u.cached_input_tokens,
            reasoning: u.reasoning_tokens,
        },
        // The released Codex worker can report only a context window and
        // finish the turn without a usage field. Never retain raw metadata.
        Some(RuntimeEvent::ContextUsage {
            used,
            size,
            observed_at_ms,
            ..
        }) => TurnReading {
            read_ms: u64::try_from(*observed_at_ms)
                .ok()
                .filter(|t| *t > 0)
                .unwrap_or(now),
            total: *used,
            context_size: Some(*size),
            input: None,
            output: None,
            cached: None,
            reasoning: None,
        },
        _ => return Ok(()),
    };
    let text = serde_json::to_string(&reading)?;
    if serde_json::from_str::<TurnReading>(&text).is_ok() {
        tx.execute("INSERT INTO settings_turn VALUES(?,?,?) ON CONFLICT(scope) DO UPDATE SET generation=excluded.generation,reading=excluded.reading WHERE generation<=excluded.generation",(&binding.account,generation,text))?;
    }
    Ok(())
}
