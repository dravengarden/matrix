//! Holds back what waits for Claude while the Controller crashes in a loop.
//!
//! [`super::claude_pace`] keeps starts apart, but it does not count them over
//! processes: a Controller that crashes again and again could start one more
//! after each crash, for as long as work waits. So each start is recorded, and
//! after two unplanned ones shortly after each other nothing starts by itself
//! until this process has run for [`WINDOW`]. It only delays.
//!
//! The record is a file of its own beside the main Store, which could be what
//! breaks. A process that is asked to stop writes that down at once, whatever
//! happens during the stop. The start after it is planned, and every other one
//! is not. No time of day is used: a machine that sets its clock, or starts
//! with a wrong one, changes nothing.
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::Instant;

use super::{AppState, Cache, SessionMeta, claude};
use crate::core::Asked;
use crate::server::AuthenticatedProductRequest;

/// Unplanned starts this close count together, and a process that ran this
/// long has ended the loop.
const WINDOW: Duration = Duration::from_secs(10 * 60);
const UNPLANNED: usize = 2;
/// Enough to see a loop; the file stays small.
const KEPT: usize = 16;

const RECORD: &str = "controller-starts.json";
const SCHEMA: &str = "dravengarden.matrix.controller-starts/v1";

/// Which boot of the machine this is, and how long it has lasted. Unlike the
/// time of day it is never set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uptime {
    /// `None` where the system does not tell.
    pub boot: Option<String>,
    pub ms: u64,
}

impl Uptime {
    fn now() -> Self {
        let read = |name: &str| fs::read_to_string(name).ok();
        let up = read("/proc/uptime")
            .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok());
        let boot = read("/proc/sys/kernel/random/boot_id").map(|boot| boot.trim().to_owned());
        Self {
            boot: boot.filter(|boot| !boot.is_empty() && up.is_some()),
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            ms: (up.unwrap_or_default() * 1_000.0) as u64,
        }
    }
}

/// A start that nobody asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Unplanned {
    boot: Option<String>,
    at_ms: u64,
    /// The machine itself went down without stopping the process before.
    reboot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: String,
    /// Of the process that wrote it.
    boot: Option<String>,
    /// That process was asked to stop.
    stopped: bool,
    unplanned: Vec<Unplanned>,
}

fn read(path: &Path) -> Result<Option<Record>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(file.metadata()?.is_file(), "not a file");
    let mut bytes = Vec::new();
    file.take(64 * 1024).read_to_end(&mut bytes)?;
    let record: Record = serde_json::from_slice(&bytes)?;
    ensure!(record.schema == SCHEMA, "unknown schema");
    Ok(Some(record))
}

