//! The statements a list of sessions asks again for each row. Most of the work
//! of a short read is to plan its statement, so a connection that only reads
//! should keep them. This one also writes: what is allowed is checked while a
//! statement is planned, so none may pass from a write to a read, and planning
//! one to keep costs a third more.
use rusqlite::{Connection, Params, Result, Row};

pub trait Kept {
    /// Like `query_row`, for a statement that is worth keeping.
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
        self.query_row(sql, params, read)
    }
}
