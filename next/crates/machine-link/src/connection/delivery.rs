//! A pending send owns the right to the stream, not the connection lock.
//! A disconnect can therefore revoke it even when no byte is moving.
use super::{Connection, Inner, Link, Phase};
use crate::{Action, Error, Gate, Hold, Ledger, Request, unknown, valid, wire};
use account_authority::{Authority, Kind, Reason, Sent, Stream};
use actor_contract::{Attempt, Outcome};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    task::{Context, Poll},
    time::Duration,
};

const RETRY: Duration = Duration::from_millis(1);

struct Write<L: Ledger> {
    execution: Option<std::sync::Arc<dyn crate::Execution>>,
    floor: Option<crate::Vendor>,
    guard: L::Guard,
    authority: std::sync::Arc<Authority<L::Accounts, L::Time>>,
    account: String,
    admission: account_authority::Attempt,
    timeout: Duration,
    frame: String,
    first: First,
    conn: Connection,
}

/// What a prompt was prepared with. Each later look compares with it.
struct First {
    worker: Option<u64>,
    options: Option<serde_json::Value>,
    found: wire::Found,
}

struct Writer<'a, L: Ledger> {
    link: &'a Link<L>,
    conn: Connection,
    finished: bool,
    execution: Option<std::sync::Arc<dyn crate::Execution>>,
    floor: Option<crate::Vendor>,
    started: bool,
    /// The last look got the link. Without it the first byte waits.
    looked: &'a AtomicBool,
    /// The socket took nothing at the last try.
    blocked: bool,
    request: &'a Request,
}

impl<L: Ledger> Stream for Writer<'_, L> {
    fn poll_write(&mut self, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        // The authority has just taken its last look. Never wait for a lock
        // here, particularly if a refusal is being recorded on another task.
        // Register under a separate lock before the holder can miss our wake.
        let Ok(mut waiter) = self.link.0.waiter.lock() else {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        };
        let mut i = match self.link.0.inner.try_lock() {
            Ok(i) => i,
            Err(std::sync::TryLockError::WouldBlock) => {
                *waiter = Some(cx.waker().clone());
                return Poll::Pending;
            }
            Err(_) => return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
        };
        let disconnected = self.conn != i.connection
            || i.pending.is_none()
            || i.phase != Phase::Online
            || i.silent((i.clock)());
        // A frame may arrive between the last look and this poll. Yield
        // without writing so the lease can refuse at the next last look.
        if !self.started && !disconnected && i.floor(self.floor).is_err() {
            i.changed = true;
        }
        let looked = self.looked.swap(false, Ordering::SeqCst);
        if !self.started && (disconnected || i.changed || i.moved || !looked) {
            drop(waiter);
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        if disconnected {
            return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
        }
        let result = if !self.started
            && let Some(router) = &self.execution
        {
            let session = i
                .pending
                .as_ref()
                .ok_or(io::ErrorKind::NotConnected)?
                .clone();
            let socket = i.socket.as_mut().ok_or(io::ErrorKind::NotConnected)?;
            let mut poll = Poll::Pending;
            if let Err(error) =
                router.first_byte(&session, self.request.action == Action::Start, &mut || {
                    poll = socket.poll_write(cx, bytes)
                })
            {
                if error != Error::Busy {
                    i.changed = true;
                }
                drop(waiter);
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            poll
        } else {
            i.socket
                .as_mut()
                .ok_or(io::ErrorKind::NotConnected)?
                .poll_write(cx, bytes)
        };
        self.blocked = result.is_pending();
        if self.blocked {
            // A disconnect must wake us even if the socket never wakes again.
            *waiter = Some(cx.waker().clone());
        }
        if let Poll::Ready(Ok(n)) = result
            && n > 0
        {
            self.started = true;
            if n == bytes.len() {
                let inner = &mut *i;
                inner.writes.sent(self.request, &inner.workers);
            }
            if n == bytes.len() && self.request.action == Action::Start {
                let a = &self.request.attempt;
                i.starting.insert(a.session.clone());
                i.starts.insert(
                    a.session.clone(),
                    super::SentStart {
                        attempt: a.attempt_id.clone(),
                        saw_worker: false,
                    },
                );
            }
        }
        result
    }
}

impl<L: Ledger> Drop for Writer<'_, L> {
    fn drop(&mut self) {
        if !self.finished {
            crate::black::note(format!("writer dropped, started {}", self.started));
            let _ = self.link.with(|i| {
                if i.connection != self.conn {
                    return Ok(());
                }
                let reported = i.retry_reports();
                i.close().and(reported)
            });
        }
    }
}

