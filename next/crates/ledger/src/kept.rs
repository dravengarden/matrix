//! Statements that a connection keeps. Most of the work of a short read is to
//! plan its statement, and a list of sessions asks the same ones for each row.
//! Only a connection that never writes keeps any: what is allowed is checked
//! while a statement is planned, so none may pass from a write to a read.
use rusqlite::{Connection, Params, Result, Row};

pub trait Kept {
    /// Like `query_row`, with a statement that the connection may still have.
    fn kept_row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> Result<T>;
}

impl Kept for Connection {
    fn kept_row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> Result<T> {
        self.prepare_cached(sql)?.query_row(params, read)
    }
}
