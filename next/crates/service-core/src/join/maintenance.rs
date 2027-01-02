//! The three switches of a Machine: idle sessions sleep while its memory is
//! short, they give their place to waiting messages, and they move to a new
//! release of their provider. What nobody chose follows the everyday file.
use super::*;
use aside::Mutex;
use axum::{
    Extension, Json, Router,
    http::{StatusCode, header},
    routing::post,
};
use matrix_config::schema as keys;
use rusqlite::Transaction;
use std::time::{Duration, Instant};

/// An older report tells nothing of the Machine now.
const REPORT: Duration = Duration::from_secs(60);
/// After this the next one goes although the last worker has not ended.
const RELEASE: Duration = Duration::from_secs(60);
/// What another account on the same Machine named as its oldest session.
const NAMED: Duration = Duration::from_secs(10);
/// A session that could not end now is not asked again at once.
const REFUSED: Duration = Duration::from_secs(30);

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
    /// Without it the Machine says nothing of a shortage.
    headroom: Option<u64>,
    at: Option<Instant>,
    short: bool,
    oldest: BTreeMap<String, (Instant, Rest, String)>,
    taken: Option<Taken>,
    refused: BTreeMap<String, Instant>,
}

impl Load {
    /// Short from `below` on, until there is as much as `until` again.
    fn short(&mut self, below: u64, until: u64, now: Instant) -> bool {
        let Some(headroom) = self.now(now) else {
            return false;
        };
        self.short = headroom < if self.short { until.max(below) } else { below };
        if !self.short {
            self.oldest.clear();
            self.taken = None;
        }
        self.short
    }

    fn now(&self, now: Instant) -> Option<u64> {
        let fresh = self.at.is_some_and(|at| now.duration_since(at) <= REPORT);
        self.headroom.filter(|_| fresh)
    }

