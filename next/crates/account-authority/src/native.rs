//! The actors of the accounts, and the only way from a decision to a byte.
use std::collections::BTreeMap;
use std::fmt;
use std::future::poll_fn;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use crate::policy::{Extra, Policy};
use crate::rules::{Answer, Op, Reason, Refusal, apply, confirm, look};
use crate::state::{Attempt, By, Kind, Login, Now, Report, Signal, Stage, Stamp, State, Step};

/// Keeps one text per account. Only the authority writes it.
pub trait Store: Send + Sync {
    /// The last text that was saved, if there is one.
    ///
    /// # Errors
    /// It is not known.
    fn load(&self, account: &str) -> Result<Option<Vec<u8>>, String>;

    /// Replaces the text with the revision `was` (0: none) by one with the
    /// next revision. It returns when that is durable.
    ///
    /// # Errors
    /// It is not certain that the text is stored.
    fn save(&self, account: &str, was: u64, state: &[u8]) -> Result<(), String>;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> Now;
}

/// Where the bytes go. What it takes has left: it may not keep any back.
pub trait Stream {
    /// How many bytes of `frame` were taken. It never waits.
    fn poll_write(&mut self, cx: &mut Context<'_>, frame: &[u8]) -> Poll<io::Result<usize>>;
}

/// The change did not happen, or nobody can say so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failed {
    Refused(Refusal),
    /// It is not certain that it is stored. Until it is, nothing leaves for
    /// the account. Whoever reported something reports it again.
    NotStored(String),
    /// The stored state cannot be read. It was kept, and nothing leaves.
    Unreadable(String),
    Policy(&'static str),
    AlreadyOpen,
}

impl From<Refusal> for Failed {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<Reason> for Failed {
    fn from(why: Reason) -> Self {
        Self::Refused(why.into())
    }
}

/// How the one write of an attempt ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    /// All bytes are in the stream. What became of them is reported later.
    Written,
    /// No byte left.
    NotWritten(Refusal),
    /// Some bytes may have left. The stream must be closed, and the attempt
    /// stays open until evidence or a person settles it.
    Unknown(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Admitted,
    Writing,
    /// A change did not wait any longer: no more bytes.
    Cut,
    Returned,
    Written,
    Unknown,
}

struct Live {
    phase: Phase,
    first_byte: Option<Stamp>,
    waker: Option<Waker>,
}

type Key = (String, Kind, u64);

struct Inner {
    state: State,
    host: Policy,
    policy: Policy,
    changing: bool,
    unsaved: bool,
    live: BTreeMap<Key, Live>,
}

struct Account {
    id: String,
    /// One change at a time. It is held while the state is stored.
    writer: Mutex<()>,
    /// Never held while anything waits.
    inner: Mutex<Inner>,
    ended: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Whoever panicked left a whole state: it is only ever replaced.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    /// Takes over how writes ended since the last change.
    fn settle(&mut self) {
        let state = &mut self.state;
        self.live.retain(|(session, kind, number), live| {
            let stage = match live.phase {
                Phase::Admitted | Phase::Writing | Phase::Cut => return true,
                Phase::Returned => None,
                Phase::Written => Some(Stage::Sent),
                Phase::Unknown => Some(Stage::Unknown),
            };
            let Some(known) = state.sessions.get_mut(session) else {
                return false;
            };
            let slot = known.slot(*kind);
            let Some(entry) = slot
                .as_mut()
                .filter(|entry| entry.attempt.number == *number)
            else {
                return false;
            };
            if entry.paced && live.first_byte.is_some() {
                state.last_start.clone_from(&live.first_byte);
            }
            if entry.stage == Stage::Reserved {
                match stage {
                    Some(stage) => entry.stage = stage,
                    None => *slot = None,
                }
            }
            false
        });
    }

    fn usable(&self) -> Result<(), Refusal> {
        if self.unsaved {
            return Err(Reason::NotStored.into());
        }
        if self.changing {
            return Err(Reason::Changing.into());
        }
        Ok(())
    }
}

impl Account {
    fn save<S: Store>(&self, store: &S, state: &mut State) -> Result<(), String> {
        let was = state.rev;
        state.rev += 1;
        let text = serde_json::to_vec(state).map_err(|error| error.to_string())?;
        store.save(&self.id, was, &text)
    }

