//! A host can dedicate one joined account to one cross-Machine route.
//! The session and the worker cannot choose or override that route.
use super::*;
use machine_link::{Error, Execution, View};
use machine_wire::StartSession;
use std::{
    collections::VecDeque,
    sync::{Mutex, mpsc::SyncSender},
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub service: String,
    pub worker: String,
    pub code: String,
    pub workspace: String,
    pub source_path: String,
    pub executor_digest: String,
}

impl Target {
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
        if peer.line != *to || peer.out.len() >= LIMIT {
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
}
enum Entry {
    Runtime {
        line: Line,
        id: String,
        since: Instant,
    },
    Active(Box<Relay>),
    Held(Reason),
}
#[derive(Default)]
struct Table {
    lines: Ports,
    sessions: HashMap<String, Entry>,
}
pub(crate) struct Network {
    db: Journal,
    target: Target,
    table: Mutex<Table>,
    notify: std::sync::Arc<tokio::sync::Notify>,
}
type Checked<T> = std::result::Result<T, Error>;

impl Network {
    pub(crate) fn new(
        db: Journal,
        target: Target,
        notify: std::sync::Arc<tokio::sync::Notify>,
    ) -> Result<Self> {
        ensure!(
            target.valid() && !target.service.is_empty(),
            "invalid execution placement"
        );
        db.write_with(|tx|{
            tx.execute_batch("CREATE TABLE IF NOT EXISTS execution_routes(session TEXT PRIMARY KEY, target BLOB NOT NULL, request TEXT NOT NULL, reason BLOB)")?;
            Ok(())
        })?;
        Ok(Self {
            db,
            target,
            table: Mutex::default(),
            notify,
        })
    }
    fn lock(&self) -> Checked<std::sync::MutexGuard<'_, Table>> {
        self.table.lock().map_err(|_| Error::Closed)
    }