impl<L: Ledger> Link<L> {
    pub(crate) async fn deliver(&self, attempt: &Attempt, action: Action) -> Outcome {
        if !valid(attempt) {
            return unknown();
        }
        let req = Request {
            attempt: attempt.clone(),
            action,
        };
        let pending = self.with(|i| i.prepare(&req));
        let Write {
            execution,
            floor,
            guard,
            authority,
            account,
            admission,
            timeout,
            frame,
            first,
            conn,
        } = match pending {
            Ok(Ok(write)) => *write,
            Ok(Err(done)) => return done,
            Err(_) => return unknown(),
        };
        let looked = AtomicBool::new(false);
        let mut writer = Writer {
            execution,
            link: self,
            conn,
            finished: false,
            floor,
            started: false,
            looked: &looked,
            blocked: false,
            request: &req,
        };
        // A busy account keeps this one claim. Sleep outside the link
        // lock. Only admission is retried, never the send.
        let deadline = clock::Instant::now() + timeout;
        let sent = loop {
            match authority.admit(&account, &admission) {
                Err(why) if why.why == Reason::Leaving && clock::Instant::now() < deadline => {
                    clock::sleep(RETRY).await;
                }
                Err(why) => break Sent::NotWritten(why),
                Ok(lease) => {
                    // Timeout drops the send even when the stream never wakes.
                    let sent = clock::timeout(
                        timeout,
                        lease.send(&mut writer, frame.as_bytes(), || {
                            // It may ask the ledger, so it comes before the hold.
                            if !guard.valid() {
                                return None;
                            }
                            // Kept until the byte is out or refused.
                            let mut hold = None;
                            if self.0.inner.try_lock().is_ok_and(|mut i| {
                                looked.store(true, Ordering::SeqCst);
                                hold = i.look_again(&req, &frame, &first);
                                i.connection != conn
                                    || i.pending.is_none()
                                    || i.phase != Phase::Online
                                    || i.silent((i.clock)())
                                    || i.changed
                                    || i.floor(floor).is_err()
                            }) {
                                return None;
                            }
                            Some(hold)
                        }),
                    )
                    .await;
                    break match sent {
                        Ok(sent) => sent,
                        // The stream reports a frame as soon as one byte of it
                        // is out. Without one the worker never got this prompt.
                        Err(_) if !writer.started && matches!(req.action, Action::Prompt(_)) => {
                            Sent::NotWritten(Reason::Expired.into())
                        }
                        Err(_) => Sent::Unknown("write deadline".into()),
                    };
                }
            }
        };
        // A socket that took nothing until the deadline is as good as gone.
        let silent = writer.blocked && !writer.started;
        drop(guard);
        crate::black::note(format!(
            "sent {} {:?}",
            attempt.session,
            match &sent {
                Sent::Written => "written".to_owned(),
                Sent::NotWritten(why) => format!("not written {:?}", why.why),
                Sent::Unknown(why) => format!("unknown {why}"),
            }
        ));
        if self
            .with(|i| Ok(i.ledger.pending_report()?.is_some()))
            .unwrap_or(false)
        {
            clock::sleep(RETRY).await;
        }
        let result = self.with(|i| {
            if i.connection != conn || i.pending.is_none() {
                // A revoked connection can still have a definitive refusal
                // from the lease gate. Never flush its controls on a new line.
                if let Sent::NotWritten(why) = &sent {
                    return i.refused(attempt, why);
                }
                return Err(Error::Closed);
            }
            i.pending = None;
            i.retry_reports()?;
            let outcome = match sent {
                Sent::Written => Ok(unknown()),
                Sent::NotWritten(why) => {
                    let outcome = i.refused(attempt, &why)?;
                    if silent && why.why == Reason::Expired {
                        i.close()?;
                    }
                    Ok(outcome)
                }
                Sent::Unknown(_) => {
                    i.close()?;
                    Ok(unknown())
                }
            }?;
            i.flush()?;
            i.flush_execution()?;
            Ok(outcome)
        });
        writer.finished = result.is_ok();
        result.unwrap_or_else(|_| unknown())
    }
}

type MemoryAnswer = Box<dyn FnOnce() -> machine_wire::MemoryResponse + Send>;

pub(super) enum Control {
    Memory(String, MemoryAnswer),
    Protocol(String),
    Request(Request, String),
}

/// While one frame is being written. The write limit ends the wait, this
/// number bounds what a very busy Machine can add in that time.
const MAX_WAITING: usize = 65_536;

pub(super) fn not_written(proof: &str) -> Outcome {
    Outcome::NotWritten(actor_contract::NotWritten {
        tag: actor_contract::NotWrittenTag::NotWritten,
        proof: proof.into(),
    })
}