fn write(path: &Path, record: &Record) -> Result<()> {
    let dir = path.parent().context("no directory")?;
    let next = path.with_extension("json.next");
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&next)?;
    file.write_all(&serde_json::to_vec(record)?)?;
    file.sync_all()?;
    fs::rename(&next, path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

/// The unplanned starts that still count, with this one if it is one.
fn unplanned(before: Result<Option<Record>>, now: &Uptime, window: Duration) -> Vec<Unplanned> {
    let start = |reboot| Unplanned {
        boot: now.boot.clone(),
        at_ms: now.ms,
        reboot,
    };
    let record = match before {
        // The first start with a record. Nothing says that one was lost.
        Ok(None) => return Vec::new(),
        Ok(Some(record)) => record,
        // Nobody knows how often it started.
        Err(_) => return vec![start(false); UNPLANNED],
    };
    let mut starts = record.unplanned;
    if !record.stopped {
        starts.push(start(record.boot.is_some() && record.boot != now.boot));
    }
    // Times of another boot cannot be compared. They count until a process has
    // run long enough.
    starts.retain(|start| {
        start.boot.is_none()
            || start.boot != now.boot
            || now.ms < start.at_ms
            || u128::from(now.ms - start.at_ms) < window.as_millis()
    });
    starts.drain(..starts.len().saturating_sub(KEPT));
    starts
}

/// One lost machine is no loop, so a reboot counts only with another one.
fn is_loop(starts: &[Unplanned]) -> bool {
    let reboots = starts.iter().filter(|start| start.reboot).count();
    reboots >= UNPLANNED || starts.len() - reboots >= UNPLANNED
}

/// The record of this process.
pub struct Starts {
    path: PathBuf,
    record: parking_lot::Mutex<Record>,
    /// When this process has run long enough.
    settled: Instant,
    brakes: bool,
    serving: watch::Sender<bool>,
}

impl Starts {
    /// Record the start of this process. Call it before anything can start a
    /// session, and only once per process.
    #[must_use]
    pub fn begin(data_dir: &Path) -> Arc<Self> {
        Self::begin_at(data_dir, &Uptime::now(), WINDOW)
    }

    /// `run`: how long the process has to run to end a loop.
    #[must_use]
    pub fn begin_at(data_dir: &Path, now: &Uptime, run: Duration) -> Arc<Self> {
        let path = data_dir.join(RECORD);
        let before = read(&path);
        if let Err(error) = &before {
            tracing::error!(%error, path = %path.display(), "the record of Controller starts cannot be read");
        }
        let unplanned = unplanned(before, now, WINDOW);
        let record = Record {
            schema: SCHEMA.into(),
            boot: now.boot.clone(),
            stopped: false,
            unplanned,
        };
        // The next start could not see this one.
        let lost = write(&path, &record);
        if let Err(error) = &lost {
            tracing::error!(%error, path = %path.display(), "the start of the Controller cannot be recorded");
        }
        let brakes = lost.is_err() || is_loop(&record.unplanned);
        if brakes {
            tracing::error!(
                unplanned = record.unplanned.len(),
                seconds = run.as_secs(),
                "the Controller started again unexpectedly; waiting Claude sessions and automations start later"
            );
        }
        let starts = Arc::new(Self {
            path,
            record: parking_lot::Mutex::new(record),
            settled: Instant::now() + run,
            brakes,
            serving: watch::channel(false).0,
        });
        let weak = Arc::downgrade(&starts);
        tokio::spawn(async move {
            tokio::time::sleep(run).await;
            if let Some(starts) = weak.upgrade() {
                starts.change(|record| record.unplanned.clear());
            }
        });
        starts
    }

    fn change(&self, change: impl FnOnce(&mut Record)) {
        let mut record = self.record.lock();
        change(&mut record);
        if let Err(error) = write(&self.path, &record) {
            tracing::error!(%error, path = %self.path.display(), "the record of Controller starts cannot be written");
        }
    }

    /// Somebody asked this process to stop: the next start is planned.
    pub fn stopping(&self) {
        self.change(|record| record.stopped = true);
    }

    /// From now on the server itself ends the process when it is asked to.
    pub fn serve(&self) {
        self.serving.send_replace(true);
    }

    pub async fn serving(&self) {
        // The sender lives as long as `self`.
        let _ = self.serving.subscribe().wait_for(|serving| *serving).await;
    }

    /// Hold back what waits for Claude, if this start is one of a loop.
    pub fn apply(&self, state: &AppState) {
        if self.brakes {
            let brake = Brake {
                until: self.settled,
                by_hand: parking_lot::Mutex::default(),
            };
            // A process starts once.
            let _ = state.account_controls.crash_brake.set(brake);
        }
    }
}

/// The brake of this process.
pub(super) struct Brake {
    until: Instant,
    /// The sessions that a person made by hand since, until their first worker
    /// runs. `true`: that person has sent a prompt, so it may start.
    by_hand: parking_lot::Mutex<HashMap<String, bool>>,
}

impl Brake {
    pub(super) const fn until(&self) -> Instant {
        self.until
    }

    fn rest(&self) -> Option<Duration> {
        let rest = self.until.saturating_duration_since(Instant::now());
        (!rest.is_zero()).then_some(rest)
    }

    /// Whether a person may start `session` now. `take` when it starts.
    fn admits(&self, session: &str, take: bool) -> bool {
        let mut by_hand = self.by_hand.lock();
        let Some(starts) = by_hand.get_mut(session) else {
            return false;
        };
        *starts |= take;
        true
    }

    fn starts(&self, session: &str) -> bool {
        self.by_hand.lock().get(session) == Some(&true)
    }
}

impl Cache {
    /// How long the runs of automations still wait.
    pub(super) fn brake_rest(&self) -> Option<Duration> {
        self.crash_brake.get()?.rest()
    }
}

fn active<'a>(state: &'a AppState, meta: &SessionMeta) -> Option<&'a Brake> {
    let brake = state.account_controls.crash_brake.get()?;
    (claude::holds(meta) && brake.rest().is_some()).then_some(brake)
}

/// Whether the session of `meta` may not start a worker now.
pub fn braked(state: &AppState, meta: &SessionMeta) -> bool {
    active(state, meta).is_some_and(|brake| !brake.starts(&meta.id))
}

/// Whether a prompt that `asked` wants to send waits for the end of the loop. A
/// running worker takes what somebody asked for. Only a person starts one, with
/// the first prompt of a session made by hand. `take` when it leaves now.
pub(super) fn holds_back(state: &AppState, meta: &SessionMeta, take: bool, asked: Asked) -> bool {
    let Some(brake) = active(state, meta) else {
        return false;
    };
    if state.supervisor.has_live_worker(&meta.id) {
        return asked == Asked::Nobody;
    }
    asked != Asked::Person || !brake.admits(&meta.id, take)
}

/// `session` is about to be made for `auth`. Only a person who is signed in at a
/// browser or an app makes it by hand; programs can have any other credential of
/// a person. `at_once`: it starts without a prompt.
pub fn opened_by_hand(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    session: &str,
    at_once: bool,
) {
    if let Some(brake) = state.account_controls.crash_brake.get()
        && auth.is_signed_in_person()
    {
        brake.by_hand.lock().insert(session.to_owned(), at_once);
    }
}

/// A session is new only until its first worker runs.
pub(super) fn forget_started(state: &AppState) {
    if let Some(brake) = state.account_controls.crash_brake.get() {
        let sessions: Vec<_> = brake.by_hand.lock().keys().cloned().collect();
        for session in sessions {
            if state.supervisor.has_live_worker(&session) {
                brake.by_hand.lock().remove(&session);
            }
        }
    }
}

