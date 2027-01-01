//! The three switches of a Machine: idle sessions sleep while its memory is
//! short, they give their place to waiting messages, and they move to a new
//! release of their provider. What nobody chose follows the everyday file.
use super::*;
use axum::{
    Extension, Json, Router,
    http::{StatusCode, header},
    routing::post,
};
use matrix_config::schema as keys;
use rusqlite::{OptionalExtension, Transaction};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// An older report tells nothing of the Machine now.
const REPORT: Duration = Duration::from_secs(60);
/// After this the next one goes although the last worker has not ended.
const RELEASE: Duration = Duration::from_secs(60);
/// What another account on the same Machine named as its oldest session.
const NAMED: Duration = Duration::from_secs(10);
/// A session that could not end now is not asked again at once.
const REFUSED: Duration = Duration::from_secs(30);

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_maintenance(
          machine TEXT PRIMARY KEY,memory_reclaim INTEGER,
          reclaim_on_capacity INTEGER,auto_update INTEGER) STRICT;",
    )?;
    Ok(())
}

/// Who rested longest. One with an open call goes after all others.
type Rest = (bool, u64);

struct Taken {
    session: String,
    worker: String,
    since: Instant,
    /// The last report before the end of that worker was seen.
    gone: Option<u64>,
}

#[derive(Default)]
struct Load {
    reports: u64,
    headroom: u64,
    at: Option<Instant>,
    short: bool,
    oldest: BTreeMap<String, (Instant, Rest, String)>,
    taken: Option<Taken>,
    refused: BTreeMap<String, Instant>,
}

impl Load {
    /// Short from `below` on, until there is as much as `until` again.
    fn short(&mut self, below: u64, until: u64, now: Instant) -> bool {
        self.short = self.at.is_some_and(|at| now.duration_since(at) <= REPORT)
            && self.headroom < if self.short { until.max(below) } else { below };
        if !self.short {
            self.oldest.clear();
            self.taken = None;
        }
        self.short
    }

    /// One after another, and only on a report from after the last end.
    fn free(&mut self, now: Instant) -> bool {
        let done = self.taken.as_ref().is_none_or(|t| {
            t.gone.is_some_and(|report| self.reports > report)
                || now.duration_since(t.since) >= RELEASE
        });
        if done {
            self.taken = None;
        }
        done
    }

    /// Whether this is the oldest one of all accounts on the Machine.
    fn turn(&mut self, scope: &str, mine: Option<(Rest, String)>, now: Instant) -> bool {
        self.oldest
            .retain(|_, (at, ..)| now.duration_since(*at) <= NAMED);
        let Some((rest, session)) = mine else {
            self.oldest.remove(scope);
            return false;
        };
        let first = self
            .oldest
            .iter()
            .all(|(other, (_, r, s))| other == scope || (rest, &session) <= (*r, s));
        self.oldest.insert(scope.into(), (now, rest, session));
        first
    }
}

/// What the Machines last said of their memory. Never stored.
#[derive(Default)]
pub(crate) struct Loads(Mutex<BTreeMap<String, Load>>);

impl Loads {
    pub(crate) fn report(&self, machine: &str, seen: &machine_wire::HostResources) {
        let mut all = self.0.lock().unwrap();
        let load = all.entry(machine.into()).or_default();
        load.reports += 1;
        load.at = Some(Instant::now());
        load.headroom = (seen.memory_headroom_bytes)
            .unwrap_or(seen.memory_available_bytes)
            .min(seen.memory_available_bytes);
    }
}

#[derive(Default)]
struct Chosen {
    memory_reclaim: Option<bool>,
    reclaim_on_capacity: Option<bool>,
    auto_update: Option<bool>,
}

fn chosen(tx: &Transaction<'_>, machine: &str) -> Result<Chosen> {
    Ok(tx
        .prepare_cached(
            "SELECT memory_reclaim,reclaim_on_capacity,auto_update
             FROM service_maintenance WHERE machine=?",
        )?
        .query_row([machine], |r| {
            Ok(Chosen {
                memory_reclaim: r.get(0)?,
                reclaim_on_capacity: r.get(1)?,
                auto_update: r.get(2)?,
            })
        })
        .optional()?
        .unwrap_or_default())
}