impl<L: Ledger> Inner<L> {
    pub(super) fn wait(&mut self, control: Control) -> Result<(), Error> {
        if self.controls.len() >= MAX_WAITING {
            self.close()?;
            return Err(Error::Limit);
        }
        self.controls.push_back(control);
        Ok(())
    }
    /// A frame of the worker came between the claim of a prompt, or of text for
    /// its turn, and the first byte. It refuses the text only if it would not be claimed and
    /// prepared as the same frame now. An attempt is admitted once, so a
    /// refusal hands the text back to a person. None runs after the write limit.
    fn look_again(&mut self, req: &Request, frame: &str, first: &First) -> Option<Hold> {
        let moved = std::mem::take(&mut self.moved);
        // An End or a pause can be accepted without any frame of the worker,
        // so a prompt asks at each look: one read of a few rows by their key.
        if !matches!(req.action, Action::Prompt(_) | Action::Steer { .. }) {
            self.changed |= moved;
            return None;
        }
        let hold = self.same(req, frame, first).unwrap_or(None);
        self.changed |= hold.is_none();
        hold
    }
    fn same(&self, req: &Request, frame: &str, first: &First) -> Result<Option<Hold>, Error> {
        let session = &req.attempt.session;
        let Some((v, hold)) = self.ledger.unsent(req)? else {
            return Ok(None);
        };
        let worker = self.workers.get(session);
        let same = self.pending.as_ref() == Some(session)
            && v.binding.epoch == req.attempt.epoch
            && !v.held
            && !v.worker_fault
            && !v.unreachable
            && v.ready == first.worker
            && worker.and_then(|w| w.config_options.as_ref()) == first.options.as_ref()
            && wire::command(&self.ledger, req, &v, worker, &first.found).as_deref() == Ok(frame);
        Ok(same.then_some(hold))
    }
    fn refused(&mut self, a: &Attempt, why: &account_authority::Refusal) -> Result<Outcome, Error> {
        let outcome = not_written(&a.attempt_id);
        self.ledger.settle(
            a,
            &outcome,
            &serde_json::to_string(why).map_err(|_| Error::Account)?,
            None,
        )?;
        Ok(outcome)
    }
    fn flush(&mut self) -> Result<(), Error> {
        while let Some(control) = self.controls.pop_front() {
            match control {
                Control::Memory(id, answer) => self.answer_memory(id, answer())?,
                Control::Protocol(frame) => self.write(&frame)?,
                Control::Request(req, expected) => {
                    // Revalidate the exact target after waiting, including turn and epoch.
                    if let Some(v) = self.ledger.view(&req.attempt.session)?
                        && wire::command(
                            &self.ledger,
                            &req,
                            &v,
                            self.workers.get(&req.attempt.session),
                            &wire::Found::default(),
                        )
                        .as_ref()
                            == Ok(&expected)
                    {
                        self.control(&req)?;
                    }
                }
            }
        }
        Ok(())
    }
    pub(crate) fn control(&mut self, req: &Request) -> Result<Outcome, Error> {
        if matches!(
            req.action,
            Action::Prompt(_)
                | Action::Start
                | Action::Steer { .. }
                | Action::Wrap { .. }
                | Action::Aside { .. }
        ) {
            return Err(Error::Protocol);
        }
        match self.prepare(req)? {
            Err(done) => Ok(done),
            Ok(_) => Err(Error::Protocol),
        }
    }