    /// Switched off. Only what the Machine says of itself goes on.
    fn forget(&mut self) {
        *self = Self {
            reports: self.reports,
            headroom: self.headroom,
            at: self.at,
            ..Self::default()
        };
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
        load.headroom = seen.memory_headroom_bytes;
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Chosen {
    memory_reclaim: Option<bool>,
    reclaim_on_capacity: Option<bool>,
    auto_update: Option<bool>,
}

fn key_of(machine: &str) -> String {
    format!("maintenance:{machine}")
}

fn chosen(tx: &Transaction<'_>, machine: &str) -> Result<Chosen> {
    Ok(beside::get(tx, &key_of(machine))?.unwrap_or_default())
}

impl Joined {
    pub(super) fn machine_switches(
        &self,
        tx: &Transaction<'_>,
        machine: &str,
    ) -> Result<MaintenanceRow> {
        let chosen = chosen(tx, machine)?;
        let file = self.everyday.current();
        Ok(MaintenanceRow {
            machine: machine.into(),
            memory_reclaim: chosen
                .memory_reclaim
                .unwrap_or_else(|| file.get(&keys::SESSIONS_MEMORY_RECLAIM)),
            // Left out while nobody chose: then a place is given at once.
            reclaim_on_capacity: self.places(&chosen),
            reclaim_rest_ms: u64::try_from(file.get(&keys::SESSIONS_RECLAIM_MIN_IDLE).as_millis())?,
            auto_update: self.auto_offered
                && chosen
                    .auto_update
                    .unwrap_or_else(|| file.get(&keys::PLUGIN_AUTO_UPDATE_IDLE_SESSIONS)),
        })
    }

    /// What somebody said of idle sessions and their places, if anybody did.
    fn places(&self, chosen: &Chosen) -> Option<bool> {
        let key = keys::SESSIONS_RECLAIM_ON_CAPACITY;
        let file = self.everyday.current();
        let named = file.source(key.path) == Some(matrix_config::Source::File);
        chosen
            .reclaim_on_capacity
            .or_else(|| named.then(|| file.get(&key)))
    }

    fn places_here(&self) -> Result<Option<bool>> {
        let Some(machine) = &self.machine else {
            return Ok(None);
        };
        self.db
            .read_with(|tx| Ok(self.places(&chosen(tx, machine)?)))
    }

    /// How long a session has to rest before it gives its place, if somebody
    /// switched that on.
    pub(super) fn rest_before_place(&self) -> Result<Option<Duration>> {
        let on = self.places_here()? == Some(true);
        Ok(on.then(|| (self.everyday.current()).get(&keys::SESSIONS_RECLAIM_MIN_IDLE)))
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
            let all = self.loads.0.lock().unwrap();
            let low = |load: &Load| load.now(Instant::now()).is_some_and(|bytes| bytes < below);
            if !all.get(machine).is_some_and(|load| load.short || low(load)) {
                return Ok(false);
            }
        }
        let on = self
            .db
            .read_with(|tx| Ok(self.machine_switches(tx, machine)?.memory_reclaim))?;
        let mut all = self.loads.0.lock().unwrap();
        let load = all.entry(machine.clone()).or_default();
        if !on {
            load.forget();
        }
        Ok(on && load.short(below, until, Instant::now()))
    }

    /// Of those who hold a place, who may give it to a waiting message. While
    /// nobody chose anything that is each of them at once, as always here.
    pub(super) fn givers(&self, owners: Vec<String>) -> Result<Vec<String>> {
        match self.places_here()? {
            None => return Ok(owners),
            Some(false) => return Ok(Vec::new()),
            Some(true) => {}
        }
        let rest = (self.everyday.current()).get(&keys::SESSIONS_RECLAIM_MIN_IDLE);
        let before = (self.now)().saturating_sub(u64::try_from(rest.as_millis())?);
        let mut long = Vec::new();
        for session in owners {
            if matches!(self.last_used(&session)?, (_, at) if at > 0 && at <= before) {
                long.push(session);
            }
        }
        Ok(long)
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
                let mut old = chosen(tx, machine)?;
                if ask.reclaim_reset == Some(true) {
                    old.reclaim_on_capacity = None;
                }
                let new = Chosen {
                    memory_reclaim: ask.memory_reclaim.or(old.memory_reclaim),
                    reclaim_on_capacity: ask.reclaim_on_capacity.or(old.reclaim_on_capacity),
                    auto_update: ask.auto_update.or(old.auto_update),
                };
                beside::put(tx, &key_of(machine), &new)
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

    fn at(now: u64) -> Result<(tempfile::TempDir, Joined)> {
        let dir = tempfile::tempdir()?;
        let db = Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let mut service = Joined::new(db, Arc::default(), "scope".into()).with_clock(move || now);
        service.machine = Some("m".into());
        Ok((dir, service))
    }

    fn reclaim(service: &Joined, on: bool) -> Result<()> {
        let ask = serde_json::from_value(json!({"machine":"m","memory_reclaim":on}))?;
        service.maintain(&["m".into()], &ask).map(drop)
    }

    #[test]
    fn the_shortage_ends_with_its_switch() -> Result<()> {
        let (_dir, service) = at(1)?;
        let short = |headroom| {
            service.loads.report("m", &report(headroom));
            service.short_of_memory()
        };
        assert!(!short(GIB / 2)?, "off at first");
        reclaim(&service, true)?;
        assert!(!short(GIB + 1)?, "a shortage from before counted");
        assert!(short(GIB - 1)?);
        assert!(short(GIB + 1)?, "not yet enough");
        reclaim(&service, false)?;
        assert!(!short(GIB + 1)?);
        reclaim(&service, true)?;
        assert!(!short(GIB + 1)?, "the shortage outlived its switch");
        assert!(short(GIB - 1)?);
        Ok(())
    }

    #[test]
    fn a_machine_without_a_headroom_is_skipped() -> Result<()> {
        let (_dir, service) = at(1)?;
        reclaim(&service, true)?;
        let mut silent = report(0);
        silent.memory_headroom_bytes = None;
        silent.memory_available_bytes = GIB / 2;
        service.loads.report("m", &silent);
        assert!(!service.short_of_memory()?);
        // The headroom alone decides.
        let mut enough = report(GIB + 1);
        enough.memory_available_bytes = GIB / 2;
        service.loads.report("m", &enough);
        assert!(!service.short_of_memory()?);
        Ok(())
    }

    #[test]
    fn a_place_waits_an_hour_only_when_somebody_chose_that() -> Result<()> {
        const HOUR: u64 = 60 * 60 * 1000;
        let (_dir, mut service) = at(2 * HOUR)?;
        service.db.write_with(|tx| {
            for (session, changed) in [("n-now", HOUR + 1), ("n-long", HOUR)] {
                tx.execute(
                    "INSERT INTO service_activity(session,created,changed,title) VALUES(?,1,?,'')",
                    (session, changed),
                )?;
            }
            Ok(())
        })?;
        let all = || vec!["n-now".to_owned(), "n-long".to_owned()];
        let set = |on: bool| {
            let ask = serde_json::from_value(json!({"machine":"m","reclaim_on_capacity":on}))?;
            service.maintain(&["m".into()], &ask)
        };
        // The flag alone changes nothing: a place is given at once.
        let shown = service.maintain(&["m".into()], &serde_json::from_value(json!({}))?)?;
        assert_eq!(shown.machines[0].reclaim_on_capacity, None);
        assert_eq!(shown.machines[0].reclaim_rest_ms, HOUR);
        assert_eq!(service.givers(all())?, all());
        assert_eq!(service.rest_before_place()?, None);
        set(true)?;
        assert_eq!(service.givers(all())?, ["n-long"]);
        assert_eq!(
            service.rest_before_place()?,
            Some(Duration::from_secs(3600))
        );
        set(false)?;
        assert!(service.givers(all())?.is_empty());
        let reset = serde_json::from_value(json!({"machine":"m","reclaim_reset":true}))?;
        assert_eq!(service.maintain(&["m".into()], &reset)?, shown);
        assert_eq!(service.givers(all())?, all());
        set(false)?;
        // Without the flag nobody sees the choice, and it does nothing.
        service.machine = None;
        assert_eq!(service.givers(all())?, all());
        Ok(())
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
