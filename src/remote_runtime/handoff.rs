//! One prompt of a session that an actor owns, written to its worker at most once.
//!
//! It is bound to one broker connection and never enters the pending commands, so no
//! reconnect writes it again. Once the write began, only the answer of the Machine says
//! what became of the prompt; without one it stays unknown and a person settles it.
use super::{BROKER_FRAME_SEND_TIMEOUT, CoreCommand, Frame, Ordering, RemoteRuntime, Shared};
use super::{WorkerState, mpsc, native_admission, oneshot};
use crate::provider_account::ProviderAccountId;
use crate::runtime_wire::{CRASHED_WORKER_DRAIN_RUNTIME_PROTOCOL_VERSION, MAX_FRAME_BYTES};
use crate::store::account_controls::AdmissionSeen;
use crate::store::provider_accounts::portable::{AccountUse, Unchanged};
use anyhow::Context as _;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::future::poll_fn;
use std::io::ErrorKind;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::task::Poll;
use std::time::Duration;
use tokio::time::{Instant, error::Elapsed};

/// The Providers whose prompts are handed over. All others are refused, also those that
/// nobody has thought of: more than one runs Claude Code.
pub const PROVIDERS: &[&str] = &["codex"];
/// How the command ID of each handoff begins, and of nothing that the Hub sends.
pub const ID_PREFIX: &str = "handoff:";
/// From the handoff to the answer. Later nothing is written, and no answer counts.
const LIMIT: Duration = Duration::from_secs(60);
/// Every Machine since then compares the epoch of a prompt with its worker.
const EPOCH_PROTOCOL: u16 = CRASHED_WORKER_DRAIN_RUNTIME_PROTOCOL_VERSION;

/// The command IDs handed over in this process, whatever became of them, so that none is
/// used twice. The worker, too, keeps the IDs that it took for as long as it lives.
static HANDED_OVER: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Everything is from the ledger, where `command_id` is stored as possibly sent.
#[derive(Clone)]
pub struct Handoff {
    pub session_id: String,
    /// The binding generation. It is given back with the receipt.
    pub part: u64,
    pub worker_epoch: String,
    /// Begins with [`ID_PREFIX`].
    pub command_id: String,
    pub turn_id: String,
    pub cmid: Option<String>,
    pub content: Vec<serde_json::Value>,
    pub provider: String,
    pub account: ProviderAccountId,
    /// Of a named account. The default one has none.
    pub credential: Option<Credential>,
}

/// Whose account it is, and the sign-in that the worker was started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credential {
    pub owner_user: String,
    pub auth_generation: u64,
}