    fn prepare(&mut self, req: &Request) -> Result<Result<Box<Write<L>>, Outcome>, Error> {
        let id = &req.attempt.attempt_id;
        if let Some(r) = self.ledger.receipt(id)? {
            return Ok(Err(if &r.request == req {
                r.outcome
            } else {
                unknown()
            }));
        }
        let session = &req.attempt.session;
        if id.starts_with("ensure:") {
            return Err(Error::Conflict);
        }
        let Some(mut stream) = self.ledger.view(session)? else {
            return Ok(Err(not_written("waiting-binding")));
        };
        // A late worker takes no prompt, but a person may end it.
        let held = stream.held && !(req.action == Action::Hibernate && self.was_late(&stream)?);
        if stream.binding.epoch != req.attempt.epoch || held || stream.worker_fault {
            return Ok(Err(not_written("waiting-binding")));
        }
        if stream.unreachable && req.action != Action::Hibernate {
            return Ok(Err(not_written("waiting-worker")));
        }
        let execution = if matches!(req.action, Action::Cancel | Action::Hibernate) {
            None
        } else {
            let route = self.ledger.session_execution(&stream.binding)?;
            if route.is_some() != stream.binding.launch.split_binding().is_some()
                || route
                    .as_ref()
                    .is_some_and(|r| !r.allowed(session, req.action == Action::Start))
            {
                return Ok(Err(not_written("waiting-execution")));
            }
            route
        };
        let account = stream.binding.account.clone();
        let kind = match req.action {
            Action::Start => Some(Kind::Start),
            Action::Prompt(_) => Some(Kind::Turn),
            Action::Steer { .. } | Action::Wrap { .. } => Some(Kind::More),
            Action::Aside { .. } => Some(Kind::Aside),
            _ => None,
        };
        if self.phase != Phase::Online {
            return Ok(Err(not_written("waiting-offline")));
        }
        if kind == Some(Kind::Start) {
            // A successful Ensure write occupies a slot before its first snapshot.
            // A snapshot and the corresponding start represent the same worker.
            let full = self.workers.len() + self.starting.len() >= super::MAX_WORKERS;
            if stream.worker_limit != full {
                let mut next = stream.clone();
                next.worker_limit = full;
                self.ledger.bind(&next, Some(&stream), None)?;
                stream = next;
            }
            if full {
                return Ok(Err(not_written("waiting-worker-limit")));
            }
        }
        if matches!(kind, Some(Kind::Turn | Kind::More | Kind::Aside)) && stream.ready.is_none() {
            return Ok(Err(not_written("waiting-worker")));
        }
        // Initial preferences exist only on the outbound Ensure. The broker
        // strips them from the retained launch used for identity checks. So
        // does a thread to copy, until the session has a thread of its own.
        let mut start;
        let wire_view = if kind == Some(Kind::Start) {
            start = stream.clone();
            let launch = &mut start.binding.launch;
            launch.initial_config_preferences = self.ledger.initial_options(session)?;
            if launch.agent_session_id.is_none() {
                launch.native_fork = self.ledger.native_fork(session)?.map(Box::new);
            }
            &start
        } else {
            &stream
        };
        let worker = self.workers.get(session);
        let mut found = wire::Found::default();
        if kind == Some(Kind::Turn) {
            found.trace = self.ledger.prompt_trace(&stream.binding, id);
        }
        if let Some(worker) = worker {
            found.reviewed = Some(wire::reviewed(&self.ledger, session, &worker.worker_epoch));
        }
        let Ok(frame) = wire::command(&self.ledger, req, wire_view, worker, &found) else {
            return Ok(Err(not_written("waiting-worker")));
        };
        if self.pending.is_some() {
            if kind.is_some() {
                return Ok(Err(not_written("waiting-write")));
            }
            self.wait(Control::Request(req.clone(), frame))?;
            return Ok(Err(unknown()));
        }
        let mut grant = None;
        if let Some(kind) = kind {
            let Ok(info) = self.ledger.admission(req) else {
                return Ok(Err(not_written("waiting-admission")));
            };
            if info.place.machine != self.machine
                || info.account != account
                || info.provider != stream.binding.launch.provider
                || info.provider_account_id != stream.binding.launch.provider_account_id
                || info.write_ms == 0
                || stream
                    .binding
                    .launch
                    .provider_auth_generation
                    .is_some_and(|g| !info.accepts(g))
            {
                return Ok(Err(not_written("waiting-admission")));
            }
            let attempt = account_authority::Attempt {
                id: id.clone(),
                session: session.clone(),
                number: req.attempt.number,
                kind,
                worker: stream.ready,
                by: info.by,
                place: info.place,
                login: info.login,
                groups: info.groups,
            };
            if self.ledger.preflight(&account, &attempt).is_err() {
                return Ok(Err(not_written("waiting-admission")));
            }
            grant = Some((attempt, info.write_ms));
        }
        let floor = if kind.is_some() {
            self.required(&stream.binding.launch)?
        } else {
            None
        };
        if matches!(&req.action, Action::Wrap { .. }) && floor != Some(crate::Vendor::Google) {
            return Err(Error::Untrusted);
        }
        if self.floor(floor).is_err() {
            return Ok(Err(not_written("waiting-floor")));
        }
        if req.action == Action::Start {
            self.install_calls(&stream)?;
        }
        if kind == Some(Kind::Turn) {
            match self.ledger.before_prompt(req, &stream) {
                Ok(None) => {}
                Ok(Some((guard, command))) => {
                    if matches!(&command, machine_wire::CoreCommand::SetConfigOption {session_id,..} if session_id == session)
                        && guard.valid()
                    {
                        self.send(wire::runtime(machine_wire::Frame::CoreCommand { command }))?;
                    }
                    return Ok(Err(not_written("waiting-options")));
                }
                Err(_) => return Ok(Err(not_written("waiting-options"))),
            }
        }
        let guard = match self.ledger.claim(req, &stream) {
            Ok(guard) => guard,
            Err(Error::Busy) => return Ok(Err(not_written("waiting-attempt"))),
            Err(Error::Untrusted) => return Ok(Err(not_written("invalid-request"))),
            Err(Error::Unclaimed) => return Ok(Err(not_written("waiting-storage"))),
            Err(Error::ClaimedUnsent) => {
                let outcome = not_written(id);
                self.ledger.settle(
                    &req.attempt,
                    &outcome,
                    "claim committed without a send guard",
                    None,
                )?;
                return Ok(Err(outcome));
            }
            Err(Error::Storage) => {
                self.close()?;
                return Err(Error::Storage);
            }
            Err(e) => return Err(e),
        };
        let Some((attempt, write_ms)) = grant else {
            if guard.valid() {
                self.write(&frame)?;
            } else {
                let outcome = not_written(id);
                self.ledger
                    .settle(&req.attempt, &outcome, "control refused before write", None)?;
                return Ok(Err(outcome));
            }
            return Ok(Err(unknown()));
        };
        let worker = self.workers.get(session);
        found.ended = worker.map(|w| w.pending_permissions.clone());
        let first = First {
            worker: attempt.worker,
            options: worker.and_then(|w| w.config_options.clone()),
            found,
        };
        self.pending = Some(session.clone());
        self.changed = false;
        self.moved = false;
        Ok(Ok(Box::new(Write {
            execution,
            floor,
            guard,
            authority: self.ledger.authority(),
            account,
            admission: attempt,
            timeout: Duration::from_millis(write_ms),
            frame,
            first,
            conn: self.connection,
        })))
    }
}
impl<L: Ledger> Link<L> {
    /// Send only native login controls on the exact proven line.
    /// Never queue a begin behind a partially written attempt.
    pub fn login(
        &self,
        conn: Connection,
        command: machine_wire::MachineCommand,
    ) -> Result<(), Error> {
        if matches!(
            command,
            machine_wire::MachineCommand::CollectNativeUsage { .. }
                | machine_wire::MachineCommand::CollectPortableUsage { .. }
                | machine_wire::MachineCommand::ConsumePortableReset { .. }
        ) {
            return Err(Error::Protocol);
        }
        self.login_when(conn, command, None, |i, command| {
            i.send(machine_wire::MachineFrame::Command { command })
        })
    }

