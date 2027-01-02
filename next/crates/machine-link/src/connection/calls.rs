//! Private, line-local gateways. No request or reply enters the journal.
use super::*;
use machine_wire::{Grant, MachineCommand, MachineEvent, WorkerState, execution as ex};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::{Instant, timeout_at};

struct Job {
    paused: Option<Arc<AtomicBool>>,
    line: Connection,
    id: String,
    grant: Grant,
    action: Value,
    pending: Option<watch::Receiver<Option<bool>>>,
    deadline: Instant,
}
struct Installed {
    grant: Grant,
    epoch: u64,
    confirmed: watch::Sender<Option<bool>>,
}
struct Running {
    paused: Option<Arc<AtomicBool>>,
    write: bool,
    parent: String,
    /// A read program. It may last a minute and must not take the place of
    /// the other calls; the service has its own old admission for programs.
    program: Option<Grant>,
    task: AbortHandle,
}
impl Running {
    fn drain(&self) -> bool {
        self.write
            || self
                .paused
                .as_ref()
                .is_none_or(|p| !p.load(Ordering::Acquire))
    }
}

/// As many programs as that admission lets run and wait.
const PROGRAMS: usize = 12;
/// As many copies for managed children at once, apart from the pictures.
const READS: usize = 16;
const READ: &str = "img-read-";
/// Image preparations the Machine has not answered. It works on requests side
/// by side, so a removal sent meanwhile could find nothing and leave behind
/// what the preparation creates. A lost line keeps them, as the Machine goes on.
#[derive(Default)]
struct Preparing(BTreeMap<String, (String, Instant)>);
impl Preparing {
    /// After this an answer is not expected any more.
    const LIMIT: Duration = Duration::from_secs(120);
    fn begin(&mut self, id: &str, child: &str) {
        self.0.insert(id.into(), (child.into(), Instant::now()));
    }
    fn answered(&mut self, id: &str) {
        self.0.remove(id);
    }
    fn holds(&mut self, child: &str) -> bool {
        self.0.retain(|_, (_, since)| since.elapsed() < Self::LIMIT);
        self.0.values().any(|(held, _)| held == child)
    }
}
#[derive(Default)]
pub(super) struct Calls {
    preparing: Preparing,
    images: BTreeMap<String, tokio::sync::oneshot::Sender<ex::Response>>,
    service: String,
    spawn: Option<Box<dyn Fn(Job) -> AbortHandle + Send>>,
    grants: BTreeMap<String, Installed>,
    running: BTreeMap<String, Running>,
}
impl Calls {
    pub(super) fn reset(&mut self) {
        self.grants.clear();
        self.images.clear();
        for (_, running) in std::mem::take(&mut self.running) {
            running.task.abort();
        }
    }
    pub(super) fn remove(&mut self, id: &str) {
        self.grants.remove(id);
    }
}
pub(super) fn refused(code: &str) -> Value {
    json!({"schema":1,"state":"error","error":{"code":code,"admission":"not_submitted","message":r#"When the session is connected, check matrix_read({help:"actions"}) for permitted operations."#}})
}
impl<L: Ledger + 'static> Link<L> {
    /// The release fence waits for writes. Shutdown skips only the pause itself.
    pub fn gateway_writing(&self) -> bool {
        self.0
            .inner
            .try_lock()
            .map_or(true, |i| i.calls.running.values().any(|job| job.write))
    }

    /// Shutdown only. Removal and enqueue of the reply hold the same lock.
    /// Never block the socket task behind a ledger operation.
    pub fn gateway_pending(&self) -> bool {
        self.0.inner.try_lock().map_or(true, |i| {
            i.calls.running.values().any(Running::drain)
                || !i.controls.is_empty()
                || i.socket.as_ref().is_some_and(|c| c.queued())
        })
    }

    /// Register before the first connection. The handler must check service policy
    /// again at admission. Losing the line never initiates another invocation.
    pub fn enable_calls<F, Fut>(&self, service: String, invoke: F) -> Result<(), Error>
    where
        F: Fn(crate::Session, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Value> + Send + 'static,
    {
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| Error::Closed)?;
        let weak = Arc::downgrade(&self.0);
        let invoke = Arc::new(invoke);
        self.with(|i| {
            if i.phase != Phase::Closed || i.calls.spawn.is_some() || service.is_empty() {
                return Err(Error::Protocol);
            }
            i.calls.service = service;
            i.calls.spawn = Some(Box::new(move |job| {
                runtime
                    .spawn(answer(weak.clone(), invoke.clone(), job))
                    .abort_handle()
            }));
            Ok(())
        })
    }
    /// Whether this exact launch may still use its gateway. A program asks
    /// again before every operation.
    pub fn calls_open(&self, session: &crate::Session) -> bool {
        self.with(|i| {
            let grant = i.calls.grants.get(&session.launch.session_id);
            let grant = grant.map(|g| g.grant.clone());
            Ok(grant.is_some_and(|g| {
                i.caller(i.connection, &g)
                    .is_some_and(|now| now.epoch == session.epoch)
            }))
        })
        .unwrap_or(false)
    }
}

/// The old budgets: a program its own time, 5 seconds to start and 5 to end.
fn patience(action: &Value) -> Duration {
    match action["kind"].as_str() {
        Some("wait") => Duration::from_secs(60),
        Some("agent_read") => {
            let time = action["timeout_ms"].as_u64().unwrap_or(20_000).min(60_000);
            Duration::from_millis(time + 10_000)
        }
        _ => {
            // A message between sessions may wait inline for a bounded result.
            let extra = action["peer_wait_ms"].as_u64().unwrap_or(0).min(60_000);
            Duration::from_millis(8_000 + extra)
        }
    }
}

// Spend the original poll budget once, reserving time for the reply.
// Invalid values must reach the normal validator unchanged.
fn shorten_wait(action: &mut Value, end: Instant) {
    let left = end.saturating_duration_since(Instant::now() + Duration::from_secs(1));
    let limit = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
    let args = match action["kind"].as_str() {
        Some("agent_invoke")
            if action["action"] == "calls.wait"
                && limit < 7000
                && action.get("arguments").is_some() =>
        {
            &mut action["arguments"]
        }
        Some("wait") if action.get("timeout_ms").is_some() => action,
        _ => return,
    };
    if let Some(args) = args.as_object_mut()
        && let Some(ms @ 0..=60000) = args.get("timeout_ms").map_or(Some(30000), Value::as_u64)
    {
        args.insert("timeout_ms".into(), json!(ms.min(limit)));
    }
}

async fn answer<L: Ledger, F, Fut>(weak: std::sync::Weak<Shared<L>>, invoke: Arc<F>, job: Job)
where
    F: Fn(crate::Session, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    // Never hold the line lock while the same socket must receive the ACK.
    // A grant replacement drops the sender. Even after a positive ACK,
    // caller() must still verify the connection, epoch, worker and policy.
    let mut action = job.action;
    if let Some(mut pending) = job.pending {
        let _ = timeout_at(job.deadline, pending.changed()).await;
        shorten_wait(&mut action, job.deadline);
    }
    let Some(shared) = weak.upgrade() else { return };
    let Ok(session) = shared.with(|i| Ok(i.caller(job.line, &job.grant))) else {
        return;
    };
    drop(shared);
    let reply = if let Some(s) = session.filter(|_| Instant::now() < job.deadline) {
        let answer = invoke(s, action);
        timeout_at(job.deadline,async move {
            match job.paused {
                Some(flag)=>crate::WAIT_PAUSED.scope(flag, answer).await,
                None=>answer.await,
            }
        })
            .await
            .unwrap_or_else(|_| {
                json!({"schema":1,"state":"error","error":{"code":"outcome_unknown","admission":"unknown","message":r#"Check matrix_receipt with the original operation and domain calls. Never retry under a new ID. See matrix_read({help:"actions"})."#}})
            })
    } else {
        refused("gateway_unavailable")
    };
    if let Some(shared) = weak.upgrade() {
        let _ = shared.with(|i| {
            if i.connection != job.line || i.calls.running.remove(&job.id).is_none() {
                return Ok(());
            }
            i.call_reply(job.id, reply)
        });
    }
}

impl<L: Ledger> Inner<L> {
    fn eligible(&self, v: &crate::View) -> bool {
        let b = &v.binding;
        let id = &b.launch.session_id;
        self.phase == Phase::Online
            && id.starts_with("n-")
            && id.len() > 2
            && id.len() <= 128
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            && b.launch.split_binding().is_none()
            && !matches!(
                b.launch.execution_binding.as_deref(),
                Some(ex::LaunchBinding::Image(_))
            )
            && !v.exited
            && !v.held
            && !v.crashed
            && !v.uncertain_effect
            && !v.worker_fault
            && !v.unreachable
            && matches!(
                self.required(&b.launch),
                Ok(None | Some(crate::Vendor::Google))
            )
            && self.ledger.calls_allowed(b)
    }
    pub(super) fn install_calls(&mut self, v: &crate::View) -> Result<(), Error> {
        if self.calls.spawn.is_none() || !self.eligible(v) {
            return Ok(());
        }
        let id = &v.binding.launch.session_id;
        if self
            .calls
            .grants
            .get(id)
            .is_some_and(|g| g.epoch == v.binding.epoch)
        {
            return Ok(());
        }
        self.calls.remove(id);
        if self.calls.grants.len() >= MAX_WORKERS {
            self.calls
                .grants
                .retain(|key, _| self.workers.contains_key(key) || self.starting.contains(key));
        }
        if self.calls.grants.len() >= MAX_WORKERS {
            return Ok(());
        }
        let mut random = [0; 16];
        if getrandom::fill(&mut random).is_err() {
            return Ok(());
        }
        // The nonce is always fresh. Only the scope may survive a line cut.
        use sha2::{Digest as _, Sha256};
        let scope = serde_json::to_vec(&(
            &self.calls.service,
            &self.machine,
            id,
            &v.binding.account,
            v.binding.epoch,
            &v.binding.launch.provider,
        ))
        .map_err(|_| Error::Protocol)?;
        let grant = Grant {
            grant_id: format!(
                "g-{:x}-{:032x}",
                Sha256::digest(scope),
                u128::from_be_bytes(random)
            ),
            parent_session_id: id.clone(),
            agent_api: true,
            agent_actions: true,
            mcp: false,
        };
        let packet = ex::Frame::Command {
            command: ex::Control::Execution {
                request_id: grant.grant_id.clone(),
                request: Box::new(ex::Request {
                    service_id: self.calls.service.clone(),
                    machine_id: self.machine.clone(),
                    action: ex::Action::InstallCallGateway {
                        grant: grant.clone(),
                    },
                }),
            },
        };
        self.write(&packet.encode().map_err(|_| Error::Protocol)?)?;
        self.calls.grants.insert(
            id.clone(),
            Installed {
                grant,
                epoch: v.binding.epoch,
                confirmed: watch::channel(None).0,
            },
        );
        Ok(())
    }
    pub(super) fn gateway_ack(&mut self, packet: &ex::Frame) -> bool {
        let ex::Frame::Event {
            event:
                ex::Event::ExecutionResponse {
                    request_id,
                    response,
                },
        } = packet
        else {
            return false;
        };
        if request_id.starts_with("img-") {
            self.calls.preparing.answered(request_id);
            if let Some(tx) = self.calls.images.remove(request_id) {
                let _ = tx.send((**response).clone());
            }
            return true;
        }
        if !request_id.starts_with("g-") {
            return false;
        }
        if let Some(entry) = self
            .calls
            .grants
            .values_mut()
            .find(|g| g.grant.grant_id == *request_id)
        {
            entry.confirmed.send_if_modified(|ack| {
                if ack.is_some() {
                    return false;
                }
                *ack = Some(matches!(**response, ex::Response::CallGateway));
                true
            });
        }
        true
    }
    fn caller(&self, line: Connection, g: &Grant) -> Option<crate::Session> {
        let id = &g.parent_session_id;
        let entry = self.calls.grants.get(id)?;
        if self.connection != line || *entry.confirmed.borrow() != Some(true) || entry.grant != *g {
            return None;
        }
        let w = self.workers.get(id)?;
        let v = self.ledger.view(id).ok()??;
        self.floor(self.required(&v.binding.launch).ok()?).ok()?;
        (v.binding.epoch == entry.epoch
            && v.accepts(w)
            && matches!(w.state, WorkerState::Running | WorkerState::Busy)
            // A drain replaces the worker at its next safe boundary. The next
            // epoch ends this authority, and a sign-out ends it at once.
            && self.eligible(&v))
        .then_some(v.binding)
    }
    pub(super) fn call_reply(&mut self, request_id: String, response: Value) -> Result<(), Error> {
        if self.pending.is_some() && self.controls.len() >= 64 {
            // The caller times out as unknown. Never tear down a partial write for a reply.
            return Ok(());
        }
        let frame = MachineFrame::Command {
            command: MachineCommand::ManagedCallReply {
                request_id,
                response,
            },
        };
        // Encoding can also exceed the frame limit. No bytes have left.
        let Ok(text) = wire::encode(&frame) else {
            return Ok(());
        };
        self.write(&text)
    }
    pub(super) fn call(&mut self, event: MachineEvent) -> Result<(), Error> {
        let MachineEvent::ManagedCall {
            request_id: id,
            grant,
            action,
        } = event
        else {
            unreachable!()
        };
        // Only the Machine can issue this request ID. A local agent invoking
        // the same action gets a normal call ID and cannot cancel another call.
        // A changed grant, late notice or repeated cancellation is a no-op.
        if let Some(target) = id.strip_prefix("cancel-program-")
            && action["kind"] == "agent_invoke"
            && action["action"] == "programs.cancel"
        {
            if self
                .calls
                .running
                .get(target)
                .and_then(|r| r.program.as_ref())
                == Some(&grant)
                && let Some(job) = self.calls.running.remove(target)
            {
                job.task.abort();
            }
            return Ok(());
        }
        let write = !crate::gateway_read(&action);
        // A Machine can expose its newly installed gateway before the
        // installation reply reaches us. Wait only on that exact offer.
        let pending = self
            .calls
            .grants
            .get(&grant.parent_session_id)
            .filter(|g| !write && g.grant == grant && g.confirmed.borrow().is_none())
            .map(|g| g.confirmed.subscribe());
        if id.len() > 256
            || id.is_empty()
            || (pending.is_none() && self.caller(self.connection, &grant).is_none())
        {
            return self.call_reply(id, refused("gateway_unavailable"));
        }
        let parent = grant.parent_session_id.clone();
        if self.calls.running.contains_key(&id) {
            return Ok(());
        }
        let program = action["kind"] == "agent_read";
        let same = || (self.calls.running.values()).filter(|r| r.program.is_some() == program);
        let full = if program {
            same().count() >= PROGRAMS
        } else {
            same().count() >= 8 || same().filter(|r| r.parent == parent).count() >= 2
        };
        if full {
            return self.call_reply(id, refused("busy"));
        }
        let Some(spawn) = &self.calls.spawn else {
            return self.call_reply(id, refused("gateway_unavailable"));
        };
        let paused = (!write
            && (action["kind"] == "wait"
                || (action["kind"] == "agent_invoke" && action["action"] == "calls.wait")))
            .then(|| Arc::new(AtomicBool::new(false)));
        let program = program.then(|| grant.clone());
        let task = spawn(Job {
            paused: paused.clone(),
            pending,
            deadline: Instant::now() + patience(&action),
            line: self.connection,
            id: id.clone(),
            grant,
            action,
        });
        let running = Running {
            paused,
            write,
            parent,
            program,
            task,
        };
        self.calls.running.insert(id, running);
        Ok(())
    }
}

#[test]
fn gateway_refusals_point_to_help_when_connected() {
    for code in ["gateway_unavailable", "busy"] {
        let reply = refused(code);
        assert_eq!(reply["error"]["code"], code);
        assert_eq!(reply["error"]["admission"], "not_submitted");
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains(r#"matrix_read({help:"actions"})"#)
        );
    }
}

impl<L: Ledger + 'static> Link<L> {
    /// A one-shot request on the calling worker's line. Loss cancels the
    /// receiver. A later line cannot satisfy an outstanding request.
    pub async fn image_round(
        &self,
        caller: &crate::Session,
        action: ex::Action,
    ) -> Result<ex::Response, Error> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Closed)?;
        let id = format!("img-{:032x}", u128::from_be_bytes(random));
        let (send, recv) = tokio::sync::oneshot::channel();
        self.with(|i| {
            let grant = i
                .calls
                .grants
                .get(&caller.launch.session_id)
                .ok_or(Error::Untrusted)?
                .grant
                .clone();
            if i.caller(i.connection, &grant).as_ref() != Some(caller) || i.pending.is_some() {
                return Err(Error::Busy);
            }
            let parent = match &action {
                // It names no session, and changes nothing.
                ex::Action::PreflightManagedRound { .. } => &caller.launch.session_id,
                ex::Action::PrepareManagedRound { round } => &round.parent_session_id,
                ex::Action::DeliverManagedArtifact { delivery } => &delivery.parent_session_id,
                _ => return Err(Error::Protocol),
            };
            if parent != &caller.launch.session_id {
                return Err(Error::Untrusted);
            }
            i.calls.images.retain(|_, s| !s.is_closed());
            let pictures = i.calls.images.keys().filter(|id| !id.starts_with(READ));
            if pictures.count() >= 4 {
                return Err(Error::Busy);
            }
            let prepared = match &action {
                ex::Action::PrepareManagedRound { round } => Some(round.child_session_id.clone()),
                _ => None,
            };
            let packet = ex::Frame::Command {
                command: ex::Control::Execution {
                    request_id: id.clone(),
                    request: Box::new(ex::Request {
                        service_id: i.calls.service.clone(),
                        machine_id: i.machine.clone(),
                        action,
                    }),
                },
            };
            let packet = packet.encode().map_err(|_| Error::Protocol)?;
            // Before the write: a failed write may still have reached the Machine.
            if let Some(child) = prepared {
                i.calls.preparing.begin(&id, &child);
            }
            i.write(&packet)?;
            i.calls.images.insert(id, send);
            Ok(())
        })?;
        tokio::time::timeout(Duration::from_secs(30), recv)
            .await
            .map_err(|_| Error::Closed)?
            .map_err(|_| Error::Closed)
    }
}

impl<L: Ledger> Link<L> {
    /// The copy for an accepted call, which does not need its caller any more.
    /// The Machine gives a repeated call the same receipt, so a lost line only
    /// means to ask again. The receiver ends with the line.
    pub fn read_round(
        &self,
        conn: Connection,
        service: &str,
        round: ex::ImageRound,
    ) -> Result<tokio::sync::oneshot::Receiver<ex::Response>, Error> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Closed)?;
        let id = format!("{READ}{:032x}", u128::from_be_bytes(random));
        let (send, recv) = tokio::sync::oneshot::channel();
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            let child = round.child_session_id.clone();
            if round.profile != ex::ImageProfile::ReadOnlyV1
                || i.ledger.view(&child)?.is_some_and(|v| !v.exited)
            {
                return Err(Error::Conflict);
            }
            i.calls.images.retain(|_, s| !s.is_closed());
            if i.calls
                .images
                .keys()
                .filter(|id| id.starts_with(READ))
                .count()
                >= READS
            {
                return Err(Error::Busy);
            }
            let packet = ex::Frame::Command {
                command: ex::Control::Execution {
                    request_id: id.clone(),
                    request: Box::new(ex::Request {
                        service_id: service.into(),
                        machine_id: i.machine.clone(),
                        action: ex::Action::PrepareManagedRound {
                            round: Box::new(round),
                        },
                    }),
                },
            };
            let packet = packet.encode().map_err(|_| Error::Protocol)?;
            i.calls.preparing.begin(&id, &child);
            i.write(&packet)?;
            i.calls.images.insert(id, send);
            Ok(())
        })?;
        Ok(recv)
    }

    /// Only for a managed child without a worker that never starts again.
    /// Busy while its preparation is unanswered; the caller asks again.
    pub fn close_image(
        &self,
        conn: Connection,
        service: &str,
        id: String,
        child: &str,
    ) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase != Phase::Online || i.pending.is_some() {
                return Err(Error::Busy);
            }
            if !id.starts_with(crate::CLEANUP_PREFIX)
                || !child.strip_prefix("n-c-").is_some_and(|hash| {
                    hash.len() == 64 && hash.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
                })
                || i.ledger.view(child)?.is_some_and(|v| !v.exited)
            {
                return Err(Error::Conflict);
            }
            if i.calls.preparing.holds(child) {
                return Err(Error::Busy);
            }
            let packet = ex::Frame::Command {
                command: ex::Control::Execution {
                    request_id: id,
                    request: Box::new(ex::Request {
                        service_id: service.into(),
                        machine_id: i.machine.clone(),
                        action: ex::Action::CloseManagedChild {
                            child_session_id: child.into(),
                        },
                    }),
                },
            };
            i.write(&packet.encode().map_err(|_| Error::Protocol)?)
        })
    }
}

#[test]
fn stop_poll_pause_releases_shutdown_but_never_a_write() {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let paused = Arc::new(AtomicBool::new(false));
            let task = tokio::spawn(crate::WAIT_PAUSED.scope(
                paused.clone(),
                crate::pause_wait_reply(Instant::now() + Duration::from_secs(60)),
            ));
            let mut job = Running {
                paused: Some(paused),
                write: false,
                parent: "caller".into(),
                program: None,
                task: task.abort_handle(),
            };
            assert!(job.drain());
            tokio::task::yield_now().await;
            assert!(!task.is_finished());
            assert!(!job.drain());
            job.write = true;
            assert!(job.drain());
            task.abort();
        });
}

#[test]
fn image_removal_waits_for_the_answer_of_its_preparation() {
    let mut preparing = Preparing::default();
    preparing.begin("img-1", "child");
    assert!(preparing.holds("child"));
    assert!(!preparing.holds("other"));
    preparing.answered("img-1");
    assert!(!preparing.holds("child"));
    preparing.begin("img-2", "child");
    preparing.0.get_mut("img-2").unwrap().1 -= Preparing::LIMIT;
    assert!(!preparing.holds("child"));
}
