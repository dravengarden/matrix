use crate::{
    Observer, Snapshot,
    completion::CompletionSlot,
    holder::{Holder, Slot},
    now,
    origin::SourceSite,
    stats::{Cell, Fingerprint, SLOTS},
};
use crossbeam_queue::ArrayQueue;
use libsqlite3_sys as ffi;
use std::{
    cell::UnsafeCell,
    ffi::{CStr, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*},
    },
};

#[derive(Clone, Copy, Default)]
struct Statement {
    key: Fingerprint,
    index: usize,
    start: u64,
    wait: u64,
    holder: Holder,
    longest: u64,
    sampled: Holder,
    sampled_ns: u64,
    unknown_ns: u64,
    timed_out: bool,
    active: bool,
    site: SourceSite,
    completion_token: u64,
}

/// One completed PROFILE -> next top-level STMT boundary while the same
/// physical connection still holds the write lock. No cross-thread span
/// references or callback allocations are needed.
#[derive(Clone, Copy, Default)]
struct Endpoint {
    at: u64,
    fingerprint: u64,
    site: SourceSite,
    completion_token: u64,
}

#[derive(Clone, Copy, Default)]
struct IdleGap {
    ns: u64,
    from: Endpoint,
    to: Endpoint,
    next_dispatch_ns: Option<u64>,
    previous_return_ns: Option<u64>,
}

#[derive(Clone, Copy)]
struct Hold {
    key: Fingerprint,
    index: usize,
    start: u64,
    count: u64,
    exec: u64,
    last_profile: Endpoint,
    longest_gap: IdleGap,
}
impl Hold {
    fn next_statement(&mut self, next: Endpoint, first_poll: u64, completion: &CompletionSlot) {
        let prev = self.last_profile;
        let ns = next.at.saturating_sub(prev.at);
        if prev.at != 0 && ns > self.longest_gap.ns {
            let ordered = prev.at <= first_poll && first_poll <= next.at;
            self.longest_gap = IdleGap {
                ns,
                from: prev,
                to: next,
                // If both statements come from one SQLx execution the first
                // poll predates PROFILE. Do not misattribute that gap.
                next_dispatch_ns: ordered.then(|| next.at - first_poll),
                // Some single-row SQLx reads return before resetting the
                // statement (PROFILE). Zero means the return was no later
                // than PROFILE; a missing mark is never interpreted as zero.
                previous_return_ns: ordered
                    .then(|| completion.returned_at(prev.completion_token))
                    .flatten()
                    .filter(|returned| *returned <= first_poll)
                    .map(|returned| returned.saturating_sub(prev.at)),
            };
        }
    }
}
#[derive(Default)]
struct Local {
    statement: Statement,
    hold: Option<Hold>,
    completion_token: u64,
}
pub(crate) struct ConnState {
    pub(crate) id: u64,
    holder: Arc<Slot>,
    retired: Weak<ArrayQueue<Arc<ConnState>>>,
    retired_dropped: Arc<AtomicU64>,
    pub(crate) closed: AtomicBool,
    disabled: AtomicBool,
    pub(crate) timeout: AtomicU32,
    pub(crate) action_ns: AtomicU64,
    pub(crate) action_setup_ns: AtomicU64,
    completion: Arc<CompletionSlot>,
    reader_handoff: Option<Arc<crate::reader_handoff::ReaderHandoff>>,
    cells: Box<[Cell]>,
    local: UnsafeCell<Local>,
    ring: ArrayQueue<RawOutlier>,
    dropped: AtomicU64,
}
// SAFETY: local is exclusively accessed by SQLite's serialized callbacks,
// under SQLx's connection ownership. Other threads access only atomics,
// OnceLock-published immutable keys and the concurrent ring.
unsafe impl Sync for ConnState {}

