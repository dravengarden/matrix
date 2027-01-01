//! The actors of the accounts, and the only way from a decision to a byte.
use aside::Mutex;
use std::collections::BTreeMap;
use std::fmt;
use std::future::poll_fn;
use std::io;
use std::sync::{Arc, Condvar, MutexGuard, PoisonError, RwLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use crate::policy::{Extra, Policy};
use crate::rules::{Answer, Op, Reason, Refusal, apply, left, look, over, see_brake};
use crate::state::{Attempt, By, End, Login, Now, Report, Signal, Stamp, State, Step};

/// What a new owner finds.
#[derive(Clone, Debug)]
pub struct Taken {
    /// Higher than that of every owner before.
    pub owner: u64,
    pub state: Option<Vec<u8>>,
}

/// Keeps one text per account, for one owner at a time. Whoever takes an
/// account ends the right of the owner before, also in another process.
pub trait Store: Send + Sync {
    /// Makes the caller the only owner, and only then reads the text. It waits
    /// for a [`Store::while_owned`] that runs.
    ///
    /// # Errors
    /// The caller is not the owner.
    fn take(&self, account: &str) -> Result<Taken, String>;

    /// Replaces the text if `owner` is still the owner. It returns when that
    /// is durable.
    ///
    /// # Errors
    /// It is not certain that the text is stored.
    fn save(&self, account: &str, owner: u64, state: &[u8]) -> Result<(), String>;

    /// Runs `write` if `owner` is still the owner, and lets nobody take the
    /// account meanwhile. It never waits for a disk or a network.
    fn while_owned(&self, account: &str, owner: u64, write: &mut dyn FnMut()) -> bool;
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
    Ended(End),
}

/// The send of the attempt that is leaving.
struct Live {
    serial: u64,
    phase: Phase,
    first_byte: Option<Stamp>,
    waker: Option<Waker>,
}

struct Inner {
    /// As it was last stored, or stricter. How the send that goes on ends is
    /// added by the next change.
    state: State,
    host: Policy,
    policy: Policy,
    changing: bool,
    unsaved: bool,
    live: Option<Live>,
    serials: u64,
}

struct Account {
    id: String,
    owner: u64,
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
    /// How the send ended, if it did or if its time is over.
    fn end(&self, now: &Now) -> Option<(End, Option<Stamp>)> {
        let live = self.live.as_ref()?;
        let late = |at: Option<&Stamp>, ms| at.is_some_and(|at| self.state.since(at, now) >= ms);
        let end = match live.phase {
            Phase::Ended(end) => end,
            Phase::Writing if late(live.first_byte.as_ref(), self.policy.write_ms) => End::Unknown,
            Phase::Admitted => {
                let at = self.state.leaving.as_ref().map(|it| &it.at);
                if !late(at, self.policy.lease_ms) {
                    return None;
                }
                End::NotWritten
            }
            Phase::Writing => return None,
        };
        Some((end, live.first_byte.clone()))
    }

    fn settled(&self, now: &Now) -> State {
        let mut state = self.state.clone();
        if let Some((end, at)) = self.end(now) {
            left(&mut state, now, end, at);
        }
        state
    }

    /// Takes over the end of the send. After that it cannot write. While a
    /// change is being stored the end waits for the next one, because the
    /// state that is stored does not have it.
    fn settle(&mut self, now: &Now) {
        if let Some((end, _)) = self.end(now) {
            if self.changing {
                if let Some(live) = &mut self.live {
                    live.phase = Phase::Ended(end);
                }
                self.wake();
                return;
            }
            self.state = self.settled(now);
            if let Some(waker) = self.live.take().and_then(|live| live.waker) {
                waker.wake();
            }
        }
    }

    fn live(&mut self, serial: u64) -> Option<&mut Live> {
        self.live.as_mut().filter(|live| live.serial == serial)
    }

    fn writing(&self) -> Option<u64> {
        let live = self.live.as_ref()?;
        (live.phase == Phase::Writing).then_some(live.serial)
    }

    /// Lets the send look again.
    fn wake(&mut self) {
        if let Some(waker) = self.live.as_mut().and_then(|live| live.waker.take()) {
            waker.wake();
        }
    }
}

/// These changes only close, so they count even if they cannot be stored.
fn closes(op: &Op) -> bool {
    match op {
        Op::Signal { .. } | Op::Hold { .. } | Op::LoggedOut { .. } | Op::Close | Op::Recover => {
            true
        }
        Op::Admission { granted } => *granted != Some(true),
        _ => false,
    }
}

/// After these changes no byte may leave that an earlier state allowed.
fn cuts(op: &Op) -> bool {
    match op {
        Op::LoggedIn { .. } | Op::Handover { .. } => true,
        Op::Recover => false,
        op => closes(op),
    }
}

impl Account {
    fn save<S: Store>(&self, store: &S, state: &State) -> Result<(), String> {
        store.save(&self.id, self.owner, &state.write()?)
    }

    /// Stores again what may not be stored. The caller has the writer.
    fn heal<S: Store>(&self, store: &S) -> Result<(), String> {
        let state = {
            let inner = lock(&self.inner);
            if !inner.unsaved {
                return Ok(());
            }
            inner.state.clone()
        };
        self.save(store, &state)?;
        lock(&self.inner).unsaved = false;
        Ok(())
    }

    /// Applies `op` and stores the result before it counts. For an admission
    /// it returns the serial of the send.
    fn change<S: Store>(
        &self,
        store: &S,
        clock: &impl Clock,
        op: &Op,
    ) -> Result<(Answer, u64), Failed> {
        let writer = lock(&self.writer);
        let healed = self.heal(store);
        if let Err(error) = &healed
            && !closes(op)
        {
            return Err(Failed::NotStored(error.clone()));
        }
        let admits = matches!(op, Op::Admit { .. });
        let (next, answer, writing) = {
            let mut inner = lock(&self.inner);
            let now = clock.now();
            inner.settle(&now);
            let mut next = inner.state.clone();
            let answer = match apply(&mut next, &inner.policy, &now, op) {
                Ok(answer) => answer,
                Err(refusal) => {
                    if admits {
                        inner.state = next;
                    }
                    return Err(refusal.into());
                }
            };
            if answer != Answer::Done {
                return Ok((answer, 0));
            }
            // Seen from here on, before it is stored.
            inner.changing = true;
            if closes(op) {
                inner.state = next.clone();
            }
            (next, answer, inner.writing().filter(|_| cuts(op)))
        };
        let saved = healed.and_then(|()| self.save(store, &next));
        let serial = {
            let mut inner = lock(&self.inner);
            inner.changing = false;
            if saved.is_ok() {
                inner.state = next;
            } else {
                inner.unsaved = true;
            }
            inner.wake();
            if admits && saved.is_ok() {
                inner.serials += 1;
                inner.live = Some(Live {
                    serial: inner.serials,
                    phase: Phase::Admitted,
                    first_byte: None,
                    waker: None,
                });
            }
            inner.serials
        };
        drop(writer);
        if let Some(writing) = writing {
            aside::aside(|| self.wait_for(writing));
        }
        saved.map_err(Failed::NotStored)?;
        Ok((answer, serial))
    }

    /// Waits until this write is over, but not for long: then it is cut.
    fn wait_for(&self, serial: u64) {
        let mut inner = lock(&self.inner);
        let most = Duration::from_millis(inner.policy.cut_ms);
        let began = Instant::now();
        while inner.writing() == Some(serial) {
            let Some(rest) = most.checked_sub(began.elapsed()).filter(|it| !it.is_zero()) else {
                if let Some(live) = inner.live(serial) {
                    live.phase = Phase::Ended(End::Unknown);
                }
                inner.wake();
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

/// All accounts of this service. Its calls store something and may wait up to
/// `cut_ms` for a write, so they belong on a thread that may block; only
/// [`Lease::send`] does not.
pub struct Authority<S, C> {
    store: Arc<S>,
    clock: Arc<C>,
    accounts: RwLock<BTreeMap<String, Arc<Account>>>,
    opening: Mutex<()>,
}

impl<S: Store, C: Clock> Authority<S, C> {
    pub fn new(store: S, clock: C) -> Self {
        Self {
            store: Arc::new(store),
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
        let account = self.account(account)?;
        let (answer, _) = account.change(&*self.store, &*self.clock, op)?;
        Ok(answer)
    }

    /// Begins to use an account and ends the right of whoever used it before.
    /// `host` is complete; `extras` of plugins and settings only make it
    /// stricter. `older`: the stored state may not be the last one, and all
    /// numbers of attempts, handovers and sign-ins up to this one may have been
    /// used. Whatever is new has to have a higher one.
    ///
    /// # Errors
    /// The account stays closed.
    pub fn open(
        &self,
        account: &str,
        host: Policy,
        extras: &[Extra],
        older: Option<u64>,
    ) -> Result<(), Failed> {
        let policy = effective(&host, extras)?;
        let _opening = lock(&self.opening);
        if self.account(account).is_ok() {
            return Err(Failed::AlreadyOpen);
        }
        let taken = self.store.take(account).map_err(Failed::Unreadable)?;
        let mut state = match taken.state {
            None => State::default(),
            Some(text) => State::read(&text).map_err(Failed::Unreadable)?,
        };
        apply(&mut state, &policy, &self.clock.now(), &Op::Open { older })?;
        let actor = Account {
            id: account.into(),
            owner: taken.owner,
            writer: Mutex::default(),
            inner: Mutex::new(Inner {
                state,
                host,
                policy,
                changing: false,
                unsaved: true,
                live: None,
                serials: 0,
            }),
            ended: Condvar::new(),
        };
        actor.heal(&*self.store).map_err(Failed::NotStored)?;
        self.accounts
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account.into(), Arc::new(actor));
        Ok(())
    }

    /// Another name for an open account: its place on another Machine has a
    /// scope of its own, but one set of holds, limits and numbers. The policy
    /// of the account lists that place. Everything is stored under `account`.
    ///
    /// # Errors
    /// The account is not open, or the name is taken.
    pub fn share(&self, name: &str, account: &str) -> Result<(), Failed> {
        let _opening = lock(&self.opening);
        if self.account(name).is_ok() {
            return Err(Failed::AlreadyOpen);
        }
        let actor = self.account(account)?;
        self.accounts
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.into(), actor);
        Ok(())
    }

    /// Other plugins or settings. What the host said stays. If the crash brake
    /// becomes tighter, that is stored first.
    ///
    /// # Errors
    /// The policy that was there stays. If it could not be stored, the account
    /// is closed until something can.
    pub fn configure(&self, account: &str, extras: &[Extra]) -> Result<(), Failed> {
        let account = self.account(account)?;
        let _writer = lock(&account.writer);
        let (policy, next) = {
            let mut inner = lock(&account.inner);
            let policy = effective(&inner.host, extras)?;
            inner.settle(&self.clock.now());
            let mut next = inner.state.clone();
            see_brake(&mut next, &policy);
            inner.state.brake_unseen = next.brake_unseen;
            inner.changing = true;
            (policy, next)
        };
        let saved = account.save(&*self.store, &next);
        let writing = {
            let mut inner = lock(&account.inner);
            inner.changing = false;
            inner.unsaved = saved.is_err();
            if saved.is_ok() {
                inner.state = next;
                inner.policy = policy;
            }
            inner.wake();
            inner.writing()
        };
        if let Some(writing) = writing {
            aside::aside(|| account.wait_for(writing));
        }
        saved.map_err(Failed::NotStored)
    }

    /// Asks for one attempt. It is stored as one that may have left before the
    /// lease is given. One attempt of an account leaves at a time.
    ///
    /// # Errors
    /// Nothing left, and nothing will under this number.
    pub fn admit(&self, account: &str, attempt: &Attempt) -> Result<Lease<S, C>, Refusal> {
        let actor = self.account(account)?;
        let op = Op::Admit {
            attempt: attempt.clone(),
        };
        match actor.change(&*self.store, &*self.clock, &op) {
            Ok((_, serial)) => Ok(Lease {
                account: actor,
                store: Arc::clone(&self.store),
                clock: Arc::clone(&self.clock),
                attempt: attempt.clone(),
                serial,
            }),
            Err(Failed::Refused(refusal)) => Err(refusal),
            Err(_) => Err(Reason::NotStored.into()),
        }
    }

    /// What became of exactly this attempt. Any other stays as it is.
    ///
    /// # Errors
    /// Report it again; [`Reason::Leaving`]: when its send is over.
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

    /// `number` names the handover. A new one has a higher number than any
    /// before, so one that is over never comes again.
    ///
    /// # Errors
    /// The step was not taken. Every step can be repeated.
    pub fn handover(&self, account: &str, number: u64, step: Step) -> Result<Answer, Failed> {
        self.change(account, &Op::Handover { number, step })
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
    /// While something of the account leaves it is refused with
    /// [`Reason::Leaving`]; ask again.
    ///
    /// # Errors
    /// They stay used.
    pub fn refill(&self, account: &str, session: Option<&str>, by: By) -> Result<Answer, Failed> {
        let session = session.map(Into::into);
        self.change(account, &Op::Refill { session, by })
    }

    /// A person looked at the crashes, after the brake became tighter or after
    /// a restart that cannot tell its boot from the last one.
    ///
    /// # Errors
    /// Nothing leaves without a person.
    pub fn brake_seen(&self, account: &str, by: By) -> Result<Answer, Failed> {
        self.change(account, &Op::BrakeSeen { by })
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
    /// If it is not stored, the account recovers all the same.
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
            let own = accounts.iter().filter(|(name, it)| **name == it.id);
            own.map(|(_, it)| it.clone()).collect()
        };
        let mut closed = Ok(());
        for account in accounts {
            let told = account.change(&*self.store, &*self.clock, &Op::Close);
            closed = closed.and(told.map(|_| ()));
        }
        closed
    }

    /// The state as it is now, to show it. It changes nothing. A hold whose
    /// time is over is not in it, or whoever looks before asking would wait
    /// for good. The next change stores that.
    ///
    /// # Errors
    /// The account is not open.
    pub fn state(&self, account: &str) -> Result<State, Refusal> {
        let account = self.account(account)?;
        let now = self.clock.now();
        let mut state = lock(&account.inner).settled(&now);
        let over = over(&state, &now);
        state.holds.retain(|hold| !over.contains(&hold.id));
        Ok(state)
    }

    /// Runs `send` only while the account has no hold. A hold that arrives
    /// meanwhile counts after it, never between the look and the send. `send`
    /// must not wait and must not ask this authority. It returns its failure:
    /// whoever recovers the account needs the same lock.
    ///
    /// # Errors
    /// The account is not open.
    pub fn unheld<T>(&self, account: &str, send: impl FnOnce() -> T) -> Result<Option<T>, Refusal> {
        self.observe_unheld(account, |_| send())
    }

    /// As unheld, but also expose admission and login state under the same lock.
    /// The callback must not wait or re-enter the authority.
    pub fn observe_unheld<T>(
        &self,
        account: &str,
        send: impl FnOnce(&State) -> T,
    ) -> Result<Option<T>, Refusal> {
        self.observe_past(account, |_| false, send)
    }

    /// As observe_unheld, but a hold that `passes` does not stop `send`.
    /// `passes` must not wait or re-enter the authority either.
    ///
    /// # Errors
    /// The account is not open.
    pub fn observe_past<T>(
        &self,
        account: &str,
        passes: impl Fn(&crate::Hold) -> bool,
        send: impl FnOnce(&State) -> T,
    ) -> Result<Option<T>, Refusal> {
        let account = self.account(account)?;
        let now = self.clock.now();
        let inner = lock(&account.inner);
        let state = inner.settled(&now);
        let over = over(&state, &now);
        // A change that is being stored may be a hold.
        let stops = |hold: &crate::Hold| !over.contains(&hold.id) && !passes(hold);
        let held = inner.changing || state.holds.iter().any(stops);
        Ok((!held).then(|| send(&state)))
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
pub struct Lease<S: Store, C: Clock> {
    account: Arc<Account>,
    store: Arc<S>,
    clock: Arc<C>,
    attempt: Attempt,
    serial: u64,
}

impl<S: Store, C: Clock> fmt::Debug for Lease<S, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lease")
            .field("attempt", &self.attempt)
            .finish_non_exhaustive()
    }
}

type Polled<T> = Poll<Result<T, Sent>>;

impl<S: Store, C: Clock> Lease<S, C> {
    #[must_use]
    pub fn attempt(&self) -> &Attempt {
        &self.attempt
    }

    /// Writes `frame` once. Each time before the first byte `gate` is asked,
    /// then every rule of the account, then whether this authority still has
    /// it, and then the stream, without a wait in between.
    ///
    /// `gate` is the caller's own last look: worker, connection, a pause of
    /// the session. What it returns is kept until the stream has answered, so
    /// it may hold a lock. It must not wait or call the authority.
    ///
    /// Dropping this future before the first byte proves that nothing left;
    /// after it the outcome is unknown. Once `lease_ms` or `write_ms` is over
    /// it writes no more, and the next change goes on without it. A stream
    /// that takes nothing wakes nobody, so the caller sets a timer as well and
    /// drops the future.
    pub async fn send<W, G, H>(self, stream: &mut W, frame: &[u8], mut gate: G) -> Sent
    where
        W: Stream + ?Sized,
        G: FnMut() -> Option<H>,
    {
        let mut wrote = 0;
        poll_fn(|cx| {
            loop {
                let step = if wrote == 0 {
                    self.first(cx, stream, frame, &mut gate)
                } else {
                    self.next(cx, stream, &frame[wrote..])
                };
                match step {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(sent)) => return Poll::Ready(sent),
                    Poll::Ready(Ok(more)) => wrote += more,
                }
                if wrote == frame.len() {
                    self.end(End::Written);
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
    ) -> Polled<usize> {
        let refuse = |why: Refusal| {
            self.end(End::NotWritten);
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
        let Inner {
            state,
            policy,
            changing,
            unsaved,
            live,
            ..
        } = &mut *inner;
        let live = live.as_mut();
        let Some(live) = live.filter(|it| it.serial == self.serial && it.phase == Phase::Admitted)
        else {
            drop(inner);
            return refuse(Reason::Expired.into());
        };
        live.waker = Some(cx.waker().clone());
        if *changing {
            return Poll::Pending;
        }
        let now = self.clock.now();
        let looked = if *unsaved {
            Err(Reason::NotStored.into())
        } else {
            look(state, policy, &now, &self.attempt)
        };
        if let Err(why) = looked {
            drop(inner);
            return refuse(why);
        }
        let mut polled = Poll::Pending;
        let owned = self
            .store
            .while_owned(&self.account.id, self.account.owner, &mut || {
                // From here on a panic of the stream leaves "unknown".
                live.phase = Phase::Writing;
                live.first_byte = Some(state.stamp(&now));
                polled = stream.poll_write(cx, frame);
                if polled.is_pending() {
                    live.phase = Phase::Admitted;
                    live.first_byte = None;
                }
            });
        drop(inner);
        if !owned {
            return refuse(Reason::Replaced.into());
        }
        self.taken(polled, frame.len())
    }

    fn next<W: Stream + ?Sized>(
        &self,
        cx: &mut Context<'_>,
        stream: &mut W,
        rest: &[u8],
    ) -> Polled<usize> {
        let mut inner = lock(&self.account.inner);
        inner.settle(&self.clock.now());
        let live = inner
            .live(self.serial)
            .filter(|live| live.phase == Phase::Writing);
        let mut polled = None;
        if let Some(live) = live {
            live.waker = Some(cx.waker().clone());
            self.store
                .while_owned(&self.account.id, self.account.owner, &mut || {
                    polled = Some(stream.poll_write(cx, rest));
                });
        }
        drop(inner);
        let Some(polled) = polled else {
            self.end(End::Unknown);
            let why = "the account changed, or the time was over";
            return Poll::Ready(Err(Sent::Unknown(why.into())));
        };
        self.taken(polled, rest.len())
    }

    fn taken(&self, polled: Poll<io::Result<usize>>, most: usize) -> Polled<usize> {
        let why = match polled {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Ok(count)) if count > 0 && count <= most => return Poll::Ready(Ok(count)),
            Poll::Ready(Ok(_)) => "the stream took no byte".into(),
            Poll::Ready(Err(error)) => error.to_string(),
        };
        self.end(End::Unknown);
        Poll::Ready(Err(Sent::Unknown(why)))
    }

    /// The first end counts.
    fn end(&self, end: End) {
        let mut inner = lock(&self.account.inner);
        if let Some(live) = inner.live(self.serial)
            && !matches!(live.phase, Phase::Ended(_))
        {
            live.phase = Phase::Ended(end);
            live.waker = None;
        }
        self.account.ended.notify_all();
    }
}

impl<S: Store, C: Clock> Drop for Lease<S, C> {
    fn drop(&mut self) {
        let writing = lock(&self.account.inner).writing() == Some(self.serial);
        self.end(if writing {
            End::Unknown
        } else {
            End::NotWritten
        });
    }
}