    /// Stores again what may not be stored. The caller has the writer.
    fn heal<S: Store>(&self, store: &S) -> Result<(), String> {
        let mut state = {
            let mut inner = lock(&self.inner);
            if !inner.unsaved {
                return Ok(());
            }
            inner.settle();
            inner.state.clone()
        };
        let stored = match store.load(&self.id)? {
            None => 0,
            Some(text) => State::read(&text)?.rev,
        };
        if stored != state.rev && stored != state.rev + 1 {
            return Err("somebody else changed the stored state".into());
        }
        state.rev = stored;
        let saved = self.save(store, &mut state);
        let mut inner = lock(&self.inner);
        if saved.is_ok() {
            inner.state = state;
            inner.unsaved = false;
        }
        saved
    }

    /// Applies `op` and stores the result before it counts. A `closing`
    /// change counts even if it cannot be stored.
    fn change<S: Store>(&self, store: &S, clock: &impl Clock, op: &Op) -> Result<Answer, Failed> {
        let writer = lock(&self.writer);
        let healed = self.heal(store);
        let admits = matches!(op, Op::Admit { .. });
        let quiet = admits || matches!(op, Op::Report { .. });
        let closing = matches!(
            op,
            Op::Signal { .. } | Op::Hold { .. } | Op::LoggedOut { .. } | Op::Close
        ) || matches!(op, Op::Admission { granted } if *granted != Some(true));
        if let Err(error) = &healed
            && !closing
        {
            return Err(Failed::NotStored(error.clone()));
        }
        let (mut next, answer, writing) = {
            let mut inner = lock(&self.inner);
            inner.settle();
            let mut next = inner.state.clone();
            let answer = match apply(&mut next, &inner.policy, &clock.now(), op) {
                Ok(answer) => answer,
                Err(refusal) => {
                    if admits {
                        inner.state = next;
                    }
                    return Err(refusal.into());
                }
            };
            if !matches!(answer, Answer::Done) {
                return Ok(answer);
            }
            // Seen from here on, before it is stored.
            inner.changing = !quiet;
            if closing {
                inner.state = next.clone();
            }
            let writing: Vec<Key> = inner
                .live
                .iter()
                .filter(|(_, live)| !quiet && live.phase == Phase::Writing)
                .map(|(key, _)| key.clone())
                .collect();
            (next, answer, writing)
        };
        let saved = healed.and_then(|()| self.save(store, &mut next));
        {
            let mut inner = lock(&self.inner);
            inner.changing = false;
            match &saved {
                Ok(()) => inner.state = next,
                Err(_) => inner.unsaved = true,
            }
            if admits
                && saved.is_ok()
                && let Op::Admit { attempt } = op
            {
                let live = Live {
                    phase: Phase::Admitted,
                    first_byte: None,
                    waker: None,
                };
                inner.live.insert(key(attempt), live);
            }
        }
        drop(writer);
        self.wait_for(&writing);
        saved.map_err(Failed::NotStored)?;
        Ok(answer)
    }