#[derive(Clone, Copy)]
struct RawOutlier {
    kind: &'static str,
    key: Fingerprint,
    holder: Holder,
    hold: u64,
    wait: u64,
    exec: u64,
    count: u64,
    sql: u64,
    action: u64,
    action_setup: u64,
    gap: IdleGap,
    last: u64,
    timed_out: bool,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Outlier {
    pub kind: &'static str,
    pub connection: u64,
    pub fingerprint: u64,
    pub summary: String,
    pub origin: String,
    pub holder_connection: u64,
    pub holder_fingerprint: u64,
    pub holder_start_ns: u64,
    pub holder_summary: String,
    pub holder_origin: String,
    pub hold_ms: f64,
    pub wait_ms: f64,
    pub exec_ms: f64,
    pub stmt_count: u64,
    pub sql_exec_ms: f64,
    pub idle_ms: f64,
    pub action_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_setup_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longest_idle_gap_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap_from_fingerprint: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap_to_fingerprint: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap_from_site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap_to_site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap_next_dispatch_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap_previous_return_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap_ended_at_ms: Option<i64>,
    pub last_fingerprint: u64,
    pub busy_timeout: bool,
    pub error_code: Option<i32>,
}
fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

/// The local observation clock, estimated from this process's monotonic
/// gap endpoint at drain time. Not a cross-host clock or exact wall time.
fn local_wall_ms(at: u64) -> Option<i64> {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let elapsed = Duration::from_nanos(now().saturating_sub(at));
    let wall = SystemTime::now().checked_sub(elapsed)?;
    i64::try_from(wall.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
}

impl ConnState {
    pub(crate) fn observed(&self) -> bool {
        !self.closed.load(Acquire) && !self.disabled.load(Relaxed)
    }
    pub(crate) fn observation_missing(&self) -> bool {
        self.disabled.load(Relaxed) && !self.closed.load(Acquire)
    }
    pub(crate) fn holds_write_lock(&self) -> bool {
        self.observed() && self.holder.read().connection == self.id
    }
    fn fingerprint(&self, sql: &[u8], origin: [u8; 80]) -> (usize, Fingerprint) {
        let hash = Fingerprint::hash(sql);
        for offset in 0..SLOTS - 1 {
            let i = (hash as usize).wrapping_add(offset) % (SLOTS - 1);
            let key = self.cells[i]
                .key
                .get_or_init(|| Fingerprint::new(sql, hash, origin));
            if key.hash == hash && key.origin == origin {
                return (i, *key);
            }
        }
        (
            SLOTS - 1,
            Fingerprint {
                hash,
                origin,
                ..Default::default()
            },
        )
    }
    fn disable(&self) {
        if !self.disabled.swap(true, Relaxed) {
            crate::OBSERVED_WORKER.with(|v| v.set(false));
            self.dropped.fetch_add(1, Relaxed);
            self.holder.clear(self.id);
        }
    }
    fn outlier(&self, value: RawOutlier) {
        if self.ring.force_push(value).is_some() {
            self.dropped.fetch_add(1, Relaxed);
        }
    }
    fn finish_hold(&self, h: Hold, at: u64, last: u64) {
        let duration = at.saturating_sub(h.start);
        self.cells[h.index]
            .hold
            .add(duration, duration > 100_000_000);
        self.holder.clear(self.id);
        if duration > 500_000_000 {
            let idle = duration.saturating_sub(h.exec);
            let action = self.action_ns.load(Relaxed).min(idle);
            self.outlier(RawOutlier {
                kind: "hold",
                key: h.key,
                holder: Holder {
                    connection: self.id,
                    fingerprint: h.key.hash,
                    start_ns: h.start,
                    key_index: h.index as u64,
                    key: h.key,
                },
                hold: duration,
                wait: 0,
                exec: 0,
                count: h.count,
                sql: h.exec,
                action,
                action_setup: self
                    .action_setup_ns
                    .load(Relaxed)
                    .min(idle.saturating_sub(action)),
                gap: h.longest_gap,
                last,
                timed_out: false,
            });
        }
    }
    fn profile(&self, local: &mut Local, stmt: *mut ffi::sqlite3_stmt) {
        let s = &mut local.statement;
        if !s.active {
            return;
        }
        s.active = false;
        let at = now();
        if let Some(reader) = &self.reader_handoff {
            reader.profile(at);
        }
        let exec = at.saturating_sub(s.start).saturating_sub(s.wait);
        let cell = &self.cells[s.index];
        cell.exec.add(exec, false);
        if s.wait > 0 {
            cell.wait.add(s.wait, s.wait > 50_000_000);
        }
        // SAFETY: SQLite supplies a live statement and database during PROFILE.
        let (txn_state, readonly, autocommit) = unsafe {
            (
                ffi::sqlite3_txn_state(ffi::sqlite3_db_handle(stmt), c"main".as_ptr()),
                ffi::sqlite3_stmt_readonly(stmt) != 0,
                ffi::sqlite3_get_autocommit(ffi::sqlite3_db_handle(stmt)) != 0,
            )
        };
        let writing = txn_state == ffi::SQLITE_TXN_WRITE && !autocommit;
        let mut autocommit_hold = 0;
        if local.hold.is_none() && writing {
            let start = at.saturating_sub(exec);
            self.action_ns.store(0, Relaxed);
            self.action_setup_ns.store(0, Relaxed);
            local.hold = Some(Hold {
                key: s.key,
                index: s.index,
                start,
                count: 0,
                exec: 0,
                last_profile: Endpoint::default(),
                longest_gap: IdleGap::default(),
            });
            self.holder.publish(Holder {
                connection: self.id,
                fingerprint: s.key.hash,
                start_ns: start,
                key_index: s.index as u64,
                key: s.key,
            });
        }
        if let Some(h) = &mut local.hold {
            h.count += 1;
            h.exec += exec;
            h.last_profile = Endpoint {
                at,
                fingerprint: s.key.hash,
                site: s.site,
                completion_token: s.completion_token,
            };
            if !writing {
                self.finish_hold(local.hold.take().unwrap(), at, s.key.hash);
            }
        } else if autocommit && !readonly && !s.timed_out {
            cell.hold.add(exec, exec > 100_000_000);
            autocommit_hold = exec;
        }
        if s.wait > 1_000_000_000 || exec > 1_000_000_000 || autocommit_hold > 500_000_000 {
            self.outlier(RawOutlier {
                kind: if s.wait > 1_000_000_000 {
                    "wait"
                } else if autocommit_hold > 500_000_000 {
                    "hold"
                } else {
                    "exec"
                },
                key: s.key,
                holder: s.holder,
                hold: autocommit_hold,
                wait: s.wait,
                exec,
                count: 1,
                sql: exec,
                action: 0,
                action_setup: 0,
                gap: IdleGap::default(),
                last: s.key.hash,
                timed_out: s.timed_out,
            });
        }
    }
    #[cfg(test)]
    pub(crate) fn key_for(&self, index: u64, fingerprint: u64) -> Option<Fingerprint> {
        self.cells
            .get(index as usize)?
            .key
            .get()
            .filter(|k| k.hash == fingerprint)
            .copied()
    }
    pub(crate) fn drain(&self, snapshot: &mut Snapshot) {
        for cell in &self.cells {
            if cell.key.get().is_none() && !std::ptr::eq(cell, &self.cells[SLOTS - 1]) {
                continue;
            }
            let row = cell.drain();
            if row.exec.count() + row.hold.count() + row.wait.count() + row.timed_out > 0 {
                snapshot.rows.push(row);
            }
        }
        while let Some(o) = self.ring.pop() {
            snapshot.outliers.push(Outlier {
                kind: o.kind,
                connection: self.id,
                fingerprint: o.key.hash,
                summary: crate::stats::label(&o.key.summary),
                origin: crate::stats::label(&o.key.origin),
                holder_connection: o.holder.connection,
                holder_fingerprint: o.holder.fingerprint,
                holder_start_ns: o.holder.start_ns,
                holder_summary: crate::stats::label(&o.holder.key.summary),
                holder_origin: if o.holder.connection == 0 {
                    "unknown/autocommit".into()
                } else {
                    crate::stats::label(&o.holder.key.origin)
                },
                hold_ms: ms(o.hold),
                wait_ms: ms(o.wait),
                exec_ms: ms(o.exec),
                stmt_count: o.count,
                sql_exec_ms: ms(o.sql),
                idle_ms: ms(o.hold.saturating_sub(o.sql)),
                action_ms: ms(o.action),
                action_setup_ms: (o.action_setup > 0).then(|| ms(o.action_setup)),
                longest_idle_gap_ms: (o.gap.ns > 0).then(|| ms(o.gap.ns)),
                gap_from_fingerprint: (o.gap.ns > 0).then_some(o.gap.from.fingerprint),
                gap_to_fingerprint: (o.gap.ns > 0).then_some(o.gap.to.fingerprint),
                gap_from_site: o.gap.from.site.display(),
                gap_to_site: o.gap.to.site.display(),
                gap_next_dispatch_ms: o.gap.next_dispatch_ns.map(ms),
                gap_previous_return_ms: o.gap.previous_return_ns.map(ms),
                gap_ended_at_ms: (o.gap.ns > 0).then(|| local_wall_ms(o.gap.to.at)).flatten(),
                last_fingerprint: o.last,
                busy_timeout: o.timed_out,
                error_code: o.timed_out.then_some(ffi::SQLITE_BUSY),
            });
        }
        snapshot.dropped += self.dropped.swap(0, AcqRel);
    }
}

pub(crate) fn delay(count: i32, timeout: u32) -> u32 {
    const DELAYS: [u32; 12] = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100];
    const TOTALS: [u32; 12] = [0, 1, 3, 8, 18, 33, 53, 78, 103, 128, 178, 228];
    let count = count.max(0) as u32;
    let (delay, prior) = if count < 12 {
        (DELAYS[count as usize], TOTALS[count as usize])
    } else {
        (
            100,
            228u32.saturating_add(100u32.saturating_mul(count - 11)),
        )
    };
    delay.min(timeout.saturating_sub(prior))
}

// SAFETY: raw context is an Arc reference retained until TRACE_CLOSE;
// SQLite serializes all callbacks on the owning connection.
unsafe extern "C" fn busy(ctx: *mut c_void, count: i32) -> i32 {
    let state = unsafe { &*ctx.cast::<ConnState>() };
    let delay = delay(count, state.timeout.load(Relaxed));
    let mut slept_once = false;
    let result = catch_unwind(AssertUnwindSafe(|| {
        let local = unsafe { &mut *state.local.get() };
        let s = &mut local.statement;
        if delay == 0 {
            // Count before SQLite returns the failure to SQLx. SQLx can
            // deliver an error before resetting its iterator/PROFILE; make
            // the dedup marker mean a timeout was actually counted.
            if !s.timed_out && s.active && !state.disabled.load(Relaxed) {
                state.cells[s.index].timed_out.fetch_add(1, Relaxed);
                crate::origin::mark_timeout();
            }
            s.timed_out = true;
            return 0;
        }
        let h = state.holder.read();
        let start = now();
        // sqlite3_sleep uses the default VFS, as does the main SQLx pool.
        slept_once = true;
        unsafe {
            ffi::sqlite3_sleep(delay as i32);
        }
        let slept = now().saturating_sub(start);
        if !state.disabled.load(Relaxed) && s.active {
            s.wait += slept;
            if h.connection == 0 {
                s.unknown_ns += slept;
                if s.unknown_ns > s.longest {
                    s.longest = s.unknown_ns;
                    s.holder = h;
                }
            } else {
                if s.sampled != h {
                    s.sampled = h;
                    s.sampled_ns = 0;
                }
                // A real holder cannot return after another writer acquires
                // the lock. Unknown samples (seqlock retries) do not reset
                // its accumulated time.
                s.sampled_ns += slept;
                if s.sampled_ns > s.longest {
                    s.longest = s.sampled_ns;
                    s.holder = h;
                }
            }
        }
        1
    }));
    result.unwrap_or_else(|_| {
        state.disable();
        // Maintain the retry policy even if telemetry panics.
        if delay == 0 {
            0
        } else {
            if !slept_once {
                unsafe {
                    ffi::sqlite3_sleep(delay as i32);
                }
            }
            1
        }
    })
}

unsafe extern "C" fn rollback(ctx: *mut c_void) {
    let state = unsafe { &*ctx.cast::<ConnState>() };
    if !state.disabled.load(Relaxed)
        && catch_unwind(AssertUnwindSafe(|| {
            let local = unsafe { &mut *state.local.get() };
            // PROFILE handles explicit ROLLBACK after the lock is released.
            if !local.statement.active
                && let Some(h) = local.hold.take()
            {
                state.finish_hold(h, now(), local.statement.key.hash);
            }
        }))
        .is_err()
    {
        state.disable();
    }
}

unsafe extern "C" fn trace(mask: u32, ctx: *mut c_void, p: *mut c_void, _: *mut c_void) -> i32 {
    // CLOSE can release the raw Arc, so an outer panic barrier must not
    // dereference ctx afterwards. trace_inner handles ordinary panics and
    // guarantees hook clearing before releasing the context.
    catch_unwind(AssertUnwindSafe(|| unsafe { trace_inner(mask, ctx, p) })).unwrap_or(0)
}
unsafe fn trace_inner(mask: u32, ctx: *mut c_void, p: *mut c_void) -> i32 {
    let state = unsafe { &*ctx.cast::<ConnState>() };
    if mask == ffi::SQLITE_TRACE_CLOSE {
        crate::OBSERVED_WORKER.with(|v| v.set(false));
        if !state.closed.load(Acquire) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let local = unsafe { &mut *state.local.get() };
                if !state.disabled.load(Relaxed)
                    && let Some(h) = local.hold.take()
                {
                    state.finish_hold(h, now(), local.statement.key.hash);
                }
            }));
            // Clear hooks before releasing the reference, including the
            // rollback hook which SQLite can invoke while closing.
            let db = p.cast::<ffi::sqlite3>();
            unsafe {
                ffi::sqlite3_trace_v2(db, 0, None, std::ptr::null_mut());
                ffi::sqlite3_busy_handler(db, None, std::ptr::null_mut());
                ffi::sqlite3_rollback_hook(db, None, std::ptr::null_mut());
                ffi::sqlite3_set_clientdata(
                    db,
                    c"cowboy.sqlite-observe".as_ptr(),
                    std::ptr::null_mut(),
                    None,
                );
            }
            state.holder.clear(state.id);
            state.closed.store(true, Release);
            let callback_ref = unsafe { Arc::from_raw(ctx.cast::<ConnState>()) };
            if let Some(retired) = callback_ref.retired.upgrade()
                && retired.force_push(Arc::clone(&callback_ref)).is_some()
            {
                callback_ref.retired_dropped.fetch_add(1, Relaxed);
            }
            drop(callback_ref);
        }
        return 0;
    }
    if !state.disabled.load(Relaxed)
        && catch_unwind(AssertUnwindSafe(|| {
            let local = unsafe { &mut *state.local.get() };
            let stmt = p.cast::<ffi::sqlite3_stmt>();
            if mask == ffi::SQLITE_TRACE_STMT {
                crate::OBSERVED_WORKER.with(|v| v.set(true));
                // Trigger subprograms also emit STMT; preserve the enclosing
                // statement rather than resetting its wait/timer.
                if local.statement.active {
                    return;
                }
                let sql = unsafe { ffi::sqlite3_sql(stmt) };
                if !sql.is_null() {
                    let (origin, site, first_poll) = crate::origin::current_statement();
                    let (index, key) =
                        state.fingerprint(unsafe { CStr::from_ptr(sql) }.to_bytes(), origin);
                    let at = now();
                    if let Some(hold) = &mut local.hold {
                        hold.next_statement(
                            Endpoint {
                                at,
                                fingerprint: key.hash,
                                site,
                                ..Default::default()
                            },
                            first_poll,
                            &state.completion,
                        );
                    }
                    // Observe inside a write hold or a statement that can
                    // begin one. Bind before the first result is emitted,
                    // since a SELECT may return before its PROFILE callback.
                    let completion_token = if (local.hold.is_some()
                        || unsafe { ffi::sqlite3_stmt_readonly(stmt) } == 0)
                        && local.completion_token < (u64::MAX >> 2)
                    {
                        local.completion_token += 1;
                        let token = local.completion_token;
                        if crate::origin::bind_statement_completion(&state.completion, token) {
                            token
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    local.statement = Statement {
                        key,
                        index,
                        start: at,
                        active: true,
                        site,
                        completion_token,
                        ..Default::default()
                    };
                }
            } else if mask == ffi::SQLITE_TRACE_PROFILE {
                state.profile(local, stmt);
            }
        }))
        .is_err()
    {
        state.disable();
    }
    0
}

pub(crate) async fn connection_state(
    conn: &mut sqlx::SqliteConnection,
) -> Result<Option<Arc<ConnState>>, sqlx::Error> {
    let mut handle = conn.lock_handle().await?;
    let db = handle.as_raw_handle().as_ptr();
    // SAFETY: the locked handle excludes close and the marker borrows
    // the callback Arc. Take a separate strong reference before unlocking.
    let ptr = unsafe { ffi::sqlite3_get_clientdata(db, c"cowboy.sqlite-observe".as_ptr()) }
        .cast::<ConnState>();
    if ptr.is_null() {
        return Ok(None);
    }
    unsafe {
        Arc::increment_strong_count(ptr);
        Ok(Some(Arc::from_raw(ptr)))
    }
}

pub(crate) async fn install(
    observer: &Observer,
    conn: &mut sqlx::SqliteConnection,
) -> Result<(), sqlx::Error> {
    let mut handle = conn.lock_handle().await?;
    let db = handle.as_raw_handle().as_ptr();
    // The marker follows the physical SQLite handle, not the observer's
    // lifetime. Reinstalling must never displace a live callback context.
    let marked = unsafe { ffi::sqlite3_get_clientdata(db, c"cowboy.sqlite-observe".as_ptr()) }
        .cast::<ConnState>();
    if !marked.is_null() {
        // SAFETY: the exclusive sqlite handle keeps the callback Arc live.
        if Arc::ptr_eq(&unsafe { &*marked }.holder, &observer.holder) {
            return Ok(());
        }
        return Err(sqlx::Error::Protocol(
            "SQLite handle already belongs to another observer".into(),
        ));
    }
    let state = Arc::new(ConnState {
        id: crate::NEXT.fetch_add(1, Relaxed),
        holder: Arc::clone(&observer.holder),
        retired: Arc::downgrade(&observer.retired),
        retired_dropped: Arc::clone(&observer.retired_dropped),
        closed: AtomicBool::new(false),
        disabled: AtomicBool::new(false),
        timeout: AtomicU32::new(15000),
        action_ns: AtomicU64::new(0),
        action_setup_ns: AtomicU64::new(0),
        completion: Arc::new(CompletionSlot::default()),
        reader_handoff: observer.reader_handoff.clone(),
        cells: (0..SLOTS).map(|_| Cell::default()).collect(),
        local: UnsafeCell::new(Local::default()),
        ring: ArrayQueue::new(64),
        dropped: AtomicU64::new(0),
    });
    let ctx = Arc::into_raw(Arc::clone(&state))
        .cast_mut()
        .cast::<c_void>();
    // SAFETY: SQLx has paused its worker and guarantees exclusive raw handle
    // access. Roll back partial installation before returning an error.
    unsafe {
        let marker = ffi::sqlite3_set_clientdata(db, c"cowboy.sqlite-observe".as_ptr(), ctx, None);
        if marker != ffi::SQLITE_OK {
            drop(Arc::from_raw(ctx.cast::<ConnState>()));
            return Err(sqlx::Error::Protocol(
                "could not mark SQLite observation context".into(),
            ));
        }
        let rc = ffi::sqlite3_trace_v2(
            db,
            ffi::SQLITE_TRACE_STMT | ffi::SQLITE_TRACE_PROFILE | ffi::SQLITE_TRACE_CLOSE,
            Some(trace),
            ctx,
        );
        if rc != ffi::SQLITE_OK || ffi::sqlite3_busy_handler(db, Some(busy), ctx) != ffi::SQLITE_OK
        {
            ffi::sqlite3_trace_v2(db, 0, None, std::ptr::null_mut());
            ffi::sqlite3_set_clientdata(
                db,
                c"cowboy.sqlite-observe".as_ptr(),
                std::ptr::null_mut(),
                None,
            );
            ffi::sqlite3_busy_timeout(db, 15000);
            drop(Arc::from_raw(ctx.cast::<ConnState>()));
            return Err(sqlx::Error::Protocol(
                "could not install SQLite observation hooks".into(),
            ));
        }
        ffi::sqlite3_rollback_hook(db, Some(rollback), ctx);
    }
    if let Some(reader) = &state.reader_handoff {
        reader.reset_lease();
    }
    let mut registry = observer.connections.lock().unwrap();
    registry.retain(|conn| conn.strong_count() > 0);
    registry.push(Arc::downgrade(&state));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Connection;

    #[tokio::test]
    async fn sqlite_observe_sampled_holder_survives_retirement() {
        let obs = Observer::new("retired".into());
        let mut holder_conn = sqlx::SqliteConnection::connect("sqlite::memory:")
            .await
            .unwrap();
        let mut waiter_conn = sqlx::SqliteConnection::connect("sqlite::memory:")
            .await
            .unwrap();
        obs.install(&mut holder_conn).await;
        obs.install(&mut waiter_conn).await;
        let holder_state = connection_state(&mut holder_conn).await.unwrap().unwrap();
        let waiter_state = connection_state(&mut waiter_conn).await.unwrap().unwrap();
        let key = Fingerprint::new(b"BEGIN IMMEDIATE", 42, {
            let mut k = [0; 80];
            k[..6].copy_from_slice(b"origin");
            k
        });
        holder_state.holder.publish(Holder {
            connection: holder_state.id,
            fingerprint: key.hash,
            start_ns: 1,
            key_index: 0,
            key,
        });
        let sampled = waiter_state.holder.read();
        holder_conn.close().await.unwrap();
        drop(holder_state);
        obs.drain();
        waiter_state.outlier(RawOutlier {
            kind: "wait",
            key: Fingerprint::default(),
            holder: sampled,
            hold: 0,
            wait: 1,
            exec: 0,
            count: 1,
            sql: 0,
            action: 0,
            action_setup: 0,
            gap: IdleGap::default(),
            last: 0,
            timed_out: false,
        });
        let snap = obs.drain();
        assert_eq!(snap.outliers[0].holder_origin, "origin");
        assert_eq!(snap.outliers[0].holder_summary, "BEGIN IMMEDIATE");
    }
    #[tokio::test]
    async fn sqlite_observe_outlier_ring_overflow_is_counted() {
        let obs = Observer::new("ring".into());
        let mut conn = sqlx::SqliteConnection::connect("sqlite::memory:")
            .await
            .unwrap();
        obs.install(&mut conn).await;
        let state = obs.connections.lock().unwrap()[0].upgrade().unwrap();
        for _ in 0..100 {
            state.outlier(RawOutlier {
                kind: "hold",
                key: Fingerprint::default(),
                holder: Holder::default(),
                hold: 1,
                wait: 0,
                exec: 0,
                count: 0,
                sql: 0,
                action: 0,
                action_setup: 0,
                gap: IdleGap::default(),
                last: 0,
                timed_out: false,
            });
        }
        let mut snap = Snapshot::default();
        state.drain(&mut snap);
        assert_eq!(snap.outliers.len(), 64);
        assert_eq!(snap.dropped, 36);
    }
}
