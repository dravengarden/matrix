//! Store's `SQLx` query boundary. Observe driver errors before anyhow/context
//! conversions, on every prepared query regardless of its caller or backend.
//! PostgreSQL bypasses observation.
use ::sqlx::{
    Database, Encode, Executor, FromRow, Type,
    query::{Query, QueryAs, QueryScalar},
};
use ::sqlx::{Error, IntoArguments};
use futures::{StreamExt, stream::BoxStream};
use sqlite_observe::ErrorScope;
use std::{future::Future, panic::Location};

/// Capture the Store scope before moving one of the existing operations to
/// its serving persistence runtime.
pub struct SqliteExecutionScope {
    scope: sqlite_observe::ExecutionScope,
    #[cfg(any(test, feature = "test-support"))]
    latch: Option<std::sync::Arc<super::fixtures::SqliteWriteLatch>>,
}

impl SqliteExecutionScope {
    pub fn capture() -> Self {
        Self {
            scope: sqlite_observe::ExecutionScope::capture(),
            #[cfg(any(test, feature = "test-support"))]
            latch: super::fixtures::SqliteWriteLatch::current(),
        }
    }

    pub async fn run<T>(self, work: impl Future<Output = T>) -> T {
        #[cfg(any(test, feature = "test-support"))]
        let work = super::fixtures::SqliteWriteLatch::scope_optional(self.latch, work);
        self.scope.run(work).await
    }
}

/// Statements sent to either database by this process, so that a test can pin
/// how often a decision reads.
#[cfg(any(test, feature = "test-support"))]
pub static STATEMENTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn count_statement() {
    #[cfg(any(test, feature = "test-support"))]
    STATEMENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

type Args<D> = <D as Database>::Arguments;
type Site = &'static Location<'static>;
pub struct Observed<Q>(Q, Site);
#[track_caller]
pub fn wrap<Q>(query: Q) -> Observed<Q> {
    Observed(query, Location::caller())
}

// This private boundary accepts Store-authored SQL, including dialect-specific
// fragments. Keep runtime values in binds. SQLx owns dynamic statement text.
#[track_caller]
pub fn query<D: Database>(sql: &str) -> Observed<Query<'_, D, Args<D>>> {
    Observed(
        ::sqlx::query(::sqlx::AssertSqlSafe(sql)),
        Location::caller(),
    )
}
#[track_caller]
pub fn query_as<D: Database, O: for<'r> FromRow<'r, D::Row>>(
    sql: &str,
) -> Observed<QueryAs<'_, D, O, Args<D>>> {
    Observed(
        ::sqlx::query_as(::sqlx::AssertSqlSafe(sql)),
        Location::caller(),
    )
}
#[track_caller]
pub fn query_scalar<D: Database, O>(sql: &str) -> Observed<QueryScalar<'_, D, O, Args<D>>>
where
    (O,): for<'r> FromRow<'r, D::Row>,
{
    Observed(
        ::sqlx::query_scalar(::sqlx::AssertSqlSafe(sql)),
        Location::caller(),
    )
}

// A single pinned driver future per execution: avoid duplicating large
// compiler-generated query state across tracing and nontracing await arms.
// The box is taken before constructing the polling adapter, so callers
// retain a bounded future size even in large transaction state machines.
fn result<D: Database, T>(
    future: impl Future<Output = Result<T, Error>>,
    site: Site,
) -> impl Future<Output = Result<T, Error>> {
    count_statement();
    let scope = (D::NAME == "SQLite").then(|| ErrorScope::for_store(site));
    let mut future = Box::pin(future);
    std::future::poll_fn(move |cx| {
        let _entered = scope.as_ref().map(|scope| {
            scope.mark_polled();
            scope.enter()
        });
        let result = future.as_mut().poll(cx);
        if let (Some(scope), std::task::Poll::Ready(value)) = (&scope, &result) {
            scope.mark_ready();
            if let Err(error) = value {
                scope.observe(error);
            }
        }
        result
    })
}

fn stream<'e, D: Database, T: 'e>(
    mut stream: BoxStream<'e, Result<T, Error>>,
    site: Site,
) -> BoxStream<'e, Result<T, Error>> {
    count_statement();
    if D::NAME != "SQLite" {
        return stream;
    }
    let scope = ErrorScope::for_store(site);
    futures::stream::poll_fn(move |cx| {
        scope.mark_polled();
        let _entered = scope.enter();
        let result = stream.as_mut().poll_next(cx);
        if let std::task::Poll::Ready(Some(Err(error))) = &result {
            scope.observe(error);
        }
        if matches!(result, std::task::Poll::Ready(None)) {
            scope.mark_ready();
        }
        result
    })
    .boxed()
}