    /// Waits until these writes are over, but not for long: then they are cut.
    /// So after a change no byte leaves that an earlier state allowed.
    fn wait_for(&self, writing: &[Key]) {
        let mut inner = lock(&self.inner);
        let most = Duration::from_millis(inner.policy.cut_ms);
        let began = Instant::now();
        let open = |inner: &Inner| {
            writing.iter().any(|key| {
                inner
                    .live
                    .get(key)
                    .is_some_and(|live| live.phase == Phase::Writing)
            })
        };
        while open(&inner) {
            let Some(rest) = most.checked_sub(began.elapsed()).filter(|it| !it.is_zero()) else {
                for key in writing {
                    if let Some(live) = inner.live.get_mut(key)
                        && live.phase == Phase::Writing
                    {
                        live.phase = Phase::Cut;
                        if let Some(waker) = live.waker.take() {
                            waker.wake();
                        }
                    }
                }
                return;
            };
            inner = self
                .ended
                .wait_timeout(inner, rest)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

fn key(attempt: &Attempt) -> Key {
    (attempt.session.clone(), attempt.kind, attempt.number)
}

/// All accounts of this service. Its calls store something and may wait up to
/// `cut_ms` for a write, so they belong on a thread that may block; only
/// [`Lease::send`] and [`Authority::confirm`] do not.
pub struct Authority<S, C> {
    store: S,
    clock: Arc<C>,
    accounts: RwLock<BTreeMap<String, Arc<Account>>>,
    opening: Mutex<()>,
}

impl<S: Store, C: Clock> Authority<S, C> {
    pub fn new(store: S, clock: C) -> Self {
        Self {
            store,
            clock: Arc::new(clock),
            accounts: RwLock::default(),
            opening: Mutex::default(),
        }
    }

    fn account(&self, id: &str) -> Result<Arc<Account>, Refusal> {
        let accounts = self.accounts.read().unwrap_or_else(PoisonError::into_inner);
        accounts.get(id).cloned().ok_or(Refusal {
            why: Reason::NotOpen,
            again_ms: None,
        })
    }

    fn change(&self, account: &str, op: &Op) -> Result<Answer, Failed> {
        self.account(account)?.change(&self.store, &*self.clock, op)
    }

    /// Begins to use an account. `host` is complete; `extras` of plugins and
    /// settings only make it stricter. `older`: whoever keeps the stored
    /// states cannot show that they are the last ones.
    ///
    /// # Errors
    /// The account stays closed.
    pub fn open(
        &self,
        account: &str,
        host: Policy,
        extras: &[Extra],
        older: bool,
    ) -> Result<(), Failed> {
        let policy = effective(&host, extras)?;
        let _opening = lock(&self.opening);
        if self.account(account).is_ok() {
            return Err(Failed::AlreadyOpen);
        }
        let mut state = match self.store.load(account).map_err(Failed::Unreadable)? {
            None => State::default(),
            Some(text) => State::read(&text).map_err(Failed::Unreadable)?,
        };
        apply(&mut state, &policy, &self.clock.now(), &Op::Open { older })?;
        let actor = Account {
            id: account.into(),
            writer: Mutex::default(),
            inner: Mutex::new(Inner {
                state: State::default(),
                host,
                policy,
                changing: false,
                unsaved: false,
                live: BTreeMap::new(),
            }),
            ended: Condvar::new(),
        };
        actor
            .save(&self.store, &mut state)
            .map_err(Failed::NotStored)?;
        lock(&actor.inner).state = state;
        self.accounts
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account.into(), Arc::new(actor));
        Ok(())
    }

    /// Other plugins or settings. What the host said stays.
    ///
    /// # Errors
    /// The policy that was there stays.
    pub fn configure(&self, account: &str, extras: &[Extra]) -> Result<(), Failed> {
        let account = self.account(account)?;
        let _writer = lock(&account.writer);
        let writing: Vec<Key> = {
            let mut inner = lock(&account.inner);
            inner.policy = effective(&inner.host, extras)?;
            inner
                .live
                .iter()
                .filter(|(_, live)| live.phase == Phase::Writing)
                .map(|(key, _)| key.clone())
                .collect()
        };
        account.wait_for(&writing);
        Ok(())
    }

    /// Asks for one attempt. It is counted and stored as one that may have
    /// left, before the lease is given.
    ///
    /// # Errors
    /// Nothing left, and nothing will under this number.
    pub fn admit(&self, account: &str, attempt: &Attempt) -> Result<Lease<C>, Refusal> {
        let actor = self.account(account)?;
        let op = Op::Admit {
            attempt: attempt.clone(),
        };
        match actor.change(&self.store, &*self.clock, &op) {
            Ok(_) => Ok(Lease {
                account: actor,
                clock: Arc::clone(&self.clock),
                attempt: attempt.clone(),
            }),
            Err(Failed::Refused(refusal)) => Err(refusal),
            Err(_) => Err(Reason::NotStored.into()),
        }
    }

    /// Asked for the last writer on the Machine, before he passes it on.
    ///
    /// # Errors
    /// He must not pass it on.
    pub fn confirm(&self, account: &str, attempt: &Attempt) -> Result<(), Refusal> {
        let account = self.account(account)?;
        let inner = lock(&account.inner);
        inner.usable()?;
        confirm(&inner.state, &inner.policy, attempt)
    }

    /// What became of exactly this attempt. Any other stays as it is.
    ///
    /// # Errors
    /// Report it again.
    pub fn report(&self, account: &str, report: Report) -> Result<Answer, Failed> {
        self.change(account, &Op::Report { report })
    }

    /// A refusal of the Provider. Acknowledge its event only after this
    /// returned without an error.
    ///
    /// # Errors
    /// Report it again.
    pub fn signal(&self, account: &str, signal: Signal) -> Result<Answer, Failed> {
        self.change(account, &Op::Signal { signal })
    }

    /// # Errors
    /// The step was not taken. Every step can be repeated.
    pub fn handover(&self, account: &str, step: Step) -> Result<Answer, Failed> {
        self.change(account, &Op::Handover { step })
    }

    /// # Errors
    /// If it is not stored, the account is closed all the same.
    pub fn hold(&self, account: &str, reason: &str) -> Result<Answer, Failed> {
        let reason = reason.into();
        self.change(account, &Op::Hold { reason })
    }

    /// # Errors
    /// The hold stays.
    pub fn release(&self, account: &str, hold: u64, by: By) -> Result<Answer, Failed> {
        self.change(account, &Op::Release { hold, by })
    }

    /// Gives back the points of the account, or of one session.
    ///
    /// # Errors
    /// They stay used.
    pub fn refill(&self, account: &str, session: Option<&str>, by: By) -> Result<Answer, Failed> {
        let session = session.map(Into::into);
        self.change(account, &Op::Refill { session, by })
    }

    /// # Errors
    /// Questions beside a turn stay closed.
    pub fn aside_seen(&self, account: &str, by: By) -> Result<Answer, Failed> {
        self.change(account, &Op::AsideSeen { by })
    }

    /// # Errors
    /// The sign-in is not used.
    pub fn logged_in(&self, account: &str, login: Login) -> Result<Answer, Failed> {
        self.change(account, &Op::LoggedIn { login })
    }

    /// # Errors
    /// If it is not stored, the sign-in is closed all the same.
    pub fn logged_out(&self, account: &str, machine: &str) -> Result<Answer, Failed> {
        let machine = machine.into();
        self.change(account, &Op::LoggedOut { machine })
    }

    /// # Errors
    /// What was known before a "yes" stays.
    pub fn admission(&self, account: &str, granted: Option<bool>) -> Result<Answer, Failed> {
        self.change(account, &Op::Admission { granted })
    }

    /// A Machine of the account connected, or sessions were cut off.
    ///
    /// # Errors
    /// Nothing leaves until it is stored.
    pub fn recover(&self, account: &str) -> Result<Answer, Failed> {
        self.change(account, &Op::Recover)
    }

    /// The service was asked to stop: closes every account, as planned.
    ///
    /// # Errors
    /// The next start may count as one after a crash.
    pub fn close(&self) -> Result<(), Failed> {
        let accounts: Vec<_> = {
            let accounts = self.accounts.read().unwrap_or_else(PoisonError::into_inner);
            accounts.values().cloned().collect()
        };
        let mut closed = Ok(());
        for account in accounts {
            closed = closed.and(
                account
                    .change(&self.store, &*self.clock, &Op::Close)
                    .map(|_| ()),
            );
        }
        closed
    }

    /// The state as it is now, to show it.
    ///
    /// # Errors
    /// The account is not open.
    pub fn state(&self, account: &str) -> Result<State, Refusal> {
        let account = self.account(account)?;
        let mut inner = lock(&account.inner);
        inner.settle();
        Ok(inner.state.clone())
    }
}

fn effective(host: &Policy, extras: &[Extra]) -> Result<Policy, Failed> {
    host.check().map_err(Failed::Policy)?;
    let policy = extras
        .iter()
        .fold(host.clone(), |policy, extra| policy.with(extra));
    policy.check().map_err(Failed::Policy)?;
    Ok(policy)
}

/// The right to write one attempt once. It cannot be copied or kept: sending
/// uses it up, and dropping it gives the attempt back as not written.
#[must_use = "dropping it gives the attempt back"]
pub struct Lease<C: Clock> {
    account: Arc<Account>,
    clock: Arc<C>,
    attempt: Attempt,
}

impl<C: Clock> fmt::Debug for Lease<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lease")
            .field("attempt", &self.attempt)
            .finish_non_exhaustive()
    }
}

impl<C: Clock> Lease<C> {
    #[must_use]
    pub fn attempt(&self) -> &Attempt {
        &self.attempt
    }