    /// An authorization code has no provider on the wire. Carry its account
    /// to the last write so the same Machine floor covers both steps.
    pub fn subscription_login(
        &self,
        conn: Connection,
        account: &machine_wire::ProviderAccountId,
        command: machine_wire::MachineCommand,
    ) -> Result<(), Error> {
        use machine_wire::MachineCommand::*;
        if !cfg!(feature = "claude-open")
            || account.is_default()
            || !match &command {
                BeginNativeLogin {
                    provider,
                    account_id,
                    spec,
                    ..
                } => {
                    provider == "claude-code"
                        && account == account_id
                        && spec.method == "claude-subscription"
                        && spec.generation > 0
                }
                NativeLogout { logout, .. } => {
                    logout.provider_id == "claude-code" && &logout.account_id == account
                }
                SubmitLoginCode { .. } => true,
                _ => false,
            }
        {
            return Err(Error::Protocol);
        }
        self.login_when(conn, command, Some(account), |i, command| {
            i.send(machine_wire::MachineFrame::Command { command })
        })
    }

    /// The question for the limits of a Google account: one attempt, never
    /// queued. `gate` is the last look, it runs when everything else is right.
    /// It calls `send` at most once and returns its result, or none to refuse.
    /// A failed line is closed only after `gate` let go of whatever it held.
    pub fn read_limits(
        &self,
        conn: Connection,
        request_id: String,
        profile: Box<machine_wire::NativeProfileReceipt>,
        gate: impl FnOnce(&mut dyn FnMut() -> Result<bool, Error>) -> Option<Result<bool, Error>>,
    ) -> Result<(), Error> {
        let command = machine_wire::MachineCommand::CollectNativeUsage {
            request_id,
            profile,
        };
        self.usage(conn, command, gate)
    }

    pub fn read_shared_limits(
        &self,
        conn: Connection,
        request_id: String,
        request: Box<machine_wire::PortableUsageRequest>,
        gate: impl FnOnce(&mut dyn FnMut() -> Result<bool, Error>) -> Option<Result<bool, Error>>,
    ) -> Result<(), Error> {
        self.usage(
            conn,
            machine_wire::MachineCommand::CollectPortableUsage {
                request_id,
                request,
            },
            gate,
        )
    }

    /// One reset that a person confirmed, on this line at once or never.
    pub fn spend_reset(
        &self,
        conn: Connection,
        request_id: String,
        request: Box<machine_wire::PortableResetRequest>,
        gate: impl FnOnce(&mut dyn FnMut() -> Result<bool, Error>) -> Option<Result<bool, Error>>,
    ) -> Result<(), Error> {
        self.usage(
            conn,
            machine_wire::MachineCommand::ConsumePortableReset {
                request_id,
                request,
            },
            gate,
        )
    }

    fn usage(
        &self,
        conn: Connection,
        command: machine_wire::MachineCommand,
        gate: impl FnOnce(&mut dyn FnMut() -> Result<bool, Error>) -> Option<Result<bool, Error>>,
    ) -> Result<(), Error> {
        self.login_when(conn, command, None, |i, command| {
            let text = wire::encode(&machine_wire::MachineFrame::Command { command })?;
            let socket = i.socket.as_mut().ok_or(Error::Closed)?;
            match gate(&mut || socket.attempt(&text)) {
                None => Err(Error::Conflict),
                Some(Ok(true)) => Ok(()),
                Some(Ok(false)) => Err(Error::Busy),
                Some(Err(error)) => {
                    i.close()?;
                    Err(error)
                }
            }
        })
    }

