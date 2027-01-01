//! Restore authority only from a current worker observation and the code
//! Machine's read-only check against its original session contract.
use super::*;
use rusqlite::{OptionalExtension, Transaction, params};

impl Network {
    /// Nothing if its place was taken out of the configuration: that holds
    /// this session and no other one of the same Machine.
    pub(super) fn saved(&self, s: &str, line: &Line) -> Checked<Option<Relay>> {
        let Some((target, mut relay)) = self.stored(s)? else {
            return Ok(None);
        };
        if !self.configured(&target) {
            return Ok(None);
        }
        if target.worker != line.machine {
            return Err(Error::Stale);
        }
        if let Some((worker, _)) = &mut relay.worker {
            *worker = line.clone();
        }
        Ok(Some(relay))
    }

    /// As it was committed, whatever is configured now. Without a line.
    pub(super) fn stored(&self, s: &str) -> Checked<Option<(Target, Relay)>> {
        self.db
            .read_with(|tx| {
                let mut q = tx.prepare(
                    "SELECT target,service,intent,state,binding,epoch
                 FROM execution_routes JOIN execution_sessions USING(session) WHERE session=?",
                )?;
                let mut rows = q.query([s])?;
                let Some(row) = rows.next()? else {
                    return Ok(None);
                };
                let target: Target = serde_json::from_slice(&row.get::<_, Vec<u8>>(0)?)?;
                let service: String = row.get(1)?;
                let intent: PreparationV1 = serde_json::from_slice(&row.get::<_, Vec<u8>>(2)?)?;
                let state: State = serde_json::from_slice(&row.get::<_, Vec<u8>>(3)?)?;
                let binding: Option<BindingV1> = row
                    .get::<_, Option<Vec<u8>>>(4)?
                    .map(|b| serde_json::from_slice(&b))
                    .transpose()?;
                let epoch: String = row.get::<_, Option<String>>(5)?.unwrap_or_default();
                ensure!(
                    service == target.service
                        && intent.runtime.machine_id == target.worker
                        && intent.machine_id == target.code
                        && intent.workspace_id == target.workspace
                        && intent.source_path == target.source_path
                        && intent.executor_digest == target.executor_digest
                        && intent.validate().is_ok()
                        && binding
                            .as_ref()
                            .is_none_or(|b| intent.accepts(b) && b.workspace.worktree_id == s),
                    "execution placement changed"
                );
                let line = Line {
                    machine: target.worker.clone(),
                    generation: 0,
                };
                Ok(Some((
                    target,
                    Relay {
                        db: self.db.clone(),
                        session: s.into(),
                        service,
                        intent,
                        binding,
                        state,
                        code: None,
                        worker: Some((line, epoch)),
                        pending: HashMap::new(),
                        started: Vec::new(),
                        again: None,
                    },
                )))
            })
            .map_err(|_| Error::Stale)
    }

