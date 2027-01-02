//! Small choices under keys of their own in the table of the About layout. The
//! release before reads that table by the exact key of a person and leaves every
//! other row alone. Beside a table that it does not know it refuses each
//! permanent deletion, and with a row in there the whole ledger.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn get<T: serde::de::DeserializeOwned>(
    tx: &Transaction<'_>,
    key: &str,
) -> Result<Option<T>> {
    let body: Option<String> = tx
        .prepare_cached("SELECT body FROM service_about_layout WHERE owner=?")?
        .query_row([key], |r| r.get(0))
        .optional()?;
    Ok(body.map(|body| serde_json::from_str(&body)).transpose()?)
}

pub(super) fn put(tx: &Transaction<'_>, key: &str, body: &impl Serialize) -> Result<()> {
    tx.execute(
        "INSERT INTO service_about_layout(owner,revision,request,body) VALUES(?,0,'',?)
         ON CONFLICT(owner) DO UPDATE SET body=excluded.body",
        (key, serde_json::to_string(body)?),
    )?;
    Ok(())
}
