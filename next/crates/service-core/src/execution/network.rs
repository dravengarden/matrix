//! Routes of sessions whose program runs on one Machine and whose files and
//! commands are on another. The route is committed with the session. Neither
//! the session nor its worker can choose or override it later.
mod reconnect;
mod recover;
mod stop;
use super::*;
use aside::Mutex;
use machine_link::{Error, Execution, View};
use machine_wire::StartSession;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::SyncSender,
    },
};
pub(crate) use stop::Closing;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub service: String,
    pub worker: String,
    pub code: String,
    pub workspace: String,
    pub source_path: String,
    pub executor_digest: String,
    /// The worker Machine keeps the ID of the service that enrolled it first.
    /// Its state belongs to that ID, so it answers to no other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_service: Option<String>,
}

impl Target {
    pub(crate) fn routes(&self, machine: &str, provider: &str) -> bool {
        machine == self.worker && matches!(provider, "codex" | "claude-code")
    }
    /// The same place, whatever executor serves new sessions there now. A
    /// session keeps the executor of its own workspace.
    fn same_place(&self, other: &Self) -> bool {
        Self {
            executor_digest: other.executor_digest.clone(),
            ..self.clone()
        } == *other
    }
    pub(crate) fn valid(&self) -> bool {
        PreparationV1 {
            schema: 1,
            phase: "preparing".into(),
            runtime: RuntimeLocation {
                machine_id: self.worker.clone(),
                cwd: "/".into(),
            },
            machine_id: self.code.clone(),
            workspace_id: self.workspace.clone(),
            source_path: self.source_path.clone(),
            executor_digest: self.executor_digest.clone(),
        }
        .validate()
        .is_ok()
    }
}
struct Peer {
    line: Line,
    wake: SyncSender<()>,
    out: VecDeque<Frame>,
}
/// Frames that wait for one Machine, of all its sessions together.
const QUEUE: usize = 256;
#[derive(Default)]
struct Ports(HashMap<String, Peer>);
impl Lines for Ports {
    fn current(&self, machine: &str) -> Option<Line> {
        self.0.get(machine).map(|p| p.line.clone())
    }
    fn send(&mut self, to: &Line, frame: Frame) -> bool {
        let Some(peer) = self.0.get_mut(&to.machine) else {
            return false;
        };
        if peer.line != *to || peer.out.len() >= QUEUE {
            return false;
        }
        if matches!(
            peer.wake.try_send(()),
            Err(std::sync::mpsc::TrySendError::Disconnected(_))
        ) {
            return false;
        }
        peer.out.push_back(frame);
        true
    }
    fn room(&self, to: &Line) -> bool {
        // A part stays free for answers, checks and closes.
        self.0
            .get(&to.machine)
            .is_some_and(|p| p.line == *to && p.out.len() < QUEUE - 64)
    }
}
enum Entry {
    Runtime {
        target: Box<Target>,
        line: Line,
        id: String,
        since: Instant,
        kind: ProviderKind,
    },
    Active(Box<Relay>),
    Held(Reason),
}
#[derive(Default)]
struct Table {
    lines: Ports,
    dispatch: HashMap<String, std::sync::Arc<tokio::sync::Notify>>,
    sessions: HashMap<String, Entry>,
    /// When a preparation that was refused for now is asked again.
    again: HashMap<String, Instant>,
    /// Commands that a person wants ended, by session and start.
    stops: HashMap<(String, String), stop::Ending>,
    /// What ended since the last look and still has its note in the ledger.
    ended: Vec<(String, Ended)>,
    /// Sessions whose page does not know yet how far a Stop is.
    news: std::collections::BTreeSet<String>,
}
pub(crate) struct Network {
    pub(super) db: Journal,
    /// Never empty.
    targets: Vec<Target>,
    /// The only target is a code Machine that runs no worker at all.
    dedicated: bool,
    table: Mutex<Table>,
    original: String,
    /// Counts every line that came or went. See `changes()`.
    changes: AtomicU64,
}
type Checked<T> = std::result::Result<T, Error>;