    fn login_when(
        &self,
        conn: Connection,
        command: machine_wire::MachineCommand,
        subscription: Option<&machine_wire::ProviderAccountId>,
        send: impl FnOnce(&mut Inner<L>, machine_wire::MachineCommand) -> Result<(), Error>,
    ) -> Result<(), Error> {
        use machine_wire::MachineCommand::*;
        // Set when the credential would leave its Machine. Only an account the
        // host configured with one sign-in for all its Machines may do that.
        let mut vault = None;
        let mut wipe = false;
        let allowed = match &command {
            NativeLogout { logout, .. } => {
                (subscription.is_some() || logout.provider_id == "codex")
                    && !logout.account_id.is_default()
                    && logout.generation > 0
            }
            BeginNativeLogin {
                provider,
                account_id,
                spec,
                ..
            } => {
                !account_id.is_default()
                    && spec.generation > 0
                    && (subscription.is_some()
                        || matches!(
                            (provider.as_str(), spec.method.as_str()),
                            ("codex", "chatgpt-subscription")
                                | ("antigravity", "google-subscription")
                        ))
            }
            QueryNativeProfile {
                provider,
                account_id,
                generation,
                ..
            } => {
                // Reading an existing profile starts no login.
                (matches!(provider.as_str(), "codex" | "antigravity")
                    || cfg!(feature = "claude-open") && provider == "claude-code")
                    && !account_id.is_default()
                    && *generation > 0
            }
            CollectPortableUsage { request, .. } => {
                vault = Some((request.plugin_id.clone(), request.account_id.clone()));
                matches!(request.plugin_id.as_str(), "codex" | "antigravity")
                    && !request.account_id.is_default()
                    && request.auth_generation > 0
                    && request.payload["token_refresh"] == false
            }
            ConsumePortableReset { request, .. } => {
                vault = Some((request.plugin_id.clone(), request.account_id.clone()));
                request.plugin_id == "codex"
                    && !request.account_id.is_default()
                    && request.auth_generation > 0
                    && !request.reset.expected_credit_id.is_empty()
            }
            CollectNativeUsage { profile, .. } => {
                profile.provider_id == "antigravity"
                    && profile.method == "google-subscription"
                    && !profile.account_id.is_default()
                    && profile.generation > 0
            }
            BeginLogin {
                provider,
                account_id,
                auth_method,
                ..
            } => {
                if matches!(provider.as_str(), "codex" | "antigravity") {
                    vault = Some((provider.clone(), account_id.clone()));
                }
                matches!(
                    (provider.as_str(), auth_method.as_deref()),
                    ("antigravity", Some("google-subscription"))
                        | ("grok", Some("xai-subscription"))
                        | ("codex", Some("chatgpt-subscription"))
                ) && !account_id.is_default()
            }
            FinalizeProviderAuthCandidate {
                provider_id,
                account_id,
                auth_method,
                ..
            } => {
                if matches!(provider_id.as_str(), "codex" | "antigravity") {
                    vault = Some((provider_id.clone(), account_id.clone()));
                }
                matches!(
                    (provider_id.as_str(), auth_method.as_str()),
                    ("antigravity", "google-subscription")
                        | ("grok", "xai-subscription")
                        | ("codex", "chatgpt-subscription")
                ) && !account_id.is_default()
            }
            ApplyProviderAuth { envelope, .. } => {
                if matches!(envelope.provider_id.as_str(), "codex" | "antigravity")
                    || (matches!(
                        envelope.provider_id.as_str(),
                        "grok"
                            | "matrix-pi-openai"
                            | "codex-deepseek"
                            | "deepseek-harness"
                            | "matrix-pi-deepseek"
                            | "claude-deepseek"
                    ) && envelope.action != machine_wire::ProviderAuthAction::Apply)
                {
                    vault = Some((envelope.provider_id.clone(), envelope.account_id.clone()));
                    wipe = envelope.action == machine_wire::ProviderAuthAction::Wipe;
                }
                matches!(
                    envelope.provider_id.as_str(),
                    "codex-deepseek"
                        | "deepseek-harness"
                        | "matrix-pi-deepseek"
                        | "claude-deepseek"
                        | "grok"
                        | "matrix-pi-openai"
                        | "codex"
                        | "antigravity"
                ) && !envelope.account_id.is_default()
                    && envelope.auth_generation > 0
                    && (vault.is_some()
                        || envelope.action == machine_wire::ProviderAuthAction::Apply)
            }
            SubmitLoginCode { code, .. } => {
                code.len() <= 4096 && !code.trim().is_empty() && !code.contains(['\r', '\n', '\0'])
            }
            CancelLoginRequest { .. } => true,
            _ => false,
        };
        self.with(|i| {
            if subscription.is_some_and(|id| !i.ledger.independent_subscription(id)) {
                return Err(Error::Untrusted);
            }
            let vendor = match &command {
                NativeLogout { logout, .. } => super::vendor(&logout.provider_id),
                BeginNativeLogin { provider, .. } | QueryNativeProfile { provider, .. } => {
                    super::vendor(provider)
                }
                CollectPortableUsage { request, .. } => super::vendor(&request.plugin_id),
                ConsumePortableReset { request, .. } => super::vendor(&request.plugin_id),
                CollectNativeUsage { profile, .. } => super::vendor(&profile.provider_id),
                BeginLogin { provider, .. } if provider == "antigravity" => {
                    Some(crate::Vendor::Google)
                }
                ApplyProviderAuth { envelope, .. }
                    if envelope.provider_id == "antigravity"
                        && envelope.action == machine_wire::ProviderAuthAction::Apply =>
                {
                    Some(crate::Vendor::Google)
                }
                SubmitLoginCode { .. } if subscription.is_some() => Some(crate::Vendor::Anthropic),
                SubmitLoginCode { .. } => Some(crate::Vendor::Google),
                _ => None,
            };
            if i.floor(vendor).is_err() {
                return Err(Error::Untrusted);
            }
            if !allowed
                || vault.is_some_and(|(provider, account)| {
                    !(i.ledger.one_sign_in(&provider, &account)
                        || wipe && i.ledger.vaulted(&provider, &account))
                })
            {
                return Err(Error::Protocol);
            }
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            send(i, command)
        })
    }
}

