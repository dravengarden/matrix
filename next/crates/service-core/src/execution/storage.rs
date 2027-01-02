use super::*;
use rusqlite::{OptionalExtension, params};

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS execution_recovery(
 session TEXT PRIMARY KEY, previous BLOB NOT NULL, operation TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS execution_pending(
 session TEXT NOT NULL,operation TEXT NOT NULL, ticket TEXT NOT NULL,
 PRIMARY KEY(session,operation));
CREATE TABLE IF NOT EXISTS execution_sessions(
 session TEXT PRIMARY KEY, service TEXT NOT NULL, intent BLOB NOT NULL,
 state BLOB NOT NULL, binding BLOB, epoch TEXT, stored INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS execution_operations(
 session TEXT NOT NULL, epoch TEXT NOT NULL, operation TEXT NOT NULL, body BLOB NOT NULL,
 PRIMARY KEY(session,operation));
CREATE INDEX IF NOT EXISTS execution_ends ON execution_operations(session,operation)
 WHERE operation>='end ' AND operation<'end!';
CREATE TABLE IF NOT EXISTS execution_routes(session TEXT PRIMARY KEY, target BLOB NOT NULL, request TEXT NOT NULL, reason BLOB);";

/// Not an operation ID. It stands beside the commands because a release
/// without it refuses to go back to a file with rows in a table it lacks.
pub(super) const REVIEWED: &str = "reviewed effect";

/// Running commands are noted here too, for the same reason: `run ` and the
/// operation of the start, with the process as body. Once a person wants the
/// end, the note says `end ` until the Machine with the files confirms it.
/// No operation ID has a space.
const WISH: &str = "stop wanted";

/// What becomes of a worker's request.
pub(super) enum Admission {
    Send(Command, Expected),
    /// A command asked for after an accepted Stop or End. Nothing is recorded.
    Stopped,
    Invalid,
}

/// Stop, as far as the Machine with the files has confirmed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// By this Machine, not yet.
    Asked(String),
    Ended,
}

/// In the commit that accepts a Stop or an End. Every command of the session
/// has to end, and none that its worker asks for before the next prompt starts.
pub(crate) fn wish(tx: &rusqlite::Transaction<'_>, s: &str) -> Result<()> {
    if reserved_in(tx, s)? {
        tx.execute(
            "UPDATE OR REPLACE execution_operations SET operation='end '||substr(operation,5)
             WHERE session=? AND operation>='run ' AND operation<'run!'",
            [s],
        )?;
        tx.execute(
            "INSERT INTO execution_operations(session,epoch,operation,body) VALUES(?,'',?,X'')
             ON CONFLICT DO NOTHING",
            params![s, WISH],
        )?;
    }
    Ok(())
}

/// A later turn begins. What was to end before it still has to.
pub(crate) fn go_on(tx: &rusqlite::Transaction<'_>, s: &str) -> Result<()> {
    if reserved_in(tx, s)? {
        tx.execute(
            "DELETE FROM execution_operations WHERE session=? AND operation=?",
            params![s, WISH],
        )?;
    }
    Ok(())
}

pub(crate) fn stopping(tx: &rusqlite::Transaction<'_>, s: &str) -> Result<Option<Stopped>> {
    if !reserved_in(tx, s)? {
        return Ok(None);
    }
    let has = |sql| -> Result<bool> { Ok(tx.prepare(sql)?.exists([s])?) };
    if has(
        "SELECT 1 FROM execution_operations WHERE session=? AND operation>='end ' AND operation<'end!'",
    )? {
        let target: Vec<u8> = tx.query_row(
            "SELECT target FROM execution_routes WHERE session=?",
            [s],
            |r| r.get(0),
        )?;
        return Ok(Some(Stopped::Asked(
            serde_json::from_slice::<Target>(&target)?.code,
        )));
    }
    Ok(
        has("SELECT 1 FROM execution_operations WHERE session=? AND operation='stop wanted'")?
            .then_some(Stopped::Ended),
    )
}

/// One command that has to end, and where.
pub(super) struct Wanted {
    pub(super) session: String,
    pub(super) start: String,
    pub(super) process: String,
    pub(super) service: String,
    pub(super) state: State,
    pub(super) binding: Option<BindingV1>,
}

/// At most 4096, and the index holds no other rows.
pub(super) fn wanted(db: &Journal) -> Result<Vec<Wanted>> {
    db.read_with(|tx| {
        let mut q = tx.prepare(
            "SELECT o.session,substr(o.operation,5),o.body,s.service,s.state,s.binding
             FROM execution_operations o INDEXED BY execution_ends
             JOIN execution_sessions s ON s.session=o.session
             WHERE o.operation>='end ' AND o.operation<'end!' LIMIT 4096",
        )?;
        let mut rows = q.query([])?;
        let mut all = Vec::new();
        while let Some(r) = rows.next()? {
            all.push(Wanted {
                session: r.get(0)?,
                start: r.get(1)?,
                process: String::from_utf8(r.get(2)?)?,
                service: r.get(3)?,
                state: serde_json::from_slice(&r.get::<_, Vec<u8>>(4)?)?,
                binding: r
                    .get::<_, Option<Vec<u8>>>(5)?
                    .map(|b| serde_json::from_slice(&b))
                    .transpose()?,
            });
        }
        Ok(all)
    })
}

/// These commands are over. One short commit for all since the last look.
pub(super) fn over(db: &Journal, ended: &[(String, Ended)]) -> Result<()> {
    db.write_with(|tx| {
        for (s, what) in ended {
            match what {
                // Two ranges, each only as long as what runs. Never its history.
                Ended::Process(process) => {
                    tx.execute(
                        "DELETE FROM execution_operations WHERE session=? AND body=?
                         AND operation>='run ' AND operation<'run!'",
                        params![s, process.as_bytes()],
                    )?;
                    tx.execute(
                        "DELETE FROM execution_operations WHERE session=? AND body=?
                         AND operation>='end ' AND operation<'end!'",
                        params![s, process.as_bytes()],
                    )?;
                }
                Ended::Start(start) => {
                    tx.execute(
                        "DELETE FROM execution_operations WHERE session=?1
                         AND operation IN ('run '||?2,'end '||?2)",
                        params![s, start],
                    )?;
                }
            }
        }
        Ok(())
    })
}

/// What a Stop has to end. A tool server serves later turns too, and the
/// worker never ends it with a turn.
fn process(invocation: &p::Invocation) -> Option<&str> {
    (invocation.method == "process/start")
        .then(|| invocation.params["processId"].as_str())
        .flatten()
        .filter(|id| !id.starts_with("cowboy-worker-mcp-"))
}

/// A person ends this worker knowing its effect `n`. The workers after it
/// report the same effect, which then holds nothing any more.
pub(crate) fn review(tx: &rusqlite::Transaction<'_>, s: &str, worker: &str, n: u64) -> Result<()> {
    if reserved_in(tx, s)? {
        tx.execute(
            "INSERT INTO execution_operations(session,epoch,operation,body) VALUES(?,?,?,?)
             ON CONFLICT(session,operation) DO UPDATE SET epoch=excluded.epoch,body=excluded.body",
            params![s, worker, REVIEWED, serde_json::to_vec(&n)?],
        )?;
    }
    Ok(())
}

/// Nothing of this session is left on the Machine with its files.
pub(crate) fn closed(tx: &rusqlite::Transaction<'_>, s: &str) -> Result<bool> {
    let state: Option<Vec<u8>> = tx
        .query_row(
            "SELECT state FROM execution_sessions WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?;
    // Without this row nobody asked that Machine for a workspace.
    Ok(match state {
        None => true,
        Some(state) => serde_json::from_slice::<State>(&state)? == State::Closed,
    })
}

impl Relay {
    /// Writes only the state. What the session holds stays the same.
    pub(super) fn mark(&mut self, state: State) -> Result<()> {
        self.db.write_with(|tx| {
            ensure!(
                tx.execute(
                    "UPDATE execution_sessions SET state=? WHERE session=?",
                    params![serde_json::to_vec(&state)?, self.session]
                )? == 1,
                "missing execution owner"
            );
            Ok(())
        })?;
        self.state = state;
        Ok(())
    }
    pub(super) fn reserve(&self) -> Result<()> {
        self.db.write_with(|tx| {
            tx.execute_batch(SCHEMA)?;
            tx.execute(
                "INSERT INTO execution_sessions(session,service,intent,state) VALUES(?,?,?,?)",
                params![
                    self.session,
                    self.service,
                    serde_json::to_vec(&self.intent)?,
                    serde_json::to_vec(&self.state)?
                ],
            )?;
            Ok(())
        })
    }

    fn completed_inner(&self, operation: &str) -> Result<()> {
        self.db.write_with(|tx| {
            tx.execute(
                "DELETE FROM execution_pending WHERE session=? AND operation=?",
                params![self.session, operation],
            )?;
            Ok(())
        })
    }
    /// Whether a command of this session was answered, or reviewed by a person.
    pub(super) fn settled(&self, operation: &str) -> Result<bool> {
        self.db.read_with(|tx| {
            Ok(!tx
                .prepare("SELECT 1 FROM execution_pending WHERE session=? AND operation=?")?
                .exists(params![self.session, operation])?)
        })
    }
    pub(super) fn completed(&mut self, operation: &str) -> Result<()> {
        self.completed_inner(operation)
            .inspect_err(|_| self.state = State::Held(Reason::Storage))
    }
    pub(super) fn record(&mut self, mut state: State) -> Result<()> {
        if matches!(state, State::Closed | State::Held(Reason::UnconfirmedClose)) {
            return self.mark(state);
        }
        self.state = State::Held(Reason::Storage);
        self.db.write_with(|tx| {
            // A failed poll or an observation of an already reviewed command
            // needs a binding check. Only an unresolved invocation needs a person.
            if state == State::Held(Reason::UnknownCall)
                && !tx
                    .prepare("SELECT 1 FROM execution_pending WHERE session=?")?
                    .exists([&self.session])?
            {
                state = State::Held(Reason::Interrupted);
            }
            if state == State::Held(Reason::Lost) {
                let previous = self
                    .binding
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("missing workspace"))?;
                tx.execute(
                    "INSERT INTO execution_recovery(session,previous,operation)
                     VALUES(?,?,lower(hex(randomblob(16)))) ON CONFLICT(session) DO NOTHING",
                    params![self.session, serde_json::to_vec(previous)?],
                )?;
            }
            ensure!(
                tx.execute(
                    "UPDATE execution_sessions SET state=?,binding=?,epoch=? WHERE session=?",
                    params![
                        serde_json::to_vec(&state)?,
                        self.binding.as_ref().map(serde_json::to_vec).transpose()?,
                        self.worker.as_ref().map(|(_, e)| e),
                        self.session
                    ]
                )? == 1,
                "missing execution owner"
            );
            if state == State::Prepared
                && let Some(b) = &self.binding
            {
                show_worktree(tx, &self.session, b)?;
            }
            Ok(())
        })?;
        self.state = state;
        Ok(())
    }

    /// For the startup inventory only. No line, binding or unfinished action
    /// is reconstructed as live authority after a process loss.
    pub fn after_restart(db: &Journal, session: &str) -> Result<Option<State>> {
        db.read_with(|tx| {
            if !tx
                .prepare("SELECT 1 FROM sqlite_master WHERE name='execution_sessions'")?
                .exists([])?
            {
                return Ok(None);
            }
            let state = tx
                .query_row(
                    "SELECT state FROM execution_sessions WHERE session=?",
                    [session],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?;
            state
                .map(|s| {
                    Ok(match serde_json::from_slice(&s)? {
                        terminal @ (State::Closed | State::Held(_)) => terminal,
                        State::Dormant => State::Dormant,
                        State::Closing => State::Held(Reason::UnconfirmedClose),
                        State::Running => State::Held(Reason::UnknownCall),
                        _ => State::Held(Reason::Interrupted),
                    })
                })
                .transpose()
        })
    }

    pub(super) fn admit(&self, command: Command) -> Result<Admission> {
        let (_, epoch) = self
            .worker
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no execution owner"))?;
        match command {
            Command::Describe => Ok(Admission::Send(command, Expected::Ready)),
            Command::Events { wait_ms, .. } if wait_ms <= p::MAX_WAIT_MS => {
                Ok(Admission::Send(command, Expected::Events))
            }
            Command::Observe {
                ref operation_id,
                wait_ms,
            } if wait_ms <= p::MAX_WAIT_MS && p::valid_operation_id(operation_id) => {
                let known = self.db.read_with(|tx| {
                    let mut query = tx.prepare(
                        "SELECT 1 FROM execution_operations
                         WHERE session=? AND epoch=? AND operation=?",
                    )?;
                    Ok(query.exists(params![self.session, epoch, operation_id])?)
                })?;
                Ok(if known {
                    Admission::Send(command, Expected::Operation)
                } else {
                    Admission::Invalid
                })
            }
            Command::Invoke {
                invocation,
                wait_ms,
            } if wait_ms <= p::MAX_WAIT_MS && invocation.validate() => {
                let body = serde_json::to_vec(&invocation)?;
                self.db.write_with(|tx| {
                    // Compare exact private bytes, including opaque parameters.
                    let previous = tx.query_row(
                        "SELECT epoch,body FROM execution_operations WHERE session=? AND operation=?",
                        params![self.session, invocation.operation_id],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                    ).optional()?;
                    if let Some((owner, previous)) = previous {
                        if owner != *epoch || previous != body {
                            return Ok(Admission::Invalid);
                        }
                        let lookup = Command::Observe { operation_id: invocation.operation_id, wait_ms };
                        return Ok(Admission::Send(lookup, Expected::Operation));
                    }
                    let process = process(&invocation);
                    if process.is_some()
                        && tx
                            .prepare_cached("SELECT 1 FROM execution_operations WHERE session=? AND operation=?")?
                            .exists(params![self.session, WISH])?
                    {
                        return Ok(Admission::Stopped);
                    }
                    // Stop at 256 MiB per session. Eviction would permit replay.
                    let rows = tx.execute(
                        "UPDATE execution_sessions SET stored=stored+?1
                         WHERE session=?2 AND epoch=?3 AND state=?4 AND stored+?1<=268435456",
                        params![body.len() as i64, self.session, epoch, serde_json::to_vec(&State::Running)?],
                    )?;
                    ensure!(rows == 1, "execution unavailable or storage full");
                    tx.execute(
                        "INSERT INTO execution_operations(session,epoch,operation,body) VALUES(?,?,?,?)",
                        params![self.session,epoch,invocation.operation_id,body],
                    )?;
                    if let Some(process) = process {
                        tx.execute(
                            "INSERT INTO execution_operations(session,epoch,operation,body)
                             VALUES(?1,?2,'run '||?3,?4)",
                            params![self.session, epoch, invocation.operation_id, process.as_bytes()],
                        )?;
                    }
                    tx.execute("INSERT INTO execution_pending VALUES(?,?,lower(hex(randomblob(16))))",params![self.session,invocation.operation_id])?;
                    Ok(Admission::Send(Command::Invoke { invocation, wait_ms }, Expected::Operation))
                })
            }
            _ => Ok(Admission::Invalid),
        }
    }
}

/// The worktree is the session's checkout for everything that looks at files.
/// A dedicated code Machine has no project row and nothing is shown.
fn show_worktree(tx: &rusqlite::Transaction<'_>, session: &str, binding: &BindingV1) -> Result<()> {
    if tx
        .prepare("SELECT 1 FROM sqlite_master WHERE name='service_projects'")?
        .exists([])?
    {
        tx.execute(
            "UPDATE service_projects SET cwd=? WHERE session=? AND machine=? AND root=? AND cwd IS NULL",
            params![
                binding.workspace.cwd,
                session,
                binding.environment.machine_id,
                binding.workspace.source_path
            ],
        )?;
    }
    Ok(())
}