impl Network {
    pub(crate) fn new(db: Journal, target: Target, original: String) -> Result<Self> {
        Self::open(db, vec![target], true, original)
    }
    /// Every project of these targets, on Machines that run workers as well.
    pub(crate) fn heads(db: Journal, targets: Vec<Target>, original: String) -> Result<Self> {
        Self::open(db, targets, false, original)
    }
    fn open(db: Journal, targets: Vec<Target>, dedicated: bool, original: String) -> Result<Self> {
        let places: std::collections::BTreeSet<_> = targets
            .iter()
            .map(|t| (&t.worker, &t.code, &t.source_path))
            .collect();
        ensure!(
            !targets.is_empty()
                && (!dedicated || targets.len() == 1)
                && places.len() == targets.len()
                && targets.iter().all(|t| {
                    t.valid()
                        && !t.service.is_empty()
                        && t.worker != t.code
                        && targets.iter().all(|o| o.code != t.worker)
                }),
            "invalid execution placement"
        );
        db.write_with(|tx|{
            let tracked=tx.prepare("SELECT 1 FROM sqlite_master WHERE name='execution_pending'")?.exists([])?;
            tx.execute_batch(storage::SCHEMA)?;
            if !tracked {
                // Older journals had no completion evidence.
                tx.execute("INSERT INTO execution_pending SELECT session,operation,lower(hex(randomblob(16))) FROM execution_operations",[])?;
            }
            Ok(())
        })?;
        Ok(Self {
            db,
            targets,
            dedicated,
            table: Mutex::default(),
            original,
            changes: AtomicU64::new(0),
        })
    }
    /// The name of the only project, where the code Machine serves nothing else.
    pub(crate) fn workspace(&self) -> Option<&str> {
        self.dedicated.then(|| self.targets[0].workspace.as_str())
    }
    pub(crate) fn dedicated(&self) -> bool {
        self.dedicated
    }
    pub(crate) fn serves(&self, worker: &str, code: &str, source: &str) -> bool {
        !self.dedicated && self.route(worker, code, source).is_some()
    }
    fn route(&self, worker: &str, code: &str, source: &str) -> Option<&Target> {
        self.targets
            .iter()
            .find(|t| t.worker == worker && t.code == code && t.source_path == source)
    }
    /// Commit the route of a new session together with its registration.
    pub(crate) fn choose(
        &self,
        tx: &rusqlite::Transaction<'_>,
        s: &str,
        worker: &str,
        code: &str,
        source: &str,
    ) -> Result<()> {
        let target = self
            .route(worker, code, source)
            .ok_or_else(|| anyhow::anyhow!("no execution placement"))?;
        // Without a request ID nothing was asked of a Machine yet.
        tx.execute(
            "INSERT INTO execution_routes(session,target,request) VALUES(?,?,'')",
            rusqlite::params![s, serde_json::to_vec(target)?],
        )?;
        Ok(())
    }
    /// The committed route, if its place is still configured.
    fn target(&self, s: &str) -> Result<Option<Target>> {
        use rusqlite::OptionalExtension;
        let stored = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT target FROM execution_routes WHERE session=?",
                    [s],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?)
        })?;
        let Some(stored) = stored else {
            return Ok(self.dedicated.then(|| self.targets[0].clone()));
        };
        let stored: Target = serde_json::from_slice(&stored)?;
        Ok(self.configured(&stored).then_some(stored))
    }
    fn configured(&self, stored: &Target) -> bool {
        self.targets.iter().any(|t| {
            if self.dedicated {
                t == stored
            } else {
                t.same_place(stored)
            }
        })
    }
    fn works(&self, machine: &str) -> bool {
        self.targets.iter().any(|t| t.worker == machine)
    }
    /// A number that never stays the same across a lost line of any Machine.
    pub(crate) fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }
    /// Whether both Machines of this session are there now.
    pub(crate) fn both_online(&self, s: &str) -> bool {
        self.target(s).ok().flatten().is_some_and(|target| {
            self.lock().is_ok_and(|t| {
                [&target.worker, &target.code]
                    .iter()
                    .all(|m| t.lines.current(m).is_some())
            })
        })
    }
    pub(crate) fn participates(&self, machine: &str) -> bool {
        self.targets
            .iter()
            .any(|t| machine == t.worker || machine == t.code)
    }

    pub(crate) fn register(
        &self,
        scope: &str,
        dispatch: std::sync::Arc<tokio::sync::Notify>,
    ) -> Result<()> {
        let mut table = self
            .table
            .lock()
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?;
        ensure!(
            !table.dispatch.contains_key(scope),
            "duplicate execution scope"
        );
        table.dispatch.insert(scope.into(), dispatch);
        Ok(())
    }

    // The session registration survives both reconnect and service restart.
    // A line change affects all relay accounts, a reply only its owner.
    fn wake(&self, table: &Table, session: &str) {
        if table.dispatch.len() == 1 {
            if let Some(only) = table.dispatch.values().next() {
                only.notify_one();
            }
        } else if let Ok(Some(scope)) =
            crate::join::Joined::account_of(&self.db, session, &self.original)
            && let Some(dispatch) = table.dispatch.get(&scope)
        {
            dispatch.notify_one();
        }
    }

    #[cfg(test)]
    pub(super) fn waited(&self) {
        self.table.lock().unwrap().again.clear();
    }
    #[cfg(test)]
    pub(super) fn stops_due(&self) {
        self.table.lock().unwrap().stops.values_mut().for_each(|e| {
            e.due();
        });
    }
    fn lock(&self) -> Checked<std::sync::MutexGuard<'_, Table>> {
        self.table.lock().map_err(|_| Error::Closed)
    }

    pub(crate) fn place(&self, machine: &str, launch: &mut StartSession) -> Checked<()> {
        let s = &launch.session_id;
        let Some(target) = self.target(s).map_err(|_| Error::Storage)? else {
            return Err(Error::Untrusted);
        };
        if machine != target.worker
            || !s.starts_with("n-")
            || s.len() <= 2
            || !p::valid_operation_id(s)
            || launch.execution_binding.is_some()
        {
            return Err(Error::Untrusted);
        }
        let mut table = self.lock()?;
        if self.recovery_id(s).map_err(|_| Error::Storage)?.is_some() {
            return Err(Error::Busy);
        }
        if matches!(table.sessions.get(s), Some(Entry::Held(_))) {
            table.sessions.remove(s);
        }
        if let Some(entry) = table.sessions.get(s) {
            if let Entry::Active(r) = entry
                && let Some(binding) = r.for_start()
                && r.online(&table.lines)
            {
                launch.cwd = binding.runtime.cwd.clone();
                launch.execution_binding = Some(Box::new(
                    machine_wire::execution::LaunchBinding::Split(binding.clone()),
                ));
                return Ok(());
            }
            return Err(Error::Busy);
        }
        if table.sessions.len() >= 64 {
            return self.capacity(s);
        }
        let Some(line) = table.lines.current(machine) else {
            return Err(Error::Closed);
        };
        table.again.retain(|_, at| Instant::now() < *at);
        if table.again.contains_key(s) {
            return Err(Error::Busy);
        }
        if let Some(mut r) = self.saved(s, &line)? {
            if matches!(
                r.state,
                State::Closing
                    | State::Closed
                    | State::Held(Reason::UnconfirmedClose | Reason::InvalidBinding)
            ) {
                return Err(Error::Busy);
            }
            if r.binding.is_some() {
                if r.state != State::Dormant
                    && r.worker
                        .as_ref()
                        .is_some_and(|(_, epoch)| !epoch.is_empty())
                {
                    return Err(Error::Busy);
                }
                if self.ticket(s).map_err(|_| Error::Storage)?.is_some() {
                    return Err(Error::Busy);
                }
                r.worker = Some((line, String::new()));
                r.verify(&mut table.lines)?;
            } else {
                if table.lines.current(&target.code).is_none() {
                    return Err(Error::Busy);
                }
                r.code = table.lines.current(&target.code);
                r.state = State::Preparing;
                r.dispatch(
                    &mut table.lines,
                    Action::Prepare {
                        session_id: s.clone(),
                        workspace_id: r.intent.workspace_id.clone(),
                        runtime: r.intent.runtime.clone(),
                    },
                    Kind::Prepare,
                )
                .map_err(|_| Error::Storage)?;
            }
            table.sessions.insert(s.clone(), Entry::Active(Box::new(r)));
            return Err(Error::Busy);
        }
        let id = self
            .db
            .write_with(|tx| {
                let id = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| {
                    r.get::<_, String>(0)
                })?;
                let count = tx.execute(
                    "INSERT INTO execution_routes(session,target,request) VALUES(?,?,?)
                     ON CONFLICT(session) DO UPDATE SET request=excluded.request,reason=NULL
                     WHERE target=excluded.target",
                    rusqlite::params![s, serde_json::to_vec(&target)?, id],
                )?;
                ensure!(count == 1, "execution placement changed");
                Ok(id)
            })
            .map_err(|_| Error::Storage)?;
        let entry = if table.lines.current(&target.code).is_none() {
            self.failed(s, Reason::CodeOffline)?;
            return Err(Error::Busy);
        } else if table.lines.send(
            &line,
            Frame::Command {
                command: Control::Execution {
                    request_id: id.clone(),
                    request: Box::new(Request {
                        service_id: target
                            .worker_service
                            .as_ref()
                            .unwrap_or(&target.service)
                            .clone(),
                        machine_id: machine.into(),
                        action: Action::PrepareRuntime {
                            session_id: s.clone(),
                        },
                    }),
                },
            },
        ) {
            Entry::Runtime {
                target: Box::new(target),
                line,
                id,
                since: Instant::now(),
                kind: match launch.provider.as_str() {
                    "claude-code" => ProviderKind::Claude,
                    "antigravity" => ProviderKind::Antigravity,
                    _ => ProviderKind::Codex,
                },
            }
        } else {
            self.failed(s, Reason::WorkerOffline)?;
            return Err(Error::Busy);
        };
        table.sessions.insert(s.clone(), entry);
        Err(Error::Busy)
    }
    fn failed(&self, s: &str, why: Reason) -> Checked<Entry> {
        self.db
            .write_with(|tx| {
                tx.execute(
                    "UPDATE execution_routes SET reason=? WHERE session=?",
                    rusqlite::params![serde_json::to_vec(&why)?, s],
                )?;
                Ok(())
            })
            .map_err(|_| Error::Storage)?;
        Ok(Entry::Held(why))
    }
    pub(crate) fn state(&self, s: &str) -> Result<Option<State>> {
        // The place of this session was taken out of the configuration.
        if !self.dedicated && reserved(&self.db, s)? && self.target(s)?.is_none() {
            return Ok(Some(State::Held(Reason::InvalidBinding)));
        }
        let table = self
            .table
            .lock()
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?;
        if self.recovery_id(s)?.is_some() {
            if matches!(table.sessions.get(s),Some(Entry::Active(r)) if r.state == State::Recovering)
            {
                return Ok(Some(State::Recovering));
            }
            return Ok(Some(State::Held(Reason::Lost)));
        }
        if let Some(entry) = table.sessions.get(s) {
            return Ok(Some(match entry {
                Entry::Active(r)
                    if r.state == State::Held(Reason::UnknownCall) && self.ticket(s)?.is_none() =>
                {
                    State::Held(Reason::Interrupted)
                }
                Entry::Active(r) => r.state(),
                Entry::Held(why) => State::Held(*why),
                Entry::Runtime { .. } => State::Preparing,
            }));
        }
        if self.ticket(s)?.is_some() {
            return Ok(Some(State::Held(Reason::UnknownCall)));
        }
        use rusqlite::OptionalExtension;
        let prior = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT reason FROM execution_routes WHERE session=? AND (request<>'' OR reason IS NOT NULL)",
                    [s],
                    |r| r.get::<_, Option<Vec<u8>>>(0),
                )
                .optional()?)
        })?;
        Ok(match prior {
            None => None,
            Some(Some(bytes)) => Some(State::Held(serde_json::from_slice(&bytes)?)),
            Some(None) => Some(match Relay::after_restart(&self.db, s)? {
                None | Some(State::Held(Reason::UnknownCall)) => State::Held(Reason::Interrupted),
                Some(state) => state,
            }),
        })
    }
    fn tick(&self, table: &mut Table) -> Checked<()> {
        let now = Instant::now();
        for (s, entry) in &mut table.sessions {
            match entry {
                Entry::Runtime { target, .. } if table.lines.current(&target.code).is_none() => {
                    *entry = self.failed(s, Reason::CodeOffline)?;
                }
                Entry::Runtime { line, since, .. }
                    if !current(&table.lines, line) || now.duration_since(*since) >= DEADLINE =>
                {
                    *entry = self.failed(s, Reason::WorkerOffline)?;
                }
                Entry::Active(r) => {
                    r.tick(&mut table.lines, now).map_err(|_| Error::Storage)?;
                    if matches!(
                        r.state,
                        State::Held(Reason::CodeOffline | Reason::Interrupted)
                    ) && r.binding.is_some()
                        && r.again.is_none_or(|at| now >= at)
                        && table.lines.current(&r.intent.machine_id).is_some()
                    {
                        r.verify(&mut table.lines)?;
                    }
                }
                _ => {}
            }
        }
        table.sessions.retain(|_, entry| match entry {
            Entry::Held(_) => false,
            Entry::Active(r) => {
                !matches!(
                    r.state,
                    State::Closed | State::Dormant | State::Held(Reason::WorkerOffline)
                ) && !(r.binding.is_none() && matches!(r.state, State::Held(_)))
            }
            _ => true,
        });
        Ok(())
    }
    fn response(&self, table: &mut Table, line: &Line, event: Event) -> Checked<()> {
        let Event::ExecutionResponse {
            ref request_id,
            ref response,
        } = event;
        if self.stopped_one(table, line, request_id, response) {
            return Ok(());
        }
        let mut owner = None;
        for (s, entry) in &mut table.sessions {
            match entry {
                Entry::Runtime {
                    target,
                    line: from,
                    id,
                    kind,
                    ..
                } if from == line && id == request_id => {
                    owner = Some(s.clone());
                    let t = target.as_ref();
                    let Response::RuntimePrepared { runtime } = response.as_ref() else {
                        let why = match response.as_ref() {
                            Response::Refused { reason } if transient(*reason) => {
                                table.again.insert(s.clone(), Instant::now() + AGAIN);
                                passing(*reason)
                            }
                            _ => Reason::InvalidBinding,
                        };
                        *entry = self.failed(s, why)?;
                        break;
                    };
                    let intent = PreparationV1 {
                        schema: 1,
                        phase: "preparing".into(),
                        runtime: runtime.clone(),
                        machine_id: t.code.clone(),
                        workspace_id: t.workspace.clone(),
                        source_path: t.source_path.clone(),
                        executor_digest: t.executor_digest.clone(),
                    };
                    if runtime.machine_id != t.worker || intent.validate().is_err() {
                        *entry = self.failed(s, Reason::InvalidBinding)?;
                        break;
                    }
                    let mut relay = Relay::prepare(
                        self.db.clone(),
                        t.service.clone(),
                        s.clone(),
                        *kind,
                        intent,
                        &mut table.lines,
                    )
                    .map_err(|_| Error::Storage)?;
                    relay.worker = Some((line.clone(), String::new()));
                    *entry = Entry::Active(Box::new(relay));
                    break;
                }
                Entry::Active(r) if r.pending.contains_key(request_id) => {
                    if r.response(&mut table.lines, line, event)
                        .map_err(|_| Error::Storage)?
                    {
                        owner = Some(s.clone());
                        table
                            .ended
                            .extend(r.ended.drain(..).map(|what| (s.clone(), what)));
                        // A note too many costs one question at the next Stop.
                        let over = table.ended.len().saturating_sub(4096);
                        table.ended.drain(..over);
                        if r.binding.is_none() && matches!(r.state, State::Held(_))
                            || r.state == State::Held(Reason::UnconfirmedClose)
                        {
                            table.again.insert(s.clone(), Instant::now() + AGAIN);
                        }
                    }
                    break;
                }
                _ => {}
            }
        }
        if let Some(s) = owner {
            self.wake(table, &s);
        }
        table
            .sessions
            .retain(|_, e| !matches!(e,Entry::Active(r) if r.state==State::Dormant));
        Ok(())
    }
}