macro_rules! bind {
    () => {
        pub fn bind<T: 'q + Encode<'q, D> + Type<D>>(self, value: T) -> Self {
            Self(self.0.bind(value), self.1)
        }
    };
}
macro_rules! fetch {
    ($row:ty) => {
        pub async fn fetch_one<'e, 'c: 'e, E: 'e + Executor<'c, Database = D>>(
            self,
            executor: E,
        ) -> Result<$row, Error>
        where
            'q: 'e,
            $row: 'e,
        {
            result::<D, _>(self.0.fetch_one(executor), self.1).await
        }
        pub async fn fetch_optional<'e, 'c: 'e, E: 'e + Executor<'c, Database = D>>(
            self,
            executor: E,
        ) -> Result<Option<$row>, Error>
        where
            'q: 'e,
            $row: 'e,
        {
            result::<D, _>(self.0.fetch_optional(executor), self.1).await
        }
        pub async fn fetch_all<'e, 'c: 'e, E: 'e + Executor<'c, Database = D>>(
            self,
            executor: E,
        ) -> Result<Vec<$row>, Error>
        where
            'q: 'e,
            $row: 'e,
        {
            result::<D, _>(self.0.fetch_all(executor), self.1).await
        }
        pub fn fetch<'e, 'c: 'e, E: 'e + Executor<'c, Database = D>>(
            self,
            executor: E,
        ) -> BoxStream<'e, Result<$row, Error>>
        where
            'q: 'e,
            $row: 'e,
        {
            stream::<D, _>(self.0.fetch(executor), self.1)
        }
    };
}
impl<'q, D: Database> Observed<Query<'q, D, Args<D>>>
where
    Args<D>: IntoArguments<D>,
{
    bind!();
    fetch!(D::Row);
    pub async fn execute<'e, 'c: 'e, E: Executor<'c, Database = D>>(
        self,
        executor: E,
    ) -> Result<D::QueryResult, Error>
    where
        'q: 'e,
    {
        result::<D, _>(self.0.execute(executor), self.1).await
    }
}
impl<'q, D: Database, O: Send + Unpin + for<'r> FromRow<'r, D::Row>>
    Observed<QueryAs<'q, D, O, Args<D>>>
where
    Args<D>: IntoArguments<D>,
{
    bind!();
    fetch!(O);
}
impl<'q, D: Database, O: Send + Unpin> Observed<QueryScalar<'q, D, O, Args<D>>>
where
    (O,): for<'r> FromRow<'r, D::Row>,
    Args<D>: IntoArguments<D>,
{
    bind!();
    fetch!(O);
}

// An async fn cannot propagate #[track_caller]. Capture the site before
// constructing the future, but enter the tracing scope when polled so an
// explicit sqlite_origin label still encloses the acquire/BEGIN.
#[track_caller]
pub fn begin<D: Database>(
    pool: &::sqlx::Pool<D>,
) -> impl Future<Output = Result<::sqlx::Transaction<'static, D>, Error>> + '_ {
    let site = Location::caller();
    async move { result::<D, _>(pool.begin(), site).await }
}

#[track_caller]
pub fn begin_with<D: Database>(
    pool: &::sqlx::Pool<D>,
    statement: &'static str,
) -> impl Future<Output = Result<::sqlx::Transaction<'static, D>, Error>> {
    let site = Location::caller();
    async move { result::<D, _>(pool.begin_with(statement), site).await }
}

#[track_caller]
pub fn labeled_begin<D: Database>(
    pool: &::sqlx::Pool<D>,
    statement: &'static str,
    label: &'static str,
) -> impl Future<Output = Result<::sqlx::Transaction<'static, D>, Error>> {
    let begin = begin_with(pool, statement);
    async move { sqlite_observe::query_origin(label, begin).await }
}

#[track_caller]
pub fn immediate(
    pool: &::sqlx::SqlitePool,
    label: &'static str,
) -> impl Future<Output = Result<::sqlx::Transaction<'static, ::sqlx::Sqlite>, Error>> {
    let begin = labeled_begin(pool, "BEGIN IMMEDIATE", label);
    #[cfg(any(test, feature = "test-support"))]
    let begin = async move {
        let tx = begin.await?;
        super::fixtures::SqliteWriteLatch::pause(label).await;
        Ok(tx)
    };
    begin
}

#[track_caller]
pub fn acquire<D: Database>(
    pool: &::sqlx::Pool<D>,
) -> impl Future<Output = Result<::sqlx::pool::PoolConnection<D>, Error>> + '_ {
    let site = Location::caller();
    async move { result::<D, _>(pool.acquire(), site).await }
}
pub async fn immediate_conn<'a>(
    conn: &'a mut ::sqlx::SqliteConnection,
    label: &'static str,
) -> Result<::sqlx::Transaction<'a, ::sqlx::Sqlite>, Error> {
    use ::sqlx::Connection as _;
    let begin = result::<::sqlx::Sqlite, _>(conn.begin_with("BEGIN IMMEDIATE"), Location::caller());
    sqlite_observe::query_origin(label, begin).await
}
pub async fn begin_conn<'a, A: ::sqlx::Acquire<'a>>(
    conn: A,
) -> Result<::sqlx::Transaction<'a, A::Database>, Error> {
    result::<A::Database, _>(conn.begin(), Location::caller()).await
}
#[track_caller]
pub fn commit<D: Database>(
    tx: ::sqlx::Transaction<'_, D>,
) -> impl Future<Output = Result<(), Error>> + '_ {
    let site = Location::caller();
    async move { result::<D, _>(tx.commit(), site).await }
}