    pub(crate) fn place(&self, machine: &str, launch: &mut StartSession) -> Checked<()> {
        let s = &launch.session_id;
        if machine != self.target.worker
            || !s.starts_with("n-")
            || s.len() <= 2
            || !p::valid_operation_id(s)
            || launch.execution_binding.is_some()
        {
            return Err(Error::Untrusted);
        }
        let mut table = self.lock()?;
        if let Some(entry) = table.sessions.get(s) {
            if let Entry::Active(r) = entry
                && let Some(binding) = r.for_start()
                && r.online(&table.lines)
            {
                launch.cwd = binding.runtime.cwd.clone();
                launch.execution_binding = Some(Box::new(binding.clone()));
                return Ok(());
            }
            return Err(Error::Busy);
        }
        if table.sessions.len() >= 64 {
            return Err(Error::Limit);
        }
        let Some(line) = table.lines.current(machine) else {
            return Err(Error::Closed);
        };
        let id = self
            .db
            .write_with(|tx| {
                let id = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| {
                    r.get::<_, String>(0)
                })?;
                tx.execute(
                    "INSERT INTO execution_routes(session,target,request) VALUES(?,?,?)",
                    rusqlite::params![s, serde_json::to_vec(&self.target)?, id],
                )?;
                Ok(id)
            })
            .map_err(|_| Error::Storage)?;
        let entry = if table.lines.current(&self.target.code).is_none() {
            self.failed(s, Reason::CodeOffline)?
        } else if table.lines.send(
            &line,
            Frame::Command {
                command: Control::Execution {
                    request_id: id.clone(),
                    request: Box::new(Request {
                        service_id: self.target.service.clone(),
                        machine_id: machine.into(),
                        action: Action::PrepareRuntime {
                            session_id: s.clone(),
                        },
                    }),
                },
            },
        ) {
            Entry::Runtime {
                line,
                id,
                since: Instant::now(),
            }
        } else {
            self.failed(s, Reason::WorkerOffline)?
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
        let table = self
            .table
            .lock()
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?;
        if let Some(entry) = table.sessions.get(s) {
            return Ok(Some(match entry {
                Entry::Active(r) => r.state(),
                Entry::Held(why) => State::Held(*why),
                Entry::Runtime { .. } => State::Preparing,
            }));
        }
        use rusqlite::OptionalExtension;
        let prior = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT reason FROM execution_routes WHERE session=?",
                    [s],
                    |r| r.get::<_, Option<Vec<u8>>>(0),
                )
                .optional()?)
        })?;
        Ok(match prior {
            None => None,
            Some(Some(bytes)) => Some(State::Held(serde_json::from_slice(&bytes)?)),
            Some(None) => {
                Some(Relay::after_restart(&self.db, s)?.unwrap_or(State::Held(Reason::Interrupted)))
            }
        })
    }
    fn tick(&self, table: &mut Table) -> Checked<()> {
        let now = Instant::now();
        for (s, entry) in &mut table.sessions {
            match entry {
                Entry::Runtime { .. } if table.lines.current(&self.target.code).is_none() => {
                    *entry = self.failed(s, Reason::CodeOffline)?;
                }
                Entry::Runtime { line, since, .. }
                    if !current(&table.lines, line) || now.duration_since(*since) >= DEADLINE =>
                {
                    *entry = self.failed(s, Reason::WorkerOffline)?;
                }
                Entry::Active(r) => {
                    r.tick(&mut table.lines, now).map_err(|_| Error::Storage)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn response(&self, table: &mut Table, line: &Line, event: Event) -> Checked<()> {
        let Event::ExecutionResponse {
            ref request_id,
            ref response,
        } = event;
        for (s, entry) in &mut table.sessions {
            match entry {
                Entry::Runtime { line: from, id, .. } if from == line && id == request_id => {
                    let t = &self.target;
                    let Response::RuntimePrepared { runtime } = response.as_ref() else {
                        *entry = self.failed(s, Reason::InvalidBinding)?;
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
                        ProviderKind::Codex,
                        intent,
                        &mut table.lines,
                    )
                    .map_err(|_| Error::Storage)?;
                    relay.worker = Some((line.clone(), String::new()));
                    *entry = Entry::Active(Box::new(relay));
                    break;
                }
                Entry::Active(r) if r.pending.contains_key(request_id) => {
                    r.response(&mut table.lines, line, event)
                        .map_err(|_| Error::Storage)?;
                    break;
                }
                _ => {}
            }
        }
        self.notify.notify_one();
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
        machine != self.target.worker
    }
    fn online(&self, line: Line, wake: SyncSender<()>) -> Checked<()> {
        let mut t = self.lock()?;
        if t.lines.0.contains_key(&line.machine) {
            return Err(Error::Conflict);
        }
        t.lines.0.insert(
            line.machine.clone(),
            Peer {
                line,
                wake,
                out: VecDeque::new(),
            },
        );
        self.notify.notify_one();
        Ok(())
    }
    fn offline(&self, line: &Line) {
        if let Ok(mut t) = self.lock()
            && current(&t.lines, line)
        {
            t.lines.0.remove(&line.machine);
            let _ = self.tick(&mut t);
            self.notify.notify_one();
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
                let Table { sessions, lines } = &mut *table;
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
        let Table { sessions, lines } = &mut *table;
        let Some(Entry::Active(r)) = sessions.get_mut(&view.binding.launch.session_id) else {
            return Ok(());
        };
        if r.worker.as_ref().map(|p| &p.0) != Some(line) || !current(lines, line) {
            return Err(Error::Stale);
        }
        if r.state == State::Running
            && r.worker.as_ref().map(|(_, epoch)| epoch) != view.binding.worker.as_ref()
        {
            return Err(Error::Stale);
        }
        if view.exited {
            if r.state == State::Running {
                // Event polls and Describe have no side effects. The worker is
                // gone, so their late responses have no recipient.
                r.pending.retain(|_, slot| slot.operation.is_some());
                if r.pending.is_empty() {
                    r.close(lines).map_err(|_| Error::Storage)?;
                } else {
                    r.hold(lines, Reason::UnknownCall)
                        .map_err(|_| Error::Storage)?;
                }
            }
        } else if r.state == State::Prepared
            && let Some(epoch) = &view.binding.worker
        {
            r.activate(lines, line.clone(), epoch.clone())
                .map_err(|_| Error::Stale)?;
        }
        Ok(())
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
                && !table.sessions.values().any(|e| match e {
                    Entry::Runtime { id, .. } => id == request_id,
                    Entry::Active(r) => r.pending.contains_key(request_id),
                    _ => false,
                })
            {
                continue;
            }
            send(&frame.encode().map_err(|_| Error::Protocol)?)?;
        }
        Ok(())
    }
}