impl Table {
    fn allowed(&self, s: &str, start: bool) -> bool {
        let state = if start {
            State::Prepared
        } else {
            State::Running
        };
        matches!(self.sessions.get(s), Some(Entry::Active(r)) if r.state()==state && r.online(&self.lines)
            && r.worker.as_ref().is_some_and(|(line,_)|current(&self.lines,line)))
    }
}

impl Execution for Network {
    fn code_only(&self, machine: &str) -> bool {
        self.dedicated && machine == self.targets[0].code
    }
    fn online(&self, line: Line, wake: SyncSender<()>) -> Checked<()> {
        let mut t = self.lock()?;
        if t.lines.0.contains_key(&line.machine) {
            return Err(Error::Conflict);
        }
        self.changes.fetch_add(1, Ordering::SeqCst);
        t.lines.0.insert(
            line.machine.clone(),
            Peer {
                line,
                wake,
                out: VecDeque::new(),
            },
        );
        for dispatch in t.dispatch.values() {
            dispatch.notify_one();
        }
        Ok(())
    }
    fn offline(&self, line: &Line) {
        if let Ok(mut t) = self.lock()
            && current(&t.lines, line)
        {
            self.changes.fetch_add(1, Ordering::SeqCst);
            t.lines.0.remove(&line.machine);
            let _ = self.tick(&mut t);
            // Sessions of other worker Machines go on.
            t.sessions.retain(|_, entry| match entry {
                Entry::Runtime { line: l, .. } => l.machine != line.machine,
                Entry::Active(r) => r.intent.runtime.machine_id != line.machine,
                Entry::Held(_) => true,
            });
            for dispatch in t.dispatch.values() {
                dispatch.notify_one();
            }
        }
    }
    fn accept(&self, line: &Line, packet: Frame) -> Checked<()> {
        let mut table = self.lock()?;
        if !current(&table.lines, line) {
            return Err(Error::Stale);
        }
        match packet {
            Frame::Event { event } => self.response(&mut table, line, event),
            Frame::Runtime {
                frame: Runtime::ExecutionRequest { request },
            } => {
                let Table {
                    sessions, lines, ..
                } = &mut *table;
                if let Some(Entry::Active(r)) = sessions.get_mut(&request.session_id) {
                    r.request(lines, line, *request)
                        .map_err(|_| Error::Storage)?;
                } else {
                    let reply = RuntimeReply {
                        session_id: request.session_id,
                        worker_epoch: request.worker_epoch,
                        request_id: request.request_id,
                        scope: Scope::from_binding(&request.binding),
                        response: Response::Refused {
                            reason: Refusal::Unavailable,
                        },
                    };
                    if !lines.send(
                        line,
                        Frame::Runtime {
                            frame: Runtime::ExecutionReply {
                                reply: Box::new(reply),
                            },
                        },
                    ) {
                        return Err(Error::Limit);
                    }
                }
                Ok(())
            }
            _ => Err(Error::Protocol),
        }
    }
    fn worker(&self, line: &Line, view: &View) -> Checked<()> {
        let mut table = self.lock()?;
        self.observe(&mut table, line, view)
    }
    fn first_byte(&self, s: &str, start: bool, write: &mut dyn FnMut()) -> Checked<()> {
        let table = self.table.try_lock().map_err(|e| match e {
            std::sync::TryLockError::WouldBlock => Error::Busy,
            _ => Error::Closed,
        })?;
        if !table.allowed(s, start) {
            return Err(Error::Stale);
        }
        write();
        Ok(())
    }
    fn reviewed(&self, s: &str, worker: &str) -> Option<u64> {
        use rusqlite::OptionalExtension;
        // Unreadable means that nobody looked.
        self.db
            .read_with(|tx| {
                Ok(tx
                    .query_row(
                        "SELECT body FROM execution_operations WHERE session=? AND operation=? AND epoch<>?",
                        [s, storage::REVIEWED, worker],
                        |r| r.get::<_, Vec<u8>>(0),
                    )
                    .optional()?)
            })
            .ok()
            .flatten()
            .and_then(|n| serde_json::from_slice(&n).ok())
    }
    fn allowed(&self, s: &str, start: bool) -> bool {
        self.lock().is_ok_and(|t| t.allowed(s, start))
    }
    fn flush(&self, line: &Line, send: &mut dyn FnMut(&str) -> Checked<()>) -> Checked<()> {
        let mut table = self.lock()?;
        self.tick(&mut table)?;
        if !current(&table.lines, line) {
            return Err(Error::Stale);
        }
        while let Some(frame) = table
            .lines
            .0
            .get_mut(&line.machine)
            .and_then(|p| p.out.pop_front())
        {
            if let Frame::Command {
                command: Control::Execution { request_id, .. },
            } = &frame
                && !table.stops.values().any(|e| e.asked(request_id))
                && !table.sessions.values().any(|e| match e {
                    Entry::Runtime { id, .. } => id == request_id,
                    Entry::Active(r) => r.pending.contains_key(request_id),
                    _ => false,
                })
            {
                continue;
            }
            match send(&frame.encode().map_err(|_| Error::Protocol)?) {
                Ok(()) => {}
                // The line is behind. The next round starts with this frame.
                Err(Error::Busy) => {
                    if let Some(peer) = table.lines.0.get_mut(&line.machine) {
                        peer.out.push_front(frame);
                    }
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}