#[track_caller]
pub fn rollback<D: Database>(
    tx: ::sqlx::Transaction<'_, D>,
) -> impl Future<Output = Result<(), Error>> + '_ {
    let site = Location::caller();
    async move { result::<D, _>(tx.rollback(), site).await }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;

    #[test]
    fn sqlite_observe_query_construction_retains_callsite_across_binds() {
        let expected = line!() + 1;
        let scalar = query_scalar::<::sqlx::Sqlite, i64>("SELECT ?").bind(1);
        assert_eq!(scalar.1.file(), file!());
        assert_eq!(scalar.1.line(), expected);
        let expected = line!() + 1;
        let query = query::<::sqlx::Sqlite>("SELECT ?").bind(2);
        assert_eq!(query.1.line(), expected);
        let expected = line!() + 1;
        let query = query_as::<::sqlx::Sqlite, (i64,)>("SELECT ?").bind(3);
        assert_eq!(query.1.line(), expected);
    }
    #[tokio::test]
    async fn sqlite_observe_store_query_boundary_counts_snapshot_and_not_timeout_twice() {
        let errors = std::sync::Arc::new(sqlite_observe::ErrorCounters::default());
        errors
            .scope(async {
                let dir = tempfile::tempdir().unwrap();
                let obs = sqlite_observe::Observer::new("scope-test".into());
                let installer = obs.clone();
                let options = ::sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(dir.path().join("db.sqlite"))
                    .create_if_missing(true)
                    .journal_mode(::sqlx::sqlite::SqliteJournalMode::Wal);
                let pool = ::sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(2)
                    .after_connect(move |conn, _| {
                        let obs = installer.clone();
                        Box::pin(async move {
                            obs.install(conn).await;
                            Ok(())
                        })
                    })
                    .connect_with(options)
                    .await
                    .unwrap();
                let mut a = pool.acquire().await.unwrap();
                let mut b = pool.acquire().await.unwrap();
                query("CREATE TABLE t(x INTEGER)")
                    .execute(&mut *a)
                    .await
                    .unwrap();
                query("BEGIN IMMEDIATE").execute(&mut *a).await.unwrap();
                {
                    let mut guard = sqlite_observe::BusyTimeoutGuard::new(
                        &mut b,
                        std::time::Duration::from_millis(25),
                    )
                    .await
                    .unwrap();
                    let err = query("INSERT INTO t VALUES (1)")
                        .execute(&mut **guard.connection())
                        .await
                        .context("store write failed")
                        .unwrap_err();
                    assert!(err.chain().any(|e| e.downcast_ref::<Error>().is_some()));
                }
                query("COMMIT").execute(&mut *a).await.unwrap();
                query("INSERT INTO t VALUES (1)")
                    .execute(&mut *a)
                    .await
                    .unwrap();
                query("BEGIN").execute(&mut *b).await.unwrap();
                query("SELECT x FROM t").fetch_all(&mut *b).await.unwrap();
                query("UPDATE t SET x=2").execute(&mut *a).await.unwrap();
                let err = query("UPDATE t SET x=3")
                    .execute(&mut *b)
                    .await
                    .context("deferred transaction")
                    .unwrap_err();
                assert_eq!(
                    err.downcast_ref::<Error>()
                        .unwrap()
                        .as_database_error()
                        .unwrap()
                        .code()
                        .as_deref(),
                    Some("517")
                );
                let snap = obs.drain();
                assert_eq!(
                    errors.drain(),
                    sqlite_observe::ProcessErrors {
                        busy: 0,
                        busy_snapshot: 1,
                        ..Default::default()
                    }
                );
                assert_eq!(snap.rows.iter().map(|r| r.timed_out).sum::<u64>(), 1);
            })
            .await;
    }
}

#[cfg(test)]
#[test]
fn sqlite_observe_store_queries_use_boundary() {
    fn inspect(path: &std::path::Path) {
        if path.is_dir() {
            for child in std::fs::read_dir(path).unwrap() {
                inspect(&child.unwrap().path());
            }
        } else if path.extension().is_some_and(|e| e == "rs")
            && path.file_name().unwrap() != "observed_sql.rs"
        {
            let text = std::fs::read_to_string(path).unwrap();
            for factory in [
                "sqlx::query(",
                "sqlx::query::<",
                "sqlx::query_as(",
                "sqlx::query_as::<",
                "sqlx::query_scalar(",
                "sqlx::query_scalar::<",
            ] {
                assert!(
                    !text.contains(factory),
                    "unobserved store query in {}",
                    path.display()
                );
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    inspect(&root.join("store.rs"));
    inspect(&root.join("store"));
}