    /// Writes `frame` once. Each time before the first byte `gate` is asked,
    /// then the account, and then the stream, without a wait in between.
    ///
    /// `gate` is the caller's own last look: worker, connection, a pause of
    /// the session. What it returns is kept until the stream has answered, so
    /// it may hold a lock. It must not wait or call the authority.
    ///
    /// Dropping this future before the first byte proves that nothing left;
    /// after it the outcome is unknown. A stream that takes nothing for a long
    /// time wakes nobody, so the caller sets a timer of `write_ms`.
    pub async fn send<W, G, H>(self, stream: &mut W, frame: &[u8], mut gate: G) -> Sent
    where
        W: Stream + ?Sized,
        G: FnMut() -> Option<H>,
    {
        let mut wrote = 0;
        let mut began = None;
        poll_fn(|cx| {
            loop {
                let step = if wrote == 0 {
                    self.first(cx, stream, frame, &mut gate, &mut began)
                } else {
                    self.next(cx, stream, &frame[wrote..], began.as_ref())
                };
                match step {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(sent)) => return Poll::Ready(sent),
                    Poll::Ready(Ok(more)) => wrote += more,
                }
                if wrote == frame.len() {
                    self.end(Phase::Written);
                    return Poll::Ready(Sent::Written);
                }
            }
        })
        .await
    }