impl<L: Ledger> Link<L> {
    /// Session preparation is idempotent at the Machine for a given root
    /// and session. Do not expose a generic adapter or interrupt a write.
    pub fn prepare_workspace(
        &self,
        conn: Connection,
        request_id: String,
        session: &str,
        root: &str,
        base: Option<&str>,
        operation: &str,
    ) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            i.send(machine_wire::MachineFrame::Command {
                command: machine_wire::MachineCommand::AdapterRequest {
                    request_id,
                    adapter: machine_wire::WorkspaceAdapter::Workspace,
                    payload: machine_wire::AdapterPayload::Workspace(
                        machine_wire::WorkspaceRequest {
                            operation: Some(operation.into()),
                            root: root.into(),
                            session_id: session.into(),
                            base_session_id: base.map(str::to_owned),
                        },
                    ),
                },
            })
        })
    }
}

impl<L: Ledger> Link<L> {
    /// Only for a session that was deleted for good. The Machine keeps that
    /// decision, so this must never name a session that still exists.
    pub fn forget_session(
        &self,
        conn: Connection,
        command_id: String,
        session: &str,
    ) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            if i.ledger.view(session)?.is_some() {
                return Err(Error::Conflict);
            }
            i.send(machine_wire::MachineFrame::Runtime {
                frame: machine_wire::Frame::CoreCommand {
                    command: machine_wire::CoreCommand::StopSession {
                        session_id: session.into(),
                        command_id,
                    },
                },
            })
        })
    }

    /// The answer comes back to the caller of `receive` as it is.
    pub fn retire_checkout(
        &self,
        conn: Connection,
        request_id: String,
        request: machine_wire::RetireCheckout,
    ) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            if !request_id.starts_with(crate::CLEANUP_PREFIX)
                || i.ledger.view(&request.retire)?.is_some()
            {
                return Err(Error::Conflict);
            }
            i.send(machine_wire::MachineFrame::Command {
                command: machine_wire::MachineCommand::AdapterRequest {
                    request_id,
                    adapter: machine_wire::WorkspaceAdapter::Workspace,
                    payload: machine_wire::AdapterPayload::Retire(request),
                },
            })
        })
    }

    pub fn clean_checkout(
        &self,
        conn: Connection,
        request_id: String,
        service_id: String,
        operation: machine_wire::execution::Cleanup,
    ) -> Result<(), Error> {
        use machine_wire::execution as ex;
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            if !request_id.starts_with(crate::CLEANUP_PREFIX) {
                return Err(Error::Protocol);
            }
            let packet = ex::Frame::Command {
                command: ex::Control::Execution {
                    request_id,
                    request: Box::new(ex::Request {
                        service_id,
                        machine_id: i.machine.clone(),
                        action: ex::Action::WorktreeCleanup { operation },
                    }),
                },
            };
            i.write(&packet.encode().map_err(|_| Error::Protocol)?)
        })
    }
}

