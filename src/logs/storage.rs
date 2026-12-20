use super::data::{Coverage, MAX_SCAN, Metrics, Page};
pub use super::data::{Entry, Query};
use anyhow::{Context as _, Result, ensure};
use base64::Engine as _;
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod aggregate;
mod append;
#[cfg(feature = "full")]
pub(crate) mod diagnostics;
mod wait_cache_daily;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use wait_cache_daily::{
    claim_or_replay_writer_state, encode_wait_cache_otlp, try_replay_claimed_writer_state,
};

const APPLICATION_ID: i64 = 0x43424c47;
const MAX_SEGMENTS: usize = 64;
const PAGE_BYTES: u64 = 4096;

fn detail_segment_limit(policy: &Policy) -> u64 {
    // Reserve 1/8 of each segment (at least 64 KiB; 128 KiB on the 1 MiB
    // minimum) so wait_cache_gaps archival can finalize retired clocks without
    // growing a segment past policy.segment_bytes.
    let reserve = (policy.segment_bytes / 8 / PAGE_BYTES).max(16) * PAGE_BYTES;
    policy.segment_bytes.saturating_sub(reserve)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub schema: u16,
    pub retain_seconds: u64,
    pub rotate_seconds: u64,
    pub segment_bytes: u64,
    pub max_bytes: u64,
    /// Retain sampled owned runtime spans locally instead of returning them
    /// through the Controller. This never suppresses business event delivery.
    pub forward_runtime: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            schema: 1,
            retain_seconds: 7 * 86400,
            rotate_seconds: 86400,
            segment_bytes: 8 * 1024 * 1024,
            max_bytes: 128 * 1024 * 1024,
            forward_runtime: false,
        }
    }
}
impl Policy {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema == 1
                && (60..=90 * 86400).contains(&self.retain_seconds)
                && (60..=86400).contains(&self.rotate_seconds)
                && self.rotate_seconds <= self.retain_seconds,
            "invalid log retention or rotation interval"
        );
        ensure!(
            (1024 * 1024..=64 * 1024 * 1024).contains(&self.segment_bytes)
                && (2 * self.segment_bytes..=4 * 1024 * 1024 * 1024).contains(&self.max_bytes),
            "invalid log storage capacity"
        );
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    schema: u16,
    id: String,
    policy: Policy,
    expired_records: u64,
    capacity_evicted_segments: u64,
    #[serde(default)]
    maintained_ms: i64,
}

pub fn private(path: &Path, directory: bool) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path).context("log path unavailable")?;
    validate_private(&m, directory)?;
    Ok(m)
}

fn validate_private(m: &fs::Metadata, directory: bool) -> Result<()> {
    ensure!(
        !m.is_symlink()
            && (if directory { m.is_dir() } else { m.is_file() })
            && m.uid() == rustix::process::geteuid().as_raw()
            && m.mode() & 0o077 == 0
            && (directory || m.nlink() <= 1),
        "log paths must be private, owned, and free of links"
    );
    Ok(())
}

pub fn private_read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let actual = file.metadata()?;
    // Configuration and health are replaced atomically. Validate the opened
    // descriptor, so either complete owned version is accepted during rename.
    validate_private(&actual, false)?;
    ensure!(
        actual.len() <= limit,
        "private log configuration exceeds limit"
    );
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "private log configuration exceeds limit"
    );
    Ok(bytes)
}

pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if path.try_exists()? {
        private(path, false)?;
    }
    let temporary = path.with_file_name(format!(".logs-{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    let result = (|| {
        file.write_all(&serde_json::to_vec(value)?)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

struct Lock(File);
#[derive(Debug)]
pub struct Busy;
impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("log store busy")
    }
}
impl std::error::Error for Busy {}