    fn first<W: Stream + ?Sized, H>(
        &self,
        cx: &mut Context<'_>,
        stream: &mut W,
        frame: &[u8],
        gate: &mut impl FnMut() -> Option<H>,
        began: &mut Option<Stamp>,
    ) -> Poll<Result<usize, Sent>> {
        let refuse = |why: Refusal| {
            self.end(Phase::Returned);
            Poll::Ready(Err(Sent::NotWritten(why)))
        };
        if frame.is_empty() {
            let field = "frame".into();
            return refuse(Reason::Invalid { field }.into());
        }
        let Some(_held) = gate() else {
            return refuse(Reason::Caller.into());
        };
        let mut inner = lock(&self.account.inner);
        let now = self.clock.now();
        if let Err(why) = inner
            .usable()
            .and_then(|()| look(&inner.state, &inner.policy, &now, &self.attempt))
        {
            drop(inner);
            return refuse(why);
        }
        let stamp = inner.state.stamp(&now);
        let Some(live) = inner.live.get_mut(&key(&self.attempt)) else {
            drop(inner);
            return refuse(Reason::Expired.into());
        };
        // From here on a panic of the stream leaves "unknown".
        live.phase = Phase::Writing;
        let polled = stream.poll_write(cx, frame);
        if polled.is_pending() {
            live.phase = Phase::Admitted;
            return Poll::Pending;
        }
        live.first_byte = Some(stamp.clone());
        live.waker = Some(cx.waker().clone());
        *began = Some(stamp);
        drop(inner);
        self.taken(polled, frame.len())
    }

    fn next<W: Stream + ?Sized>(
        &self,
        cx: &mut Context<'_>,
        stream: &mut W,
        rest: &[u8],
        began: Option<&Stamp>,
    ) -> Poll<Result<usize, Sent>> {
        let mut inner = lock(&self.account.inner);
        let now = self.clock.now();
        let late = began.is_none_or(|at| inner.state.since(at, &now) >= inner.policy.write_ms);
        let cut = match inner.live.get_mut(&key(&self.attempt)) {
            Some(live) if live.phase == Phase::Writing => {
                live.waker = Some(cx.waker().clone());
                false
            }
            _ => true,
        };
        if late || cut {
            drop(inner);
            self.end(Phase::Unknown);
            let why = if cut {
                "the account changed"
            } else {
                "too slow"
            };
            return Poll::Ready(Err(Sent::Unknown(why.into())));
        }
        let polled = stream.poll_write(cx, rest);
        drop(inner);
        self.taken(polled, rest.len())
    }

    fn taken(&self, polled: Poll<io::Result<usize>>, most: usize) -> Poll<Result<usize, Sent>> {
        let why = match polled {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Ok(count)) if count > 0 && count <= most => return Poll::Ready(Ok(count)),
            Poll::Ready(Ok(_)) => "the stream took no byte".into(),
            Poll::Ready(Err(error)) => error.to_string(),
        };
        self.end(Phase::Unknown);
        Poll::Ready(Err(Sent::Unknown(why)))
    }

    /// The first end counts.
    fn end(&self, phase: Phase) {
        let mut inner = lock(&self.account.inner);
        if let Some(live) = inner.live.get_mut(&key(&self.attempt)) {
            live.phase = match live.phase {
                Phase::Admitted | Phase::Writing => phase,
                Phase::Cut => Phase::Unknown,
                ended => ended,
            };
            live.waker = None;
        }
        self.account.ended.notify_all();
    }
}

impl<C: Clock> Drop for Lease<C> {
    fn drop(&mut self) {
        let writing = {
            let inner = lock(&self.account.inner);
            let live = inner.live.get(&key(&self.attempt));
            live.is_some_and(|live| live.phase != Phase::Admitted)
        };
        self.end(if writing {
            Phase::Unknown
        } else {
            Phase::Returned
        });
    }
}