impl<L: Ledger> Link<L> {
    /// Reads only. A write in progress goes first, the caller asks again.
    pub fn extension_step(
        &self,
        conn: Connection,
        command: machine_wire::MachineCommand,
    ) -> Result<(), Error> {
        use machine_wire::MachineCommand as Cmd;
        match &command {
            Cmd::ObservePluginInstallation { .. }
            | Cmd::QueryPluginInstallStep { .. }
            | Cmd::QueryPluginUninstallStep { .. }
            | Cmd::UninstallPluginStep { .. } => {}
            Cmd::InstallPluginStep { step, plugin, .. }
                if step.plugin_kind.managed() && plugin.release.plugin_kind == step.plugin_kind => {
            }
            _ => return Err(Error::Protocol),
        }
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            i.send(machine_wire::MachineFrame::Command { command })
        })
    }

    /// A browser command is never kept or repeated. A write in progress goes
    /// first, the caller asks again.
    pub fn browser(
        &self,
        conn: Connection,
        request_id: String,
        browser: machine_wire::browser::Command,
    ) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            i.send(machine_wire::MachineFrame::Command {
                command: machine_wire::MachineCommand::Browser {
                    request_id,
                    browser,
                },
            })
        })
    }

    pub fn search_files(
        &self,
        conn: Connection,
        request_id: String,
        payload: machine_wire::AdapterPayload,
    ) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            let mut frame = machine_wire::MachineFrame::Command {
                command: machine_wire::MachineCommand::AdapterRequest {
                    request_id,
                    adapter: if matches!(
                        &payload,
                        machine_wire::AdapterPayload::View(machine_wire::CheckoutView::Extension(
                            _
                        ))
                    ) {
                        machine_wire::WorkspaceAdapter::Extension
                    } else {
                        machine_wire::WorkspaceAdapter::Code
                    },
                    payload,
                },
            };
            // A stored event can fit on the way in but not inside the extra
            // reply envelope. Substitute only before any write is attempted.
            match wire::encode(&frame) {
                Ok(text) => i.write(&text),
                Err(error) => {
                    use machine_wire::{AdapterPayload, MachineCommand, MachineFrame, ProgramRequest, ProgramStep};
                    let MachineFrame::Command {
                        command: MachineCommand::AdapterRequest {
                            payload: AdapterPayload::Program(ProgramRequest::Program {
                                step: ProgramStep::Reply { reply, .. }, ..
                            }), ..
                        },
                    } = &mut frame else { return Err(error) };
                    *reply = serde_json::json!({"error":{
                        "code":"reply_too_large",
                        "message":"This reply is too large or deeply nested. Use describe:true, a deeper path or a smaller limit."
                    }});
                    i.send(frame)
                }
            }
        })
    }

    pub fn attest_workspace(
        &self,
        conn: Connection,
        request_id: String,
        pending: machine_wire::execution::ColocatedPendingV1,
        expected_cwd: String,
    ) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            if pending.machine_id != i.machine || !pending.valid() {
                return Err(Error::Untrusted);
            }
            i.send(machine_wire::MachineFrame::Command {
                command: machine_wire::MachineCommand::AttestExistingColocated {
                    request_id,
                    pending: Box::new(pending),
                    expected_cwd,
                    allow_in_place: false,
                },
            })
        })
    }
}

impl<L: Ledger> Link<L> {
    /// Resolve the answer only at the head of the queue so the service can
    /// recheck the worker grant after a partial write. Closing drops controls.
    /// The resolver runs under the connection lock and must not call the link.
    pub fn memory_reply(
        &self,
        conn: Connection,
        id: String,
        answer: impl FnOnce() -> machine_wire::MemoryResponse + Send + 'static,
    ) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online {
                return Err(Error::Closed);
            }
            if i.pending.is_some() {
                // Keep space for protocol traffic. At most one relay window
                // of full answers may wait. Overflow gets a small 503.
                if i.controls.len() >= MAX_WAITING - 1 {
                    return Err(Error::Limit);
                }
                if i.controls
                    .iter()
                    .filter(|c| matches!(c, Control::Memory(..)))
                    .nth(31)
                    .is_some()
                {
                    return i.answer_memory(id, machine_wire::MemoryResponse::unavailable());
                }
                return i.wait(Control::Memory(id, Box::new(answer)));
            }
            i.answer_memory(id, answer())
        })
    }

    /// Requests start immediately or report unavailability. Use memory_reply
    /// for answers that require a fresh authorization check at delivery.
    pub fn memory(
        &self,
        conn: Connection,
        command: machine_wire::MachineCommand,
    ) -> Result<(), Error> {
        use machine_wire::MachineCommand::*;
        match command {
            MemoryRelay { ref request, .. } if request.valid() => {}
            MemoryRelayReply {
                request_id,
                response,
            } if response.body.len() <= 1048576 => {
                return self.memory_reply(conn, request_id, move || response);
            }
            _ => return Err(Error::Protocol),
        }
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            i.send(machine_wire::MachineFrame::Command { command })
        })
    }
}

impl<L: Ledger> Inner<L> {
    fn answer_memory(
        &mut self,
        request_id: String,
        response: machine_wire::MemoryResponse,
    ) -> Result<(), Error> {
        let response = if response.body.len() <= 1048576 {
            response
        } else {
            machine_wire::MemoryResponse::unavailable()
        };
        self.send(machine_wire::MachineFrame::Command {
            command: machine_wire::MachineCommand::MemoryRelayReply {
                request_id,
                response,
            },
        })
    }
}