/// The last look. It runs at most once, on a thread where it may block, and no lock of
/// the transport is held. For a named account no account of its owner changes meanwhile.
///
/// Nobody waits for it for ever: when a change of the account has waited for a second, or
/// the time of the write is over, nothing is written whatever it still answers. So its
/// answer alone does not say that the prompt left, only the [`Outcome`] does.
///
/// The connection waits for the answer. Then it looks again at the worker, the key, the
/// time, whether a change of the account is overdue, and whether any hold or pause changed
/// since before the gate. It does so each time before it asks the writer to take the first
/// byte, so a writer that is ready later gets nothing after a refusal. Whatever else the gate decides by has
/// to take [`Store::changing_admission`] when it changes.
///
/// [`Store::changing_admission`]: crate::store::Store::changing_admission
pub type FinalGate = Box<dyn FnOnce() -> Result<(), String> + Send>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No byte was written and none will be.
    NotWritten(NotWritten),
    /// The worker of exactly this epoch took it.
    Delivered,
    /// The Machine says that no worker got it.
    Refused(String),
    /// This command ID was handed over before in this process. Nothing was written for
    /// this call, but maybe for the first one: without its outcome this is `Unknown`.
    Repeated,
    /// Written in part or in full, and nobody said what became of it. It is never sent
    /// again, and only a person settles it.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotWritten {
    NotConnected,
    /// It waited too long.
    TooLate,
    /// This worker cannot take a prompt now.
    Worker(&'static str),
    /// Nothing of this kind is handed over here.
    Unsupported(&'static str),
    /// The answer of the gate.
    Gate(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settled {
    pub session_id: String,
    pub part: u64,
    pub worker_epoch: String,
    pub command_id: String,
    pub outcome: Outcome,
}

const WAITING: u8 = 0;
const WRITING: u8 = 1;
const WITHDRAWN: u8 = 2;

/// Whether the write began. Either the connection or the one who waits decides, once.
struct Stage(Mutex<u8>);

impl Stage {
    fn withdraw(&self) -> bool {
        let mut stage = self.0.lock();
        let waited = *stage == WAITING;
        if waited {
            *stage = WITHDRAWN;
        }
        waited
    }

    /// Try to write the first byte. It did not begin while the writer has to be waited
    /// for. `None` if it was withdrawn, and then nothing was tried.
    fn begin<T>(&self, first: impl FnOnce() -> Poll<T>) -> Option<Poll<T>> {
        let mut stage = self.0.lock();
        if *stage != WAITING {
            return None;
        }
        *stage = WRITING;
        let first = first();
        if first.is_pending() {
            *stage = WAITING;
        }
        Some(first)
    }
}

/// Tells the one who waits what became of the prompt, also when it is dropped.
struct Reply {
    stage: Arc<Stage>,
    told: Option<oneshot::Sender<Outcome>>,
}

impl Reply {
    fn tell(mut self, outcome: Outcome) {
        if let Some(told) = self.told.take() {
            let _ = told.send(outcome);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(told) = self.told.take() {
            let _ = told.send(if *self.stage.0.lock() == WRITING {
                Outcome::Unknown
            } else {
                Outcome::NotWritten(NotWritten::NotConnected)
            });
        }
    }
}

/// What the gate said when it ended without an answer.
const NO_ANSWER: &str = "the gate did not answer";

struct Waiting {
    prompt: Handoff,
    echo_artifacts: bool,
    gate: FinalGate,
    reply: Reply,
    deadline: Instant,
}

struct Open {
    reply: Reply,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Channel {
    live: Mutex<Live>,
    /// Session and command ID of everything that this runtime began to write, on any
    /// connection. An answer to one of them is never one to a command of the Hub.
    written: Mutex<HashSet<(String, String)>>,
}

#[derive(Default)]
struct Live {
    tx: Option<mpsc::Sender<Waiting>>,
    /// What was written, or began to be, without an answer so far, by session. A session
    /// has one at a time.
    open: HashMap<String, (String, Open)>,
}

impl Live {
    /// Whether a prompt of `session` still waits for its answer. One whose time is over
    /// does not: it is unknown, and says so when it is dropped. One that was written and
    /// that nobody waits for any more counts until then as well, because the worker may
    /// have it: the next prompt rather waits than overtakes it.
    fn is_open(&mut self, session: &str) -> bool {
        let now = Instant::now();
        self.open.retain(|_, (_, open)| now < open.deadline);
        self.open.contains_key(session)
    }
}

impl Channel {
    /// Whether the answer belongs to a handoff of this runtime. One that comes too late
    /// settles nothing. Any other is for the Hub.
    pub(super) fn ack(&self, session: &str, id: &str, accepted: bool, why: Option<&str>) -> bool {
        if !id.starts_with(ID_PREFIX)
            || !(self.written.lock()).contains(&(session.to_owned(), id.to_owned()))
        {
            return false;
        }
        let answered = {
            let mut live = self.live.lock();
            let mine = live.is_open(session) && live.open[session].0 == id;
            if mine {
                live.open.remove(session)
            } else {
                None
            }
        };
        let Some((_, answered)) = answered else {
            return true;
        };
        answered.reply.tell(match why {
            _ if accepted => Outcome::Delivered,
            // Any other refusal may be about a copy.
            Some(why) if why.starts_with("unhanded:") => Outcome::Refused(why.to_owned()),
            _ => Outcome::Unknown,
        });
        true
    }
}

/// The handoffs of one connection. What it did not begin to write when it ends is not
/// written by another one, and what it wrote without an answer is unknown.
pub(super) struct Attached {
    shared: Arc<Shared>,
    waiting: mpsc::Receiver<Waiting>,
}

/// One prompt that its connection took from the queue.
pub(super) struct Taken(Waiting);

impl Attached {
    pub(super) fn new(shared: &Arc<Shared>) -> Self {
        let (tx, waiting) = mpsc::channel(64);
        *shared.handoff.live.lock() = Live {
            tx: Some(tx),
            open: HashMap::new(),
        };
        Self {
            shared: Arc::clone(shared),
            waiting,
        }
    }

    pub(super) async fn next(&mut self) -> Option<Taken> {
        self.waiting.recv().await.map(Taken)
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        // The replies speak when they are dropped, after the lock.
        let live = std::mem::take(&mut *self.shared.handoff.live.lock());
        drop(live);
    }
}

/// What is left of a prompt that its connection took.
struct Last {
    prompt: Handoff,
    /// Until something was refused, or the writer took the first byte.
    reply: Option<Reply>,
    deadline: Instant,
    /// Fixed before anything is waited for. From then on no byte is written.
    cutoff: Instant,
}

impl Last {
    fn refuse(&mut self, why: NotWritten) {
        if let Some(reply) = self.reply.take() {
            reply.tell(Outcome::NotWritten(why));
        }
    }

    fn in_time(&self) -> Result<(), NotWritten> {
        if self.cutoff <= Instant::now() {
            return Err(NotWritten::TooLate);
        }
        Ok(())
    }

    /// `done` is an error if it was stopped or the writer failed. Only then, and after the
    /// first byte, the connection ends.
    fn done(&mut self, done: Result<anyhow::Result<()>, Elapsed>) -> anyhow::Result<()> {
        if self.reply.is_some() {
            // The write did not begin.
            let why = (self.in_time().err()).unwrap_or(NotWritten::Worker(UNUSABLE));
            self.refuse(why);
            return Ok(());
        }
        done.context("Machine broker prompt write timed out")?
    }

    /// Everything that may have changed since the gate was asked. It waits for nothing.
    fn look(&self, shared: &Shared, unchanged: Option<&Unchanged>) -> Result<(), NotWritten> {
        self.in_time()?;
        ready(shared, &self.prompt)?;
        if let Some(credential) = &self.prompt.credential {
            let (provider, account) = (&self.prompt.provider, &self.prompt.account);
            native_admission::vault(shared, provider, account, credential.auth_generation)
                .ok_or(NotWritten::Worker(UNUSABLE))?;
        }
        if unchanged.is_some_and(Unchanged::change_is_overdue) {
            return Err(NotWritten::Worker(UNUSABLE));
        }
        Ok(())
    }

    /// Look again and ask the writer to take the first bytes, and how many it took. `None`
    /// if nothing was written and nothing will be.
    fn first<W: tokio::io::AsyncWrite + Unpin>(
        &mut self,
        shared: &Shared,
        unchanged: Option<&Unchanged>,
        admission: Option<AdmissionSeen>,
        cx: &mut std::task::Context<'_>,
        (writer, frame): (&mut W, &[u8]),
    ) -> Poll<anyhow::Result<Option<usize>>> {
        if let Err(why) = self.look(shared, unchanged) {
            self.refuse(why);
            return Poll::Ready(Ok(None));
        }
        let Some(reply) = &self.reply else {
            return Poll::Ready(Ok(None));
        };
        let attempt = || (reply.stage).begin(|| Pin::new(writer).poll_write(cx, frame));
        let store = shared.native_store.lock().clone();
        let began = match (store, admission) {
            (None, None) => Some(attempt()),
            // No hold changes between this comparison and the first byte.
            (Some((_, store)), Some(seen)) => store.while_admission_is(seen, attempt),
            _ => None,
        };
        let Some(began) = began else {
            self.refuse(NotWritten::Worker(ADMISSION_CHANGED));
            return Poll::Ready(Ok(None));
        };
        let Some(began) = began else {
            self.reply = None;
            return Poll::Ready(Ok(None));
        };
        let wrote = std::task::ready!(began);
        // It may have a byte now. This task also reads the answers, so none came yet.
        let (session, id) = (&self.prompt.session_id, &self.prompt.command_id);
        (shared.handoff.written.lock()).insert((session.clone(), id.clone()));
        // A writer that failed leaves it unknown.
        let reply = self.reply.take();
        let wrote = match wrote {
            Ok(0) => Err(ErrorKind::WriteZero.into()),
            wrote => wrote,
        };
        let wrote = wrote.context("Machine broker prompt write failed")?;
        if let Some(reply) = reply {
            let deadline = self.deadline;
            let open = Open { reply, deadline };
            (shared.handoff.live.lock().open).insert(session.clone(), (id.clone(), open));
        }
        Poll::Ready(Ok(Some(wrote)))
    }
}

/// Look a last time and write. An error ends the connection.
pub(super) async fn write<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
    Taken(waiting): Taken,
) -> anyhow::Result<()> {
    let Waiting {
        prompt,
        echo_artifacts,
        gate,
        reply,
        deadline,
    } = waiting;
    let mut last = Last {
        prompt,
        reply: Some(reply),
        deadline,
        // Whoever waits for the answer settles the prompt at `deadline`.
        cutoff: deadline.min(Instant::now() + BROKER_FRAME_SEND_TIMEOUT),
    };
    let encoded =
        ready(shared, &last.prompt).and_then(|()| encoded(last.prompt.clone(), echo_artifacts));
    let frame = match encoded {
        Ok(frame) => frame,
        Err(why) => {
            last.refuse(why);
            return Ok(());
        }
    };
    let Some(credential) = last.prompt.credential.clone() else {
        let cutoff = last.cutoff;
        let done = last_look(shared, writer, &mut last, gate, &frame, None);
        let done = tokio::time::timeout_at(cutoff, done).await;
        return last.done(done);
    };
    let named = Named {
        session: last.prompt.session_id.clone(),
        provider: last.prompt.provider.clone(),
        account: last.prompt.account.clone(),
        credential,
    };
    let (cutoff, held) = (last.cutoff, &mut last);
    let action = |unchanged| last_look(shared, writer, held, gate, &frame, Some(unchanged));
    let done = tokio::time::timeout_at(cutoff, with_account(shared, &named, action)).await;
    last.done(done)
}

const UNUSABLE: &str = "its account cannot be used now";

async fn last_look<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
    last: &mut Last,
    gate: FinalGate,
    frame: &[u8],
    unchanged: Option<Unchanged>,
) -> anyhow::Result<()> {
    let admission = match agreed(shared, last, gate).await {
        Ok(admission) => admission,
        Err(why) => {
            last.refuse(why);
            return Ok(());
        }
    };
    let first = poll_fn(|cx| {
        let to = (&mut *writer, frame);
        last.first(shared, unchanged.as_ref(), admission, cx, to)
    });
    let Some(wrote) = first.await? else {
        return Ok(());
    };
    let rest = frame.get(wrote..).unwrap_or_default();
    write_until(writer, rest, last.cutoff).await
}

/// Ask the gate. The holds and pauses are as they were before it was asked.
async fn agreed(
    shared: &Shared,
    last: &Last,
    gate: FinalGate,
) -> Result<Option<AdmissionSeen>, NotWritten> {
    ready(shared, &last.prompt)?;
    let admission = admission_seen(shared)?;
    // Dropping it takes back a gate that no thread has begun yet.
    let mut asked = tokio::task::JoinSet::new();
    asked.spawn_blocking(gate);
    let answer = tokio::time::timeout_at(last.cutoff, asked.join_next()).await;
    match answer.map_err(|_late| NotWritten::TooLate)? {
        Some(Ok(answer)) => answer.map_err(NotWritten::Gate)?,
        _ => return Err(NotWritten::Gate(NO_ANSWER.into())),
    }
    Ok(admission)
}

const ADMISSION_CHANGED: &str = "a hold or a pause of an account changed meanwhile";

/// Asked for every Provider, also for one whose accounts cannot be held today. Without a
/// Store there are no holds, and no named account passes.
fn admission_seen(shared: &Shared) -> Result<Option<AdmissionSeen>, NotWritten> {
    let store = shared.native_store.lock();
    let Some((_, store)) = store.as_ref() else {
        return Ok(None);
    };
    let seen = store.admission_seen();
    seen.map(Some).ok_or(NotWritten::Worker(ADMISSION_CHANGED))
}

/// Once `cutoff` is there the writer is not asked again, even if it is ready just then.
async fn write_until<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    mut frame: &[u8],
    cutoff: Instant,
) -> anyhow::Result<()> {
    let mut writer = Pin::new(writer);
    let write = poll_fn(|cx| {
        loop {
            if cutoff <= Instant::now() {
                return Poll::Ready(Err(ErrorKind::TimedOut.into()));
            }
            if frame.is_empty() {
                return writer.as_mut().poll_flush(cx);
            }
            match std::task::ready!(writer.as_mut().poll_write(cx, frame))? {
                0 => return Poll::Ready(Err(ErrorKind::WriteZero.into())),
                wrote => frame = frame.get(wrote..).unwrap_or_default(),
            }
        }
    });
    tokio::time::timeout_at(cutoff, write)
        .await
        .context("Machine broker prompt write timed out")?
        .context("Machine broker prompt write failed")
}

struct Named {
    session: String,
    provider: String,
    account: ProviderAccountId,
    credential: Credential,
}

/// Run `action` while the account is usable and its key is there, and nobody can turn it
/// off, revoke it or change its key. Whoever wants to waits for a second at most, then
/// the write ends inside the frame, and with it the connection.
async fn with_account<F: Future<Output = anyhow::Result<()>> + Send>(
    shared: &Shared,
    of: &Named,
    action: impl FnOnce(Unchanged) -> F + Send,
) -> anyhow::Result<()> {
    let generation = of.credential.auth_generation;
    let key = || {
        native_admission::vault(shared, &of.provider, &of.account, generation)
            .context("portable_key_unavailable")
    };
    let store = shared.native_store.lock().clone();
    let (machine, store) = store.context("no Store")?;
    let (vault, scope) = key()?;
    let serves = |account: &crate::store::provider_accounts::Account| {
        account.provider_id == of.provider
            || (vault.status(&account.provider_id))
                .is_some_and(|own| own.authentication_scope == scope)
    };
    let account = AccountUse {
        session: &of.session,
        owner_user: &of.credential.owner_user,
        account: &of.account,
        machine: &machine,
        provider: &of.provider,
        auth_generation: generation,
    };
    let action = |unchanged| async {
        key()?;
        action(unchanged).await
    };
    store
        .with_account_of_moved_session(account, serves, action)
        .await
}

/// What the transport itself knows about the worker. It does not ask the Hub.
fn ready(shared: &Shared, prompt: &Handoff) -> Result<(), NotWritten> {
    let session = &prompt.session_id;
    if shared.shutdown.load(Ordering::Acquire) || !shared.connected.load(Ordering::Acquire) {
        return Err(NotWritten::NotConnected);
    }
    if shared.protocol.load(Ordering::Acquire) < EPOCH_PROTOCOL {
        return Err(NotWritten::Unsupported("the Machine is too old"));
    }
    supported(prompt)?;
    (shared.account_admission.lock())
        .check(shared.machine_protocol, &prompt.provider, &prompt.account)
        .map_err(NotWritten::Unsupported)?;
    let worker = shared.workers.lock().get(session).cloned();
    let worker = worker
        .filter(|it| it.worker_epoch == prompt.worker_epoch && it.has_connected_owner())
        .ok_or(NotWritten::Worker("the worker is not there"))?;
    let busy = |why| Err(NotWritten::Worker(why));
    if !matches!(worker.state, WorkerState::Running | WorkerState::Busy) {
        return busy("the worker does not run");
    }
    if worker.drain_requested || worker.crashed_drain_active {
        return busy("the worker is about to end");
    }
    if worker.uncertain_effect.is_some() {
        return busy("the effect of a tool is unknown");
    }
    let Some(launch) = &worker.launch else {
        return busy("the launch of the worker is unknown");
    };
    if launch.provider != prompt.provider || launch.provider_account_id != prompt.account {
        return busy("the worker has another account");
    }
    if let Some(credential) = &prompt.credential
        && (launch.provider_auth_generation != Some(credential.auth_generation)
            || launch.provider_credential_auth_generation.is_some())
    {
        return busy("the worker has another sign-in");
    }
    // One lock at a time.
    let resetting = shared.resetting.lock().contains(session);
    let starting = shared.config_startups.lock().contains(session);
    let recovering = shared.recovery_fences.lock().contains_key(session);
    if resetting || starting || recovering {
        return busy("the worker is being replaced");
    }
    let pending = (shared.pending.lock().values()).any(|it| it.session_id() == Some(session));
    let open = shared.handoff.live.lock().is_open(session);
    if pending || open || worker.pending_prompt_count > 0 {
        return busy("another command is on its way");
    }
    Ok(())
}

fn supported(prompt: &Handoff) -> Result<(), NotWritten> {
    if !PROVIDERS.contains(&prompt.provider.as_str()) {
        return Err(NotWritten::Unsupported("this provider is not handed over"));
    }
    if prompt.account.is_default() != prompt.credential.is_none() {
        return Err(NotWritten::Unsupported(
            "a named account needs its sign-in, and the default one has none",
        ));
    }
    Ok(())
}

fn encoded(prompt: Handoff, echo_artifacts: bool) -> Result<Vec<u8>, NotWritten> {
    const UNFIT: NotWritten = NotWritten::Unsupported("the prompt does not fit into a frame");
    let command = CoreCommand::Prompt {
        session_id: prompt.session_id,
        command_id: prompt.command_id,
        turn_id: prompt.turn_id,
        content: prompt.content,
        cmid: prompt.cmid,
        trace: None,
        echo_artifacts,
        observe_subagents: true,
        expected_worker_epoch: Some(prompt.worker_epoch),
        acknowledged_uncertain_sequence: None,
    };
    let payload = serde_json::to_vec(&Frame::CoreCommand { command }).map_err(|error| {
        tracing::warn!(%error, "a prompt cannot be put into a frame");
        UNFIT
    })?;
    let length = u32::try_from(payload.len()).map_err(|error| {
        tracing::warn!(%error, "a prompt is too long for a frame");
        UNFIT
    })?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(UNFIT);
    }
    Ok([&length.to_be_bytes()[..], &payload].concat())
}

/// Dropping it before the write withdraws the prompt.
#[must_use]
pub struct Awaiting {
    settled: Settled,
    stage: Arc<Stage>,
    told: Option<oneshot::Receiver<Outcome>>,
    deadline: Instant,
}

impl Awaiting {
    pub async fn outcome(mut self) -> Settled {
        if let Some(told) = self.told.take() {
            self.settled.outcome = match tokio::time::timeout_at(self.deadline, told).await {
                Ok(Ok(outcome)) => outcome,
                _ if self.stage.withdraw() => Outcome::NotWritten(NotWritten::TooLate),
                _ => Outcome::Unknown,
            };
        }
        self.settled.clone()
    }
}

impl Drop for Awaiting {
    /// Takes back only what is not written yet. Afterwards nobody knows whether the
    /// prompt arrived, so the next one is held back until the receipt or the deadline.
    /// To open the way at once could send it beside an uncertain prompt.
    fn drop(&mut self) {
        self.stage.withdraw();
    }
}

impl RemoteRuntime {
    /// Hand one prompt to the worker of exactly this epoch, on the present connection.
    /// This never waits for a connection and never starts or replaces a worker.
    ///
    /// The owner of the session must not change before the outcome is known.
    pub fn hand_off(&self, prompt: Handoff, gate: FinalGate) -> Awaiting {
        let deadline = Instant::now() + LIMIT;
        let stage = Arc::new(Stage(Mutex::new(WAITING)));
        let (told, outcome) = oneshot::channel();
        let awaiting = Awaiting {
            settled: Settled {
                session_id: prompt.session_id.clone(),
                part: prompt.part,
                worker_epoch: prompt.worker_epoch.clone(),
                command_id: prompt.command_id.clone(),
                outcome: Outcome::Unknown,
            },
            stage: Arc::clone(&stage),
            told: Some(outcome),
            deadline,
        };
        let reply = Reply {
            stage,
            told: Some(told),
        };
        if !prompt.command_id.starts_with(ID_PREFIX) {
            let why = NotWritten::Unsupported("the command ID is not one of a handoff");
            reply.tell(Outcome::NotWritten(why));
            return awaiting;
        }
        if !HANDED_OVER.lock().insert(prompt.command_id.clone()) {
            reply.tell(Outcome::Repeated);
            return awaiting;
        }
        if let Err(why) = supported(&prompt) {
            reply.tell(Outcome::NotWritten(why));
            return awaiting;
        }
        let echo_artifacts = self.shared.hub.store_prompt_images(&prompt.content);
        let waiting = Waiting {
            prompt,
            echo_artifacts,
            gate,
            reply,
            deadline,
        };
        // Without a connection, or with a full queue, the reply says so as it is dropped.
        let tx = self.shared.handoff.live.lock().tx.clone();
        if let Some(tx) = tx {
            drop(tx.try_send(waiting));
        }
        awaiting
    }
}

#[cfg(test)]
mod tests;
