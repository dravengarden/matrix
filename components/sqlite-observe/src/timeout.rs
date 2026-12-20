use crate::hooks::{ConnState, connection_state};
use sqlx::{Sqlite, pool::PoolConnection};
use std::{
    sync::{Arc, atomic::Ordering::*},
    time::Duration,
};

/// Temporarily change only the busy handler's count-based limit. A fallback
/// connection must be explicitly restored, or it is closed rather than
/// returned to the pool with the wrong timeout.
pub struct BusyTimeoutGuard<'a> {
    conn: &'a mut PoolConnection<Sqlite>,
    observed: Option<(Arc<ConnState>, u32)>,
    fallback: Option<i64>,
}
impl<'a> BusyTimeoutGuard<'a> {
    pub async fn new(
        conn: &'a mut PoolConnection<Sqlite>,
        timeout: Duration,
    ) -> Result<Self, sqlx::Error> {
        let observed = connection_state(conn).await?;
        let ms = timeout.as_millis().min(i32::MAX as u128) as u32;
        if let Some(state) = observed {
            let prior = state.timeout.swap(ms, AcqRel);
            return Ok(Self {
                conn,
                observed: Some((state, prior)),
                fallback: None,
            });
        }
        let prior = sqlx::query_scalar("PRAGMA busy_timeout")
            .fetch_one(&mut **conn)
            .await?;
        // Construct the guard before changing the connection, so cancellation
        // of the PRAGMA itself cannot return a modified connection to the pool.
        let guard = Self {
            conn,
            observed: None,
            fallback: Some(prior),
        };
        sqlx::query(sqlx::AssertSqlSafe(format!("PRAGMA busy_timeout = {ms}")))
            .execute(&mut **guard.conn)
            .await?;
        Ok(guard)
    }
    pub fn connection(&mut self) -> &mut PoolConnection<Sqlite> {
        self.conn
    }
    pub async fn restore(mut self) {
        if let Some(prior) = self.fallback
            && sqlx::query(sqlx::AssertSqlSafe(format!(
                "PRAGMA busy_timeout = {prior}"
            )))
            .execute(&mut **self.conn)
            .await
            .is_ok()
        {
            self.fallback = None;
        }
    }
}
impl Drop for BusyTimeoutGuard<'_> {
    fn drop(&mut self) {
        if let Some((state, prior)) = self.observed.take() {
            state.timeout.store(prior, Release);
        }
        if self.fallback.is_some() {
            self.conn.close_on_drop();
        }
    }
}