impl Joined {
    pub(super) fn machine_switches(
        &self,
        tx: &Transaction<'_>,
        machine: &str,
    ) -> Result<MaintenanceRow> {
        let chosen = chosen(tx, machine)?;
        let file = self.everyday.current();
        let places = keys::SESSIONS_RECLAIM_ON_CAPACITY;
        Ok(MaintenanceRow {
            machine: machine.into(),
            memory_reclaim: chosen
                .memory_reclaim
                .unwrap_or_else(|| file.get(&keys::SESSIONS_MEMORY_RECLAIM)),
            // Here an idle session always gave its place. That stays so until
            // somebody says otherwise.
            reclaim_on_capacity: chosen.reclaim_on_capacity.unwrap_or_else(|| {
                file.source(places.path) != Some(matrix_config::Source::File) || file.get(&places)
            }),
            auto_update: self.auto_offered
                && chosen
                    .auto_update
                    .unwrap_or_else(|| file.get(&keys::PLUGIN_AUTO_UPDATE_IDLE_SESSIONS)),
        })
    }

    /// An idle session keeps its place although another one waits for it.
    pub(super) fn keeps_places(&self) -> Result<bool> {
        let Some(machine) = &self.machine else {
            return Ok(false);
        };
        self.db
            .read_with(|tx| Ok(!self.machine_switches(tx, machine)?.reclaim_on_capacity))
    }

    /// Whether the Machine is short of memory and may end idle workers for it.
    pub(super) fn short_of_memory(&self) -> Result<bool> {
        let Some(machine) = &self.machine else {
            return Ok(false);
        };
        let file = self.everyday.current();
        let below = file.get(&keys::SESSIONS_MEMORY_RECLAIM_BELOW);
        let until = file.get(&keys::SESSIONS_MEMORY_RECLAIM_UNTIL);
        {
            let mut all = self.loads.0.lock().unwrap();
            let Some(load) = all.get_mut(machine) else {
                return Ok(false);
            };
            if !load.short(below, until, Instant::now()) {
                return Ok(false);
            }
        }
        self.db
            .read_with(|tx| Ok(self.machine_switches(tx, machine)?.memory_reclaim))
    }

    /// The one idle worker that ends now for the memory of its Machine, if it
    /// is one of this account.
    pub(super) fn memory_turn(&self, idle: &[(String, String)]) -> Result<Option<String>> {
        let Some(machine) = &self.machine else {
            return Ok(None);
        };
        self.see_end(machine)?;
        let quiet = self
            .everyday
            .current()
            .get(&keys::SESSIONS_MEMORY_RECLAIM_MIN_IDLE);
        let before = (self.now)().saturating_sub(u64::try_from(quiet.as_millis())?);
        let refused: Vec<String> = {
            let mut all = self.loads.0.lock().unwrap();
            let load = all.entry(machine.clone()).or_default();
            load.refused.retain(|_, until| *until > Instant::now());
            load.refused.keys().cloned().collect()
        };
        let mut mine = None;
        for (session, _) in idle.iter().filter(|(s, _)| !refused.contains(s)) {
            let rest = self.last_used(session)?;
            if rest.1 > 0 && rest.1 <= before {
                let this = (rest, session.clone());
                mine = Some(mine.map_or_else(|| this.clone(), |old| this.clone().min(old)));
            }
        }
        let mut all = self.loads.0.lock().unwrap();
        let load = all.entry(machine.clone()).or_default();
        let now = Instant::now();
        let first = load.turn(&self.scope, mine.clone(), now);
        Ok((first && load.free(now))
            .then_some(mine)
            .flatten()
            .map(|(_, session)| session))
    }

    fn see_end(&self, machine: &str) -> Result<()> {
        let waits = |all: &BTreeMap<String, Load>| {
            let taken = all.get(machine)?.taken.as_ref()?;
            (taken.gone.is_none()).then(|| (taken.session.clone(), taken.worker.clone()))
        };
        let Some((session, worker)) = waits(&self.loads.0.lock().unwrap()) else {
            return Ok(());
        };
        let runs = self.db.read_with(|tx| {
            Ok(machine::view(tx, &session)?
                .is_some_and(|v| !v.exited && v.binding.worker.as_deref() == Some(&*worker)))
        })?;
        if !runs && let Some(load) = self.loads.0.lock().unwrap().get_mut(machine) {
            let reports = load.reports;
            if let Some(taken) = load.taken.as_mut().filter(|t| t.worker == worker) {
                taken.gone = Some(reports);
            }
        }
        Ok(())
    }

    pub(super) fn memory_told(&self, session: &str, worker: &str, ends: bool) {
        let Some(machine) = &self.machine else { return };
        let mut all = self.loads.0.lock().unwrap();
        let load = all.entry(machine.clone()).or_default();
        let now = Instant::now();
        if ends {
            load.taken = Some(Taken {
                session: session.into(),
                worker: worker.into(),
                since: now,
                gone: None,
            });
        } else {
            load.refused.insert(session.into(), now + REFUSED);
        }
    }