/// Type-only diagnostics: SQLite messages and I/O context can carry paths or
/// record contents. Keep those out of the telemetry failure warning.
pub(crate) fn write_error_kind(error: &anyhow::Error) -> String {
    if let Some(rusqlite::Error::SqliteFailure(code, _)) = error.downcast_ref::<rusqlite::Error>() {
        format!("sqlite_{:?}", code.code)
    } else if let Some(error) = error.downcast_ref::<std::io::Error>() {
        format!("io_{:?}", error.kind())
    } else if error.is::<Busy>() {
        "store_busy".into()
    } else if error.is::<serde_json::Error>() {
        "invalid_configuration".into()
    } else {
        "storage_integrity_or_policy".into()
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

#[derive(Clone)]
pub struct SqliteStore {
    pub directory: PathBuf,
}
#[derive(Clone, Debug, Serialize)]
pub struct StoreSummary {
    /// Internal cache identity, not a diagnostic response field.
    #[serde(skip)]
    pub store_id: String,
    pub bytes_used: u64,
    pub segment_count: usize,
    pub policy: Policy,
    pub expired_records: u64,
    pub capacity_evicted_segments: u64,
    pub maintained_ms: i64,
    pub oldest_record_ms: Option<i64>,
}

#[derive(Clone)]
struct Segment {
    path: PathBuf,
    created_ms: i64,
    bytes: u64,
}

fn query_deadline(db: &mut Connection, started: Instant) -> rusqlite::Result<()> {
    query_deadline_until(db, started + Duration::from_secs(5))
}

fn query_deadline_until(db: &mut Connection, until: Instant) -> rusqlite::Result<()> {
    // Enforce the budget inside SQLite too: a filter with no matches may do
    // substantial work without ever yielding a row to the outer scan loop.
    db.progress_handler(1000, Some(move || Instant::now() >= until))
}

fn query_step<T>(result: rusqlite::Result<T>, coverage: &mut Coverage) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::OperationInterrupted =>
        {
            coverage.truncated = true;
            coverage.issues.push("query_budget_exhausted".into());
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

impl SqliteStore {
    pub fn open(directory: PathBuf, create: bool) -> Result<Self> {
        Self::open_with_policy(directory, create, Policy::default())
    }

    /// Supply an initial policy for a new store. Existing owners keep their policy.
    pub fn open_with_policy(directory: PathBuf, create: bool, policy: Policy) -> Result<Self> {
        ensure!(
            directory.is_absolute() && directory.file_name().is_some(),
            "log directory must be an absolute child directory"
        );
        // A configured data-directory alias (e.g. /var/lib/matrix) can be a
        // symlink. SQLite NOFOLLOW rejects links anywhere in a database path,
        // not just its filename. Resolve only the parent; the store directory
        // itself and all its files must still pass the private, link-free checks.
        let directory = directory
            .parent()
            .unwrap()
            .canonicalize()?
            .join(directory.file_name().unwrap());
        if create && !directory.try_exists()? {
            match fs::DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error).context("creating private log directory"),
            }
        }
        private(&directory, true)?;
        let store = Self { directory };
        // Opening an established store never waits behind a diagnostic scan.
        // Only first initialization needs serialization with other creators.
        if create && !store.directory.join("store.json").try_exists()? {
            let _lock = match store.lock(true) {
                Ok(lock) => lock,
                Err(error) if error.is::<Busy>() && store.state().is_ok() => return Ok(store),
                Err(error) => return Err(error),
            };
            if !store.directory.join("store.json").try_exists()? {
                policy.validate()?;
                store.save(&State {
                    schema: 1,
                    id: uuid::Uuid::new_v4().simple().to_string(),
                    policy,
                    expired_records: 0,
                    capacity_evicted_segments: 0,
                    maintained_ms: 0,
                })?;
            }
        }
        store.state()?;
        Ok(store)
    }
    // Shared for the existing wait/cache daily reader (which calls
    // lock(false)); only first initialization can create the lock file.
    // All mutations of an initialized store use lock_exclusive(false).
    fn lock(&self, create: bool) -> Result<Lock> {
        if create {
            self.lock_exclusive(true)
        } else {
            self.lock_shared()
        }
    }

    fn lock_exclusive(&self, create: bool) -> Result<Lock> {
        self.acquire_lock(create, false, Duration::from_millis(500))
    }

    fn lock_shared(&self) -> Result<Lock> {
        self.acquire_lock(false, true, Duration::from_millis(200))
    }

    fn acquire_lock(&self, create: bool, shared: bool, wait: Duration) -> Result<Lock> {
        private(&self.directory, true)?;
        let path = self.directory.join(".logs.lock");
        if path.try_exists()? {
            private(&path, false)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(create)
            .create(create)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        let expected = private(&path, false)?;
        let actual = file.metadata()?;
        ensure!(
            actual.ino() == expected.ino() && actual.dev() == expected.dev(),
            "log lock changed"
        );
        let start = Instant::now();
        loop {
            let result = if shared {
                fs2::FileExt::try_lock_shared(&file)
            } else {
                fs2::FileExt::try_lock_exclusive(&file)
            };
            match result {
                Ok(()) => return Ok(Lock(file)),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && start.elapsed() < wait => {
                    std::thread::sleep(
                        Duration::from_millis(5).min(wait.saturating_sub(start.elapsed())),
                    )
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Err(Busy.into()),
                Err(_) => anyhow::bail!("log store lock unavailable"),
            }
        }
    }
    fn state(&self) -> Result<State> {
        let state: State = serde_json::from_slice(&private_read(
            &self.directory.join("store.json"),
            16 * 1024,
        )?)
        .context("invalid log store configuration")?;
        ensure!(
            state.schema == 1 && state.id.len() == 32,
            "unsupported log store"
        );
        state.policy.validate()?;
        Ok(state)
    }
    fn save(&self, state: &State) -> Result<()> {
        atomic_json(&self.directory.join("store.json"), state)
    }
    pub fn policy(&self) -> Result<Policy> {
        Ok(self.state()?.policy)
    }
    pub fn configure(&self, policy: Policy) -> Result<()> {
        policy.validate()?;
        let _lock = self.lock_exclusive(false)?;
        let mut state = self.state()?;
        state.policy = policy;
        self.save(&state)
    }
    fn segments(&self) -> Result<Vec<Segment>> {
        let mut segments = Vec::new();
        for (index, entry) in fs::read_dir(&self.directory)?.enumerate() {
            ensure!(index < 16384, "log directory inventory exceeds bounds");
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(id) = name
                .strip_prefix("otel-")
                .and_then(|s| s.strip_suffix(".sqlite"))
            else {
                continue;
            };
            let Some((stamp, nonce)) = id.split_once('-') else {
                continue;
            };
            if stamp.len() != 16
                || nonce.len() != 16
                || !stamp.bytes().all(|b| b.is_ascii_digit())
                || !nonce.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let m = private(&entry.path(), false)?;
            segments.push(Segment {
                path: entry.path(),
                created_ms: stamp.parse()?,
                bytes: m.len(),
            });
            ensure!(
                segments.len() <= MAX_SEGMENTS + 1,
                "too many log segments; maintenance required"
            );
        }
        segments.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(segments)
    }
    fn connection(path: &Path, write: bool) -> Result<Connection> {
        Self::connection_bounded(path, write, None)
    }

    fn connection_bounded(
        path: &Path,
        write: bool,
        deadline: Option<Instant>,
    ) -> Result<Connection> {
        private(path, false)?;
        for suffix in ["-journal", "-wal", "-shm"] {
            let side = PathBuf::from(format!("{}{suffix}", path.display()));
            if side.try_exists()? {
                private(&side, false)?;
            }
        }
        let flags = if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let mut connection = Connection::open_with_flags(
            path,
            flags | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        connection.busy_timeout(deadline.map_or(Duration::from_millis(250), |_| Duration::ZERO))?;
        if let Some(deadline) = deadline {
            query_deadline_until(&mut connection, deadline)?;
        }
        connection.pragma_update(None, "trusted_schema", false)?;
        ensure!(
            connection.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))?
                == APPLICATION_ID
                && connection.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?
                    == 1,
            "unrecognized log database; preserved without modification"
        );
        Ok(connection)
    }
    fn create_segment(&self, now: i64, policy: &Policy) -> Result<Segment> {
        let path = self.directory.join(format!(
            "otel-{now:016}-{:016x}.sqlite",
            rand::random::<u64>()
        ));
        let temporary = path.with_extension("creating");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temporary)?;
        let connection = Connection::open_with_flags(
            &temporary,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        connection.execute_batch("PRAGMA page_size=4096; PRAGMA auto_vacuum=FULL; PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;
            CREATE TABLE entries(id TEXT PRIMARY KEY, observed_ms INTEGER NOT NULL, timestamp_ms INTEGER NOT NULL, signal TEXT NOT NULL, severity INTEGER NOT NULL, event TEXT NOT NULL, service TEXT NOT NULL, session TEXT NOT NULL, machine TEXT NOT NULL, environment TEXT NOT NULL, trace_id TEXT NOT NULL, duration_ms REAL, body TEXT NOT NULL, protobuf BLOB NOT NULL);
            CREATE INDEX entries_time ON entries(observed_ms,id);
            CREATE INDEX entries_session ON entries(session,observed_ms);
            CREATE INDEX entries_trace ON entries(trace_id,observed_ms);
            CREATE TABLE wait_cache_incomplete_days(day INTEGER PRIMARY KEY) WITHOUT ROWID;")?;
        connection.pragma_update(None, "application_id", APPLICATION_ID)?;
        connection.pragma_update(None, "user_version", 1)?;
        connection.pragma_update(None, "max_page_count", policy.segment_bytes / PAGE_BYTES)?;
        drop(connection);
        fs::rename(&temporary, &path)?;
        File::open(&self.directory)?.sync_all()?;
        Ok(Segment {
            bytes: private(&path, false)?.len(),
            path,
            created_ms: now,
        })
    }
    fn remove(&self, segment: &Segment, now: i64) -> Result<()> {
        // Verify ownership and the application marker before every unlink.
        // The store lock excludes all Cowboy readers/writers; connections are
        // closed between batches, so rotation never unlinks an active database.
        let db = Self::connection(&segment.path, true)?;
        let incomplete_days = wait_cache_daily::read_segment_incomplete_days(&db, None, None)?;
        drop(db);
        if !incomplete_days.is_empty() {
            // Preserve durable export-suppression markers before discarding
            // the primary segment that recorded a failed sidecar write.
            wait_cache_daily::Health::ensure_degraded_days(&self.directory, now, &incomplete_days)?;
        }
        for suffix in ["-journal", "-wal", "-shm", ""] {
            let path = PathBuf::from(format!("{}{suffix}", segment.path.display()));
            if path.try_exists()? {
                private(&path, false)?;
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
    fn prune(&self, state: &mut State, now: i64) -> Result<()> {
        let cutoff = now.saturating_sub(state.policy.retain_seconds as i64 * 1000);
        let before = (state.expired_records, state.capacity_evicted_segments);
        let mut segments = self.segments()?;
        for segment in &segments {
            let db = Self::connection(&segment.path, true)?;
            db.pragma_update(None, "foreign_keys", true)?;
            // Time-to-live is exact per observed record, not a whole-day grace.
            let removed = db.execute("DELETE FROM entries WHERE observed_ms < ?1", [cutoff])?;
            state.expired_records += removed as u64;
            let empty: bool =
                db.query_row("SELECT NOT EXISTS(SELECT 1 FROM entries)", [], |r| r.get(0))?;
            drop(db);
            if empty {
                self.remove(segment, now)?;
            }
        }
        segments = self.segments()?;
        let space = wait_cache_daily::Space::read(&self.directory, &state.policy, false);
        let primary_limit = space.primary_limit(&state.policy);
        while !segments.is_empty()
            && (segments.iter().map(|s| s.bytes).sum::<u64>() > primary_limit
                || segments.len() > MAX_SEGMENTS)
        {
            self.remove(&segments.remove(0), now)?;
            state.capacity_evicted_segments += 1;
        }
        if before != (state.expired_records, state.capacity_evicted_segments) {
            self.save(state)?;
        }
        Ok(())
    }
    pub fn maintain(&self, now: i64) -> Result<()> {
        self.maintenance(now, false)
    }
    pub fn maintain_if_due(&self, now: i64) -> Result<()> {
        self.maintenance(now, true)
    }
    fn maintenance(&self, now: i64, if_due: bool) -> Result<()> {
        let _lock = self.lock_exclusive(false)?;
        let mut state = self.state()?;
        if if_due && now >= state.maintained_ms && now - state.maintained_ms < 30_000 {
            return Ok(());
        }
        // Creation happens under this same lock. An interrupted initializer
        // cannot leave a recognized half-schema database blocking all writers.
        for entry in fs::read_dir(&self.directory)?.take(8192) {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let base = name.strip_suffix("-journal").unwrap_or(&name);
            if let Some(id) = base
                .strip_prefix("otel-")
                .and_then(|s| s.strip_suffix(".creating"))
                && let Some((stamp, nonce)) = id.split_once('-')
                && stamp.len() == 16
                && stamp.bytes().all(|b| b.is_ascii_digit())
                && nonce.len() == 16
                && nonce.bytes().all(|b| b.is_ascii_hexdigit())
            {
                private(&entry.path(), false)?;
                fs::remove_file(entry.path())?;
            }
            if let Some(id) = name
                .strip_prefix(".logs-")
                .and_then(|s| s.strip_suffix(".tmp"))
                && id.len() == 32
                && id.bytes().all(|b| b.is_ascii_hexdigit())
            {
                let meta = private(&entry.path(), false)?;
                if meta
                    .modified()?
                    .elapsed()
                    .is_ok_and(|v| v > Duration::from_secs(3600))
                {
                    fs::remove_file(entry.path())?;
                }
            }
        }
        if wait_cache_daily::maintain(self, &state.policy, now).is_err() {
            let _ = wait_cache_daily::Health::record_maintenance_failure(&self.directory, now);
        }
        self.prune(&mut state, now)?;
        super::capture::cleanup_health(
            &self.directory,
            now - state.policy.retain_seconds as i64 * 1000,
        )?;
        state.maintained_ms = now;
        self.save(&state)
    }
    /// Content-free inventory; neither initialization nor maintenance is needed
    /// to observe an established store.
    pub fn summary(&self) -> Result<StoreSummary> {
        let _lock = self.lock_shared()?;
        let state = self.state()?;
        let segments = self.segments()?;
        let until = Instant::now() + Duration::from_millis(1500);
        let mut oldest_record_ms: Option<i64> = None;
        for segment in &segments {
            ensure!(Instant::now() < until, "log summary deadline exhausted");
            let mut db = Self::connection(&segment.path, false)?;
            query_deadline_until(&mut db, until)?;
            let oldest: Option<i64> =
                db.query_row("SELECT min(observed_ms) FROM entries", [], |r| r.get(0))?;
            if let Some(at) = oldest {
                oldest_record_ms = Some(oldest_record_ms.map_or(at, |old| old.min(at)));
            }
        }
        Ok(StoreSummary {
            store_id: state.id,
            bytes_used: segments
                .iter()
                .map(|s| s.bytes)
                .sum::<u64>()
                .saturating_add(
                    wait_cache_daily::Space::read(&self.directory, &state.policy, false).bytes(),
                ),
            segment_count: segments.len(),
            policy: state.policy,
            expired_records: state.expired_records,
            capacity_evicted_segments: state.capacity_evicted_segments,
            maintained_ms: state.maintained_ms,
            oldest_record_ms,
        })
    }

    pub fn status(&self) -> Result<serde_json::Value> {
        let _lock = self.lock_shared()?;
        let state = self.state()?;
        let segments = self.segments()?;
        let health = super::capture::read_health(&self.directory)?;
        let rollup = wait_cache_daily::Space::read(&self.directory, &state.policy, false);
        let retained_bytes = segments
            .iter()
            .map(|s| s.bytes)
            .sum::<u64>()
            .saturating_add(rollup.bytes());
        Ok(
            serde_json::json!({"schema":"cowboy.logs.status/v1","store_id":state.id,"directory":self.directory,"policy":state.policy,"retained_bytes":retained_bytes,"wait_cache_rollup":rollup,"segments":segments.len(),"expired_records":state.expired_records,"capacity_evicted_segments":state.capacity_evicted_segments,"maintained_ms":state.maintained_ms,"maintenance_interval_seconds":30,"writers":health.writers,"writer_history":health.summary,"writer_inventory_truncated":health.inventory_truncated}),
        )
    }
    pub fn query(&self, query: &Query) -> Result<Page> {
        self.query_with_deadline(query, Duration::from_secs(5))
    }

    pub fn query_with_deadline(&self, query: &Query, deadline: Duration) -> Result<Page> {
        query.validate()?;
        let until = Instant::now() + deadline;
        let _lock = if deadline >= Duration::from_millis(200) {
            self.lock_shared()?
        } else {
            self.acquire_lock(false, true, deadline)?
        };
        let state = self.state()?;
        let (query, position) = decode_cursor(query, &state.id)?;
        let mut items = Vec::new();
        let mut coverage =
            self.scan(&query, position.as_ref(), query.limit + 1, until, |entry| {
                items.push(entry);
                items.sort_by(|a, b| (b.observed_ms, &b.id).cmp(&(a.observed_ms, &a.id)));
                items.truncate(query.limit + 1);
            })?;
        let more = items.len() > query.limit;
        items.truncate(query.limit);
        let next_cursor = if more {
            items
                .last()
                .map(|e| encode_cursor(&query, &state.id, e))
                .transpose()?
        } else {
            None
        };
        if Instant::now() >= until {
            coverage.truncated = true;
            if !coverage
                .issues
                .iter()
                .any(|issue| issue == "query_budget_exhausted")
            {
                coverage.issues.push("query_budget_exhausted".into());
            }
        } else if wait_cache_daily::enrich(&self.directory, &mut items).is_err() {
            coverage.issues.push("wait_cache_rollup_unavailable".into());
        }
        if !query.include_protobuf {
            for e in &mut items {
                e.protobuf.clear();
            }
        }
        coverage.truncated |= more;
        Ok(Page {
            schema: "cowboy.logs.page/v1".into(),
            items,
            next_cursor,
            coverage,
        })
    }
    pub fn metrics(&self, query: &Query) -> Result<Metrics> {
        query.validate()?;
        ensure!(query.after.is_none(), "metrics do not accept a page cursor");
        let _lock = self.lock_shared()?;
        let mut groups = std::collections::BTreeMap::new();
        let coverage = self.aggregate(query, &mut groups)?;
        for series in groups.values_mut() {
            series.p50_ms = super::analysis::percentile(series, 50);
            series.p95_ms = super::analysis::percentile(series, 95);
        }
        Ok(Metrics {
            schema: "cowboy.logs.metrics/v1".into(),
            from_ms: query.from_ms,
            to_ms: query.to_ms,
            groups,
            coverage,
        })
    }
    fn scan(
        &self,
        query: &Query,
        position: Option<&(i64, String)>,
        per_segment: usize,
        until: Instant,
        mut accept: impl FnMut(Entry),
    ) -> Result<Coverage> {
        let state = self.state()?;
        let segments = self.segments()?;
        let mut coverage = Coverage {
            segments: segments.len(),
            retained_bytes: segments
                .iter()
                .map(|s| s.bytes)
                .sum::<u64>()
                .saturating_add(
                    wait_cache_daily::Space::read(&self.directory, &state.policy, false).bytes(),
                ),
            expired_records: state.expired_records,
            capacity_evicted_segments: state.capacity_evicted_segments,
            ..Default::default()
        };
        coverage.issues = super::capture::health_issues(&self.directory, query.from_ms)?;
        let mut bytes = 0usize;
        for segment in segments.iter().rev() {
            if Instant::now() >= until {
                coverage.truncated = true;
                coverage.issues.push("query_budget_exhausted".into());
                return Ok(coverage);
            }
            let mut db = Self::connection(&segment.path, false)?;
            query_deadline_until(&mut db, until)?;
            let limits: rusqlite::Result<(Option<i64>, Option<i64>)> = db.query_row(
                "SELECT min(observed_ms),max(observed_ms) FROM entries",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            );
            let Some((lo, hi)) = query_step(limits, &mut coverage)? else {
                return Ok(coverage);
            };
            if let Some(lo) = lo {
                coverage.oldest_observed_ms =
                    Some(coverage.oldest_observed_ms.map_or(lo, |v| v.min(lo)));
            }
            if let Some(hi) = hi {
                coverage.newest_observed_ms =
                    Some(coverage.newest_observed_ms.map_or(hi, |v| v.max(hi)));
            }
            let gap = wait_cache_daily::gap_projection(&db)?;
            let sql = format!(
                "SELECT id,observed_ms,timestamp_ms,signal,severity,event,service,session,machine,environment,trace_id,duration_ms,body,protobuf,{gap} FROM entries WHERE observed_ms>=?1 AND observed_ms<?2 AND (?3 IS NULL OR session=?3) AND (?4 IS NULL OR machine=?4) AND (?5 IS NULL OR environment=?5) AND (?6 IS NULL OR trace_id=?6) AND (?7 IS NULL OR event=?7) AND (?8 IS NULL OR service=?8) AND (?9 IS NULL OR signal=?9) AND severity>=?10 AND (?11 IS NULL OR instr(body,?11)>0 OR instr(event,?11)>0) AND (?12 IS NULL OR (observed_ms,id)<(?12,?13)) AND (?15 IS NULL OR id=?15) ORDER BY observed_ms DESC,id DESC LIMIT ?14"
            );
            let Some(mut statement) = query_step(db.prepare(&sql), &mut coverage)? else {
                return Ok(coverage);
            };
            let rows = statement.query_map(
                params![
                    query.from_ms,
                    query.to_ms,
                    query.session,
                    query.machine,
                    query.environment,
                    query.trace_id,
                    query.event,
                    query.service,
                    query.signal,
                    query.min_severity,
                    query.contains,
                    position.map(|p| p.0),
                    position.map(|p| &p.1),
                    per_segment as i64 + 1,
                    query.id
                ],
                |r| {
                    let entry = Entry {
                        id: r.get(0)?,
                        observed_ms: r.get(1)?,
                        timestamp_ms: r.get(2)?,
                        signal: r.get(3)?,
                        severity: r.get(4)?,
                        event: r.get(5)?,
                        service: r.get(6)?,
                        session: r.get(7)?,
                        machine: r.get(8)?,
                        environment: r.get(9)?,
                        trace_id: r.get(10)?,
                        duration_ms: r.get(11)?,
                        body: r.get(12)?,
                        protobuf: r.get(13)?,
                        attributes: Default::default(),
                        metric: None,
                    };
                    Ok((entry, r.get::<_, Option<i64>>(14)?))
                },
            )?;
            for (index, row) in rows.enumerate() {
                if index >= per_segment {
                    coverage.truncated = true;
                    break;
                }
                let Some((mut row, gap)) = query_step(row, &mut coverage)? else {
                    return Ok(coverage);
                };
                if let Some(gap) = gap {
                    wait_cache_daily::add_gap_fields(&mut row, gap)?;
                } else {
                    row.project_attributes()?;
                }
                bytes += row.protobuf.len() + row.body.len();
                if coverage.scanned >= MAX_SCAN
                    || bytes > 16 * 1024 * 1024
                    || Instant::now() >= until
                {
                    coverage.truncated = true;
                    coverage.issues.push("query_budget_exhausted".into());
                    return Ok(coverage);
                }
                coverage.scanned += 1;
                accept(row);
            }
        }
        if coverage
            .oldest_observed_ms
            .is_none_or(|v| query.from_ms < v)
        {
            coverage
                .issues
                .push("requested_window_precedes_retained_evidence".into());
        }
        Ok(coverage)
    }
}

#[test]
fn sqlite_deadline_interrupts_work_that_never_yields_a_matching_record() {
    let mut db = Connection::open_in_memory().unwrap();
    query_deadline(&mut db, Instant::now() - Duration::from_secs(6)).unwrap();
    let result: rusqlite::Result<i64> = db.query_row(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<1000000) SELECT count(*) FROM n WHERE x<0",
        [], |row| row.get(0),
    );
    let mut coverage = Coverage::default();
    assert!(query_step(result, &mut coverage).unwrap().is_none());
    assert!(coverage.truncated);
    assert_eq!(coverage.issues, ["query_budget_exhausted"]);
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    store: String,
    filter: String,
    from: i64,
    to: i64,
    at: i64,
    id: String,
}
fn filter_hash(query: &Query) -> Result<String> {
    let mut query = query.clone();
    query.from_ms = 0;
    query.to_ms = 0;
    query.after = None;
    query.limit = 1;
    query.include_protobuf = false;
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&query)?)))
}
fn encode_cursor(query: &Query, store: &str, e: &Entry) -> Result<String> {
    Ok(
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
            store: store.into(),
            filter: filter_hash(query)?,
            from: query.from_ms,
            to: query.to_ms,
            at: e.observed_ms,
            id: e.id.clone(),
        })?),
    )
}
fn decode_cursor(query: &Query, store: &str) -> Result<(Query, Option<(i64, String)>)> {
    let mut query = query.clone();
    let Some(after) = query.after.take() else {
        return Ok((query, None));
    };
    let cursor: Cursor =
        serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(after)?)?;
    ensure!(
        cursor.store == store && cursor.filter == filter_hash(&query)? && cursor.id.len() == 32,
        "cursor belongs to another store or query"
    );
    query.from_ms = cursor.from;
    query.to_ms = cursor.to;
    query.validate()?;
    Ok((query, Some((cursor.at, cursor.id))))
}