/// Why a program that starts the worker of `session` itself, without a prompt in
/// its queue, has to wait: for the end of a crash loop, and then for its turn.
/// `take` when it starts now. `None` in a process that began without a loop.
pub fn start_held(state: &Arc<AppState>, session: &str, take: bool) -> Option<&'static str> {
    state.account_controls.crash_brake.get()?;
    let meta = state.hub.session_info(session)?.meta;
    if state.supervisor.has_live_worker(session) {
        return None;
    }
    claude::start_wait(state, &meta, take, Asked::Other)
}

/// When this process released what a crash loop held back, or `now_ms` if it
/// still holds it. `None` without a loop.
pub fn brake_ended_ms(state: &AppState, now_ms: i64) -> Option<i64> {
    let brake = state.account_controls.crash_brake.get()?;
    let since = Instant::now().saturating_duration_since(brake.until);
    Some(now_ms - i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

/// The same for the transport, which knows the workers.
pub fn start_brake(state: &Arc<AppState>) -> crate::remote_runtime::account_gate::Brake {
    let weak = Arc::downgrade(state);
    Arc::new(move |meta| weak.upgrade().is_some_and(|state| braked(&state, meta)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(boot: &str, seconds: u64) -> Uptime {
        Uptime {
            boot: Some(boot.into()),
            ms: seconds * 1_000,
        }
    }

    fn begin(dir: &Path, now: &Uptime) -> Arc<Starts> {
        Starts::begin_at(dir, now, WINDOW)
    }

    #[tokio::test]
    async fn the_second_crash_within_ten_minutes_brakes() {
        for (second, brakes) in [(599, true), (600, false)] {
            let dir = tempfile::tempdir().unwrap();
            assert!(!begin(dir.path(), &at("a", 5)).brakes, "the first start");
            assert!(!begin(dir.path(), &at("a", 1_000)).brakes, "one crash");
            let third = begin(dir.path(), &at("a", 1_000 + second));
            assert_eq!(third.brakes, brakes, "{second}");
        }
    }

    #[tokio::test]
    async fn a_start_after_a_requested_stop_is_planned() {
        let dir = tempfile::tempdir().unwrap();
        for second in 0..5 {
            let starts = begin(dir.path(), &at("a", second));
            assert!(!starts.brakes, "{second}");
            starts.stopping();
        }
        // An orderly reboot stops it as well.
        let starts = begin(dir.path(), &at("b", 1));
        assert!(!starts.brakes);
        assert!(starts.record.lock().unplanned.is_empty());
    }

    /// A new release that somebody starts during a loop has yet to prove itself.
    #[tokio::test]
    async fn a_planned_start_does_not_end_a_loop() {
        let dir = tempfile::tempdir().unwrap();
        begin(dir.path(), &at("a", 0));
        begin(dir.path(), &at("a", 1));
        begin(dir.path(), &at("a", 2)).stopping();
        assert!(begin(dir.path(), &at("a", 3)).brakes);
    }

    #[tokio::test]
    async fn one_lost_machine_is_no_loop_and_two_are() {
        let dir = tempfile::tempdir().unwrap();
        begin(dir.path(), &at("a", 9_000));
        assert!(!begin(dir.path(), &at("b", 20)).brakes);
        assert!(!begin(dir.path(), &at("b", 40)).brakes, "and one crash");
        assert!(begin(dir.path(), &at("c", 20)).brakes);
    }

    #[tokio::test(start_paused = true)]
    async fn a_process_that_ran_long_enough_ends_the_loop() {
        let dir = tempfile::tempdir().unwrap();
        begin(dir.path(), &at("a", 0));
        begin(dir.path(), &at("a", 1));
        let starts = begin(dir.path(), &at("a", 2));
        assert!(starts.brakes);
        tokio::time::sleep(WINDOW + Duration::from_secs(1)).await;
        let after = begin(dir.path(), &at("a", 3));
        assert!(!after.brakes, "only this crash counts");
        assert_eq!(after.record.lock().unplanned.len(), 1);
    }

    #[tokio::test]
    async fn a_record_that_cannot_be_used_brakes() {
        for bytes in ["", "{", "{}", r#"{"schema":"other"}"#] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join(RECORD), bytes).unwrap();
            let starts = begin(dir.path(), &at("a", 0));
            assert!(starts.brakes, "{bytes}");
            // The new record keeps that.
            starts.stopping();
            assert!(begin(dir.path(), &at("a", 1)).brakes, "{bytes}");
        }
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(RECORD)).unwrap();
        assert!(begin(dir.path(), &at("a", 0)).brakes, "not a file");
        assert!(begin(&dir.path().join("gone"), &at("a", 0)).brakes);
    }

    #[test]
    fn this_system_tells_its_uptime() {
        let now = Uptime::now();
        if cfg!(target_os = "linux") {
            assert!(now.boot.is_some() && now.ms > 0, "{now:?}");
        }
    }
}