    fn maintain(&self, machines: &[String], ask: &MaintenanceAsk) -> Result<MaintenanceView> {
        ensure!(!self.db.needs_review(), "unavailable");
        if let Some(machine) = &ask.machine {
            ensure!(machines.contains(machine), UNKNOWN);
            ensure!(self.auto_offered || ask.auto_update != Some(true), FIXED);
            self.db.write_with(|tx| {
                tx.execute(
                    "INSERT INTO service_maintenance VALUES(?1,?2,?3,?4)
                     ON CONFLICT(machine) DO UPDATE SET
                      memory_reclaim=coalesce(?2,memory_reclaim),
                      reclaim_on_capacity=coalesce(?3,reclaim_on_capacity),
                      auto_update=coalesce(?4,auto_update)",
                    (
                        machine,
                        ask.memory_reclaim,
                        ask.reclaim_on_capacity,
                        ask.auto_update,
                    ),
                )?;
                Ok(())
            })?;
        }
        let machines = self.db.read_with(|tx| {
            machines
                .iter()
                .map(|machine| self.machine_switches(tx, machine))
                .collect()
        })?;
        Ok(MaintenanceView { machines })
    }

    pub(crate) fn maintenance_routes(&self, enabled: bool, machines: Vec<String>) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        let machines = Arc::new(machines);
        Router::new().route(
            "/v1/maintenance",
            post(
                move |Extension(who): Extension<Caller>, Json(ask): Json<MaintenanceAsk>| async move {
                    if !matches!(who, Caller::Person { .. }) {
                        return Err((StatusCode::FORBIDDEN, ""));
                    }
                    let view = tokio::task::spawn_blocking(move || service.maintain(&machines, &ask))
                        .await
                        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, ""))?
                        .map_err(|e| match e.to_string().as_str() {
                            UNKNOWN => (StatusCode::NOT_FOUND, UNKNOWN),
                            FIXED => (StatusCode::CONFLICT, FIXED),
                            _ => (StatusCode::SERVICE_UNAVAILABLE, ""),
                        })?;
                    Ok(([(header::CACHE_CONTROL, "no-store")], Json(view)))
                },
            ),
        )
    }
}

const UNKNOWN: &str = "Unknown Machine";
const FIXED: &str = "This service does not update sessions by itself.";

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn report(headroom: u64) -> machine_wire::HostResources {
        serde_json::from_value(json!({"memory_total_bytes":64*GIB,"memory_available_bytes":32*GIB,
            "swap_total_bytes":0,"swap_free_bytes":0,"load_1m_milli":0,"cpu_count":8,
            "disk_total_bytes":1,"disk_available_bytes":1,"memory_headroom_bytes":headroom,"uptime_seconds":1}))
        .unwrap()
    }

    #[test]
    fn memory_is_short_until_there_is_enough_again() {
        let loads = Loads::default();
        let short = |headroom, wait| {
            loads.report("m", &report(headroom));
            let mut all = loads.0.lock().unwrap();
            all.get_mut("m")
                .unwrap()
                .short(GIB, 2 * GIB, Instant::now() + wait)
        };
        let now = Duration::ZERO;
        assert!(!short(GIB + 1, now));
        assert!(short(GIB - 1, now));
        assert!(short(GIB + 1, now), "not yet enough");
        assert!(!short(2 * GIB, now));
        assert!(!short(GIB + 1, now));
        assert!(!short(1, Duration::from_secs(61)), "an old report");
    }

    #[test]
    fn the_oldest_of_all_accounts_goes_and_one_at_a_time() {
        let now = Instant::now();
        let mut load = Load::default();
        let named = |rest: u64, s: &str| Some(((false, rest), s.to_owned()));
        assert!(load.turn("a", named(20, "n-a"), now));
        assert!(load.turn("b", named(10, "n-b"), now));
        assert!(!load.turn("a", named(20, "n-a"), now));
        assert!(!load.turn("c", Some(((true, 1), "n-caller".into())), now));
        assert!(load.turn("a", named(20, "n-a"), now + Duration::from_secs(11)));
        load.reports = 5;
        load.taken = Some(Taken {
            session: "n-b".into(),
            worker: "w".into(),
            since: now,
            gone: None,
        });
        assert!(!load.free(now));
        load.taken.as_mut().unwrap().gone = Some(5);
        assert!(!load.free(now), "its memory shows in the next report");
        load.reports = 6;
        assert!(load.free(now));
    }
}