#[cfg(feature = "full")]
impl super::EvidenceSink for SqliteStore {
    fn write(&mut self, records: &str, now: i64) -> Result<()> {
        ensure!(
            records.len() <= 1024 * 1024,
            "telemetry batch exceeds bounds"
        );
        let mut entries = Vec::new();
        for line in records.lines() {
            ensure!(
                line.len() <= super::data::MAX_RECORD_BYTES,
                "telemetry record exceeds bounds"
            );
            entries.push(Entry::legacy(&serde_json::from_str(line)?, now)?);
        }
        self.append(&entries, now)
    }
    fn maintain(&mut self, now: i64) -> Result<()> {
        SqliteStore::maintain_if_due(self, now)
    }
}

/// One connection and durable transaction per chunk: up to 32 records whose
/// size estimate (as in `append`) still fits one segment, and at least one.
fn transaction_chunks<T>(items: &[T], segment_bytes: u64, size: impl Fn(&T) -> u64) -> Vec<&[T]> {
    let mut chunks = Vec::new();
    let mut rest = items;
    while !rest.is_empty() {
        let mut take = 0;
        let mut estimate = 32 * 1024;
        while take < rest.len().min(32) {
            let cost = size(&rest[take]) * 2;
            if take > 0 && estimate + cost > segment_bytes {
                break;
            }
            estimate += cost;
            take += 1;
        }
        let (chunk, tail) = rest.split_at(take);
        chunks.push(chunk);
        rest = tail;
    }
    chunks
}