    pub(super) fn capacity(&self, s: &str) -> Checked<()> {
        let target = self
            .target(s)
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Untrusted)?;
        self.db
            .write_with(|tx| {
                tx.execute(
                    "INSERT INTO execution_routes(session,target,request,reason)
                 VALUES(?,?,lower(hex(randomblob(16))),?)
                 ON CONFLICT(session) DO UPDATE SET reason=excluded.reason",
                    params![
                        s,
                        serde_json::to_vec(&target)?,
                        serde_json::to_vec(&Reason::Capacity)?
                    ],
                )?;
                Ok(())
            })
            .map_err(|_| Error::Storage)?;
        Err(Error::Limit)
    }

    pub(crate) fn ticket(&self, s: &str) -> Result<Option<String>> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT ticket FROM execution_pending WHERE session=? ORDER BY rowid LIMIT 1",
                    [s],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }

    // Only a person can acknowledge a specific uncertainty. The original
    // command identity remains reserved, even after this receipt commits.
    pub(crate) fn acknowledge(
        &self,
        s: &str,
        ticket: &str,
        record: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        let mut t = self
            .table
            .lock()
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?;
        if let Some(Entry::Active(r)) = t.sessions.get(s) {
            ensure!(matches!(r.state, State::Held(_)), "execution still active");
        }
        self.db.write_with(|tx| {
            ensure!(
                tx.execute(
                    "DELETE FROM execution_pending WHERE session=? AND ticket=?",
                    (s, ticket)
                )? == 1,
                "wrong held input"
            );
            record(tx)
        })?;
        if let Some(Entry::Active(r)) = t.sessions.get_mut(s)
            && r.state == State::Held(Reason::UnknownCall)
        {
            r.state = State::Held(Reason::CodeOffline);
        }
        self.wake(&t, s);
        Ok(())
    }

    // Hibernation can commit after the final snapshot. A service loss can
    // also separate the terminal journal commit from the link callback.
    // Reconcile only the ended epoch, never the replacement's preparation.
    pub(crate) fn ended(&self, v: &View) -> Checked<()> {
        let Some(epoch) = v.binding.worker.as_deref().filter(|_| v.exited) else {
            return Ok(());
        };
        let s = &v.binding.launch.session_id;
        let mut t = self.lock()?;
        let Some(target) = self.target(s).map_err(|_| Error::Storage)? else {
            return Ok(());
        };
        let Some(line) = t.lines.current(&target.worker) else {
            return Err(Error::Closed);
        };
        let Some(r) = self.saved(s, &line)? else {
            return Ok(());
        };
        if matches!(
            r.state,
            State::Dormant | State::Closed | State::Closing | State::Held(Reason::UnconfirmedClose)
        ) || r.worker.as_ref().is_none_or(|(_, e)| e != epoch)
        {
            return Ok(());
        }
        self.observe(&mut t, &line, v)
    }

    pub(super) fn observe(&self, t: &mut Table, line: &Line, v: &View) -> Checked<()> {
        if !self.works(&line.machine) || !current(&t.lines, line) {
            return Err(Error::Stale);
        }
        let s = &v.binding.launch.session_id;
        let Some(epoch) = v.binding.worker.as_deref() else {
            return Ok(());
        };
        if !t.sessions.contains_key(s) {
            let Some(mut r) = self.saved(s, line)? else {
                return Ok(());
            };
            if r.binding.is_none()
                || matches!(
                    r.state,
                    State::Closed | State::Closing | State::Held(Reason::UnconfirmedClose)
                )
            {
                return Err(Error::Stale);
            }
            if r.state == State::Dormant {
                return Ok(());
            }
            if !v.exited && t.sessions.len() >= 64 {
                return self.capacity(s);
            }
            r.state = State::Held(Reason::WorkerOffline);
            if let Some(left) = t.left.remove(s) {
                r.started = left.started;
            }
            t.sessions.insert(s.clone(), Entry::Active(Box::new(r)));
        }
        let Some(Entry::Active(r)) = t.sessions.get_mut(s) else {
            return Err(Error::Stale);
        };
        if r.state == State::Recovering {
            return if v.exited { Ok(()) } else { Err(Error::Stale) };
        }
        if r.intent.runtime.machine_id != line.machine
            || r.binding.as_ref() != v.binding.launch.split_binding()
            || r.binding.is_none()
            || epoch.is_empty()
            || epoch.len() > 256
            || v.previous_worker.as_deref() == Some(epoch)
            || r.worker
                .as_ref()
                .is_some_and(|(_, old)| !old.is_empty() && old != epoch)
        {
            r.hold(&mut t.lines, Reason::InvalidBinding)
                .map_err(|_| Error::Storage)?;
            return Err(Error::Stale);
        }
        if v.exited {
            // The workspace belongs to the session. Only the worker ended.
            // Forget its transport slots but retain every operation receipt.
            r.pending.clear();
            r.worker = Some((line.clone(), epoch.into()));
            r.record(State::Dormant).map_err(|_| Error::Storage)?;
            t.sessions.remove(s);
            self.wake(t, s);
            return Ok(());
        }
        if v.unreachable || v.worker_fault {
            r.hold(&mut t.lines, Reason::WorkerOffline)
                .map_err(|_| Error::Storage)?;
            t.sessions.remove(s);
            return Ok(());
        }
        if r.state == State::Prepared && r.online(&t.lines) {
            r.activate(&t.lines, line.clone(), epoch.into())
                .map_err(|_| Error::Stale)?;
        } else if r.state == State::Verifying {
            // The first authenticated snapshot can arrive before Describe returns.
            r.worker = Some((line.clone(), epoch.into()));
        } else if matches!(r.state, State::Held(_)) {
            r.worker = Some((line.clone(), epoch.into()));
            r.verify(&mut t.lines)?;
        }
        Ok(())
    }
}

impl Relay {
    pub(super) fn verify(&mut self, lines: &mut Ports) -> Checked<()> {
        let Some((line, _)) = &self.worker else {
            return Ok(());
        };
        if !current(lines, line) {
            return Ok(());
        }
        if self.has_loss().map_err(|_| Error::Storage)? {
            self.state = State::Held(Reason::Lost);
            return Ok(());
        }
        if self
            .db
            .read_with(|tx| {
                Ok(tx
                    .prepare("SELECT 1 FROM execution_pending WHERE session=?")?
                    .exists([&self.session])?)
            })
            .map_err(|_| Error::Storage)?
        {
            self.state = State::Held(Reason::UnknownCall);
            return Ok(());
        }
        let Some(peer) = lines.0.get(&self.intent.machine_id) else {
            self.state = State::Held(Reason::CodeOffline);
            return Ok(());
        };
        if peer.out.len() >= QUEUE {
            self.state = State::Held(Reason::CodeOffline);
            return Ok(());
        }
        self.code = Some(peer.line.clone());
        let binding = self.binding.clone().ok_or(Error::Untrusted)?;
        self.state = State::Verifying;
        self.dispatch(
            lines,
            Action::Call {
                session_id: self.session.clone(),
                binding: Box::new(binding),
                command: Command::Describe,
            },
            Kind::Verify,
        )
        .map_err(|_| Error::Storage)
    }
}
