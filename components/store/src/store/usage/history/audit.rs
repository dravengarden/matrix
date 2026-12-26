//! Read beside a serving Controller. The audit cannot run startup recovery,
//! so an unfinished usage move must wait for the Controller to settle it.
use crate::store::{StorageBackend, Store, ledger_place};
use anyhow::{Result, bail, ensure};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};
use std::path::Path;

fn measurement(
    agent: &str,
    family: &str,
    input: Option<i64>,
    output: Option<i64>,
    hits: Option<i64>,
    misses: Option<i64>,
) -> Value {
    json!({
        "agent":agent, "model_family":family,
        "total_tokens":input.unwrap_or_default().saturating_add(output.unwrap_or_default()),
        "cache_hit":hits.unwrap_or_default(), "cache_miss":misses.unwrap_or_default()
    })
}

fn in_home(
    home: &Path,
    mark: Option<&str>,
    returned: Option<&str>,
    provider: &str,
    since: i64,
) -> Result<Option<Vec<Value>>> {
    let mut db = ledger_place::open_read_only(home)?;
    let tx = db
        .as_mut()
        .map(rusqlite::Connection::transaction)
        .transpose()?;
    let Some(db) = tx.as_ref() else {
        ensure!(mark.is_none() && returned.is_none(), "missing usage ledger");
        return Ok(None);
    };
    let Some(moved) = ledger_place::says(db, "core_usage_moved")? else {
        ensure!(mark.is_none() && returned.is_none(), "missing usage ledger");
        return Ok(None);
    };
    if !moved {
        let witness: Option<String> = db
            .query_row(
                "SELECT returned FROM core_usage_witness WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        ensure!(
            mark.is_none() && witness.as_deref() == returned,
            "usage return is not settled"
        );
        for table in [
            "core_usage_events",
            "core_usage_producers",
            "core_usage_execution",
        ] {
            ensure!(
                ledger_place::says(db, table)? == Some(false),
                "unmarked usage rows"
            );
        }
        return Ok(None);
    }
    let (generation, restored): (String, Option<i64>) = db.query_row(
        "SELECT generation,restored FROM core_usage_moved WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let prepared: String = db.query_row(
        "SELECT generation FROM core_begun_moves WHERE domain='usage'",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        !crate::file_origin::ledger_restored_since(db, home, restored)?,
        "usage restore is not settled"
    );
    ensure!(
        !generation.is_empty()
            && prepared == generation
            && mark == Some(&format!("moved:{generation}")),
        "usage generation mismatch"
    );
    let mut query = db.prepare(
        "SELECT json_extract(body,'$.agent'),json_extract(body,'$.model_family'),
            json_extract(body,'$.input_tokens'),json_extract(body,'$.output_tokens'),
            json_extract(body,'$.cache_hit_tokens'),json_extract(body,'$.cache_miss_tokens')
         FROM core_usage_events
         WHERE json_extract(body,'$.provider')=? AND json_extract(body,'$.occurred_at_ms')>=?
         ORDER BY json_extract(body,'$.occurred_at_ms'),sequence",
    )?;
    let rows = query.query_map(rusqlite::params![provider, since], |r| {
        Ok(measurement(
            &r.get::<_, String>(0)?,
            &r.get::<_, String>(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
        ))
    })?;
    Ok(Some(rows.collect::<rusqlite::Result<_>>()?))
}

impl Store {
    /// Only the request measurements used by the offline model audit.
    pub async fn audit_usage(&self, home: &Path, provider: &str, since: i64) -> Result<Vec<Value>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("usage audit requires SQLite")
        };
        let marks = async || -> Result<_> {
            Ok((
                self.mark("usage").await?,
                self.mark("usage-returned").await?,
            ))
        };
        let before = marks().await?;
        let read = {
            let (mark, returned) = before.clone();
            let home = home.to_owned();
            let provider = provider.to_owned();
            move || {
                in_home(
                    &home,
                    mark.as_deref(),
                    returned.as_deref(),
                    &provider,
                    since,
                )
            }
        };
        let rows = match tokio::task::spawn_blocking(read).await?? {
            Some(rows) => rows,
            None => super::super::sqlite::load_diagnostic_provider_usage_records(
                &db.pool,
                since,
                i64::MAX,
            )
            .await?
            .into_iter()
            .filter(|row| row.provider == provider)
            .map(|row| {
                measurement(
                    &row.agent,
                    &row.model_family,
                    row.input_tokens,
                    row.output_tokens,
                    row.cache_hit_tokens,
                    row.cache_miss_tokens,
                )
            })
            .collect(),
        };
        ensure!(marks().await? == before, "usage moved during audit");
        Ok(rows)
    }
}

#[cfg(test)]
#[tokio::test]
async fn audit_usage_requires_matching_generation_even_when_empty() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let store = Store::connect("sqlite::memory:", home.join("artifacts")).await?;
    store.migrate().await?;
    let read = async || store.audit_usage(home, "p", 5).await;
    let ledger = rusqlite::Connection::open(home.join("home.sqlite3"))?;
    ledger.execute_batch(
        "CREATE TABLE core_usage_moved(singleton,generation,restored);
        CREATE TABLE core_begun_moves(domain,generation);
        CREATE TABLE core_usage_witness(singleton,returned);
        CREATE TABLE core_usage_events(body,sequence);
        CREATE TABLE core_usage_producers(body);
        CREATE TABLE core_usage_execution(account);
        INSERT INTO core_begun_moves VALUES('usage','a');",
    )?;
    assert!(read().await?.is_empty());
    store.set_mark("usage", Some("moving:a")).await?;
    assert!(read().await.is_err());
    ledger.execute_batch("INSERT INTO core_usage_moved VALUES(1,'a',NULL)")?;
    assert!(read().await.is_err());
    store.set_mark("usage", Some("moved:old")).await?;
    assert!(read().await.is_err());
    store.set_mark("usage", Some("moved:a")).await?;
    assert!(read().await?.is_empty());
    ledger.execute(
        "INSERT INTO core_usage_events VALUES(?,1)",
        [json!({
            "provider":"p","occurred_at_ms":5,"agent":"x","model_family":"m","input_tokens":42
        })
        .to_string()],
    )?;
    assert_eq!(read().await?[0]["total_tokens"], 42);
    store.set_mark("usage", Some("moving:a")).await?;
    store.set_mark("usage-returned", Some("a")).await?;
    assert!(read().await.is_err());
    ledger.execute_batch(
        "DELETE FROM core_usage_events; DELETE FROM core_usage_moved;
        INSERT INTO core_usage_witness VALUES(1,'a');",
    )?;
    assert!(read().await.is_err());
    store.set_mark("usage", None).await?;
    assert!(read().await?.is_empty());
    store.set_mark("usage-returned", None).await?;
    assert!(read().await.is_err());
    Ok(())
}