#[cfg(test)]
mod transaction_chunk_tests {
    use super::transaction_chunks;

    #[test]
    fn chunks_hold_at_most_32_records_within_a_segment() {
        let small = vec![1024_u64; 70];
        let lengths: Vec<_> = transaction_chunks(&small, 16 << 20, |s| *s)
            .iter()
            .map(|c| c.len())
            .collect();
        assert_eq!(lengths, [32, 32, 6]);
        // Records near the 64 KiB bound in a 1 MiB segment.
        let large = vec![70_000_u64; 16];
        let chunks = transaction_chunks(&large, 1 << 20, |s| *s);
        assert!(
            chunks
                .iter()
                .all(|c| 32 * 1024 + c.iter().sum::<u64>() * 2 <= 1 << 20)
        );
        assert_eq!(chunks.iter().map(|c| c.len()).sum::<usize>(), 16);
        // One record never fitting is still written alone, as before.
        assert_eq!(
            transaction_chunks(&[2_000_000_u64], 1 << 20, |s| *s).len(),
            1
        );
    }
}

#[cfg(test)]
mod shared_reader_tests {
    use super::*;

    #[test]
    fn shared_queries_coexist_and_append_retries_before_committing() {
        let temp = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(temp.path().join("logs"), true).unwrap();
        let query: Query = serde_json::from_value(serde_json::json!({
            "from_ms": 1, "to_ms": 100, "limit": 10
        }))
        .unwrap();
        let first = store.lock_shared().unwrap();
        assert!(
            store
                .query_with_deadline(&query, Duration::from_millis(100))
                .is_ok()
        );
        assert!(store.summary().is_ok());
        assert!(store.wait_cache_daily(1, 100).is_ok());
        let entry = Entry::legacy(
            &serde_json::json!({
                "kind":"log", "message":"fixture"
            }),
            10,
        )
        .unwrap();
        std::thread::scope(|scope| {
            let (ready, started) = std::sync::mpsc::channel();
            let store = &store;
            let writer = scope.spawn(move || {
                ready.send(()).unwrap();
                store.append(&[entry], 10)
            });
            started.recv().unwrap();
            // Hold past the first exclusive lock wait. Only the retry may commit.
            std::thread::sleep(Duration::from_millis(600));
            drop(first);
            writer.join().unwrap().unwrap();
        });
        let page = store.query(&query).unwrap();
        assert_eq!(page.items.len(), 1);
        let summary = store.summary().unwrap();
        assert_eq!(summary.segment_count, 1);
        assert_eq!(summary.oldest_record_ms, Some(10));
        assert!(summary.bytes_used > 0);
        let expired = store.query_with_deadline(&query, Duration::ZERO).unwrap();
        assert!(expired.coverage.truncated);
    }
}
