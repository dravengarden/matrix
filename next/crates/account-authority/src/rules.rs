//! The decisions, without files, clocks or locks.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::policy::{LONGEST_MS, Lift, Place, Points, Policy, SignalRule};
use crate::state::{
    Attempt, Brake, By, Carried, CarriedSession, Charge, End, Entry, Hold, Kind, Leaving, Login,
    Now, Owner, Report, Reported, Round, Session, Signal, SignedIn, Stage, Stamp, State, Step,
    Used,
};

const HOUR_MS: u64 = 60 * 60 * 1000;
/// The largest whole number that every reader of the stored text keeps.
const LARGEST: u64 = (1 << 53) - 1;
const MOST_HOLDS: usize = 256;
const MOST_ITEMS: usize = 10_000;
const MOST_CRASHES: usize = 16;

/// Something that happens to an account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// The service starts to use the account. `older`: the stored state may
    /// not be the last one, and all numbers up to this one may have been used.
    Open {
        older: Option<u64>,
    },
    /// The service was asked to stop.
    Close,
    Admit {
        attempt: Attempt,
    },
    /// The write of the admitted attempt is over.
    Left {
        end: End,
    },
    Report {
        report: Report,
    },
    Signal {
        signal: Signal,
    },
    /// Somebody closes the account.
    Hold {
        reason: String,
    },
    /// Somebody lifts the hold that he has seen.
    Release {
        hold: u64,
        by: By,
    },
    /// Somebody gives the points back, of one session or of the account.
    Refill {
        session: Option<String>,
        by: By,
    },
    /// Somebody looked at the crashes after the brake became tighter, or after
    /// a restart that cannot tell its boot from the last one.
    BrakeSeen {
        by: By,
    },
    /// Somebody looked at an unclear question beside a turn.
    AsideSeen {
        by: By,
    },
    LoggedIn {
        login: Login,
    },
    LoggedOut {
        machine: String,
    },
    /// What the outside says about the account. `None`: not known.
    Admission {
        granted: Option<bool>,
    },
    /// A Machine connected, or a session is not cut off any more.
    Recover,
    Handover {
        number: u64,
        step: Step,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Done,
    /// It was so before. Nothing changed.
    Same,
    /// No open attempt is this one. Nothing changed.
    NoMatch,
    /// It speaks of a sign-in that was replaced. Nothing changed.
    Late,
    /// The policy does not list this signal, and says that it holds nothing.
    Unlisted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reason {
    Owner {
        owner: Owner,
    },
    Held {
        hold: String,
    },
    CrashLoop,
    Closed,
    /// `known`: the answer is no. Otherwise there is no answer.
    NotAdmitted {
        known: bool,
    },
    Place,
    Login,
    ConfirmNeeded,
    /// This number was used, or a higher one for the same session.
    Repeated,
    /// Something of this session is open, or still runs.
    Open,
    /// The worker with this number does not run for this sign-in and place.
    Worker,
    /// Another attempt of the account is leaving just now, or this one is.
    Leaving,
    /// The start waits for its turn.
    Pace,
    StartsPerHour,
    SessionsAtOnce,
    TurnsAtOnce,
    SessionsKept,
    /// The points for what no person sends are used up.
    Spent,
    /// Only something from a person lets the session go on.
    PersonNeeded,
    AsideLimit,
    AsideUnclear,
    /// The lease is over.
    Expired,
    /// The caller's own last look said no.
    Caller,
    /// Another authority has the account now.
    Replaced,
    /// The state could not be stored, so it is not certain.
    NotStored,
    NotOpen,
    /// This step of the handover does not follow the last one.
    Order,
    Invalid {
        field: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    pub why: Reason,
    /// Asking earlier makes no sense. `None`: time alone changes nothing.
    pub again_ms: Option<u64>,
}

impl From<Reason> for Refusal {
    fn from(why: Reason) -> Self {
        Self {
            why,
            again_ms: None,
        }
    }
}

fn wait(why: Reason, ms: u64) -> Refusal {
    Refusal {
        why,
        again_ms: Some(ms),
    }
}

fn invalid(field: &str) -> Refusal {
    Reason::Invalid {
        field: field.into(),
    }
    .into()
}

fn text(field: &str, value: &str) -> Result<(), Refusal> {
    if value.is_empty() || value.len() > 256 {
        return Err(invalid(field));
    }
    Ok(())
}

fn person(by: By) -> Result<(), Refusal> {
    if by == By::Person {
        Ok(())
    } else {
        Err(Reason::PersonNeeded.into())
    }
}

/// What `op` makes of `state`. After a refusal only the passing of time shows
/// in it, and who waited.
///
/// # Errors
/// The operation is refused.
pub fn apply(state: &mut State, policy: &Policy, now: &Now, op: &Op) -> Result<Answer, Refusal> {
    if !matches!(op, Op::Open { .. }) {
        if state.opened.is_none() {
            return Err(Reason::NotOpen.into());
        }
        pass(state, policy, now);
    }
    match op {
        Op::Open { older } => open(state, policy, now, *older),
        Op::Close => {
            state.closed = true;
            Ok(Answer::Done)
        }
        Op::Admit { attempt } => admit(state, policy, now, attempt),
        Op::Left { end } => {
            let stamp = state.stamp(now);
            left(state, now, *end, Some(stamp));
            Ok(Answer::Done)
        }
        Op::Report { report } => report_of(state, now, report),
        Op::Signal { signal } => signal_of(state, policy, now, signal),
        Op::Hold { reason } => {
            text("reason", reason)?;
            add_hold(state, now, person_hold(reason));
            Ok(Answer::Done)
        }
        Op::Release { hold, by } => {
            person(*by)?;
            let Some(at) = state.holds.iter().position(|it| it.id == *hold) else {
                return Ok(Answer::NoMatch);
            };
            if state.holds[at].lift == Lift::Login {
                return Err(Reason::Login.into());
            }
            state.holds.remove(at);
            recover(state, now);
            Ok(Answer::Done)
        }
        Op::Refill { session, by } => {
            person(*by)?;
            if state.leaving.is_some() {
                // Its end would take the points away again.
                return Err(wait(Reason::Leaving, 1));
            }
            let used = match session {
                None => &mut state.used,
                Some(id) => match state.sessions.get_mut(id) {
                    None => return Ok(Answer::NoMatch),
                    Some(session) => &mut session.used,
                },
            };
            *used = Used::default();
            recover(state, now);
            Ok(Answer::Done)
        }
        Op::BrakeSeen { by } => {
            person(*by)?;
            state.brake_unseen = false;
            Ok(Answer::Done)
        }
        Op::AsideSeen { by } => {
            person(*by)?;
            state.aside_unclear = false;
            Ok(Answer::Done)
        }
        Op::LoggedIn { login } => logged_in(state, policy, now, login),
        Op::LoggedOut { machine } => {
            let Some(login) = state.logins.get_mut(machine) else {
                return Ok(Answer::NoMatch);
            };
            login.usable = false;
            // What was imported named this sign-in. See `State::returned`.
            if state
                .imported
                .as_ref()
                .is_some_and(|it| it.machine == *machine)
            {
                state.imported = None;
                state.import_gate = None;
            }
            Ok(Answer::Done)
        }
        Op::Admission { granted } => {
            // Opening the database clears transient admission. Only an explicit
            // withdrawal seals the import, including across another restart.
            use crate::ImportGate::{Open, Prepared, Sealed};
            if state.imported.is_some() {
                match (state.import_gate, *granted) {
                    (Some(Prepared | Open), Some(true)) => state.import_gate = Some(Open),
                    (Some(Open), _) => state.import_gate = Some(Sealed),
                    (None | Some(Sealed), Some(true)) => return Err(Reason::Order.into()),
                    _ => {}
                }
            }
            if *granted == Some(true) && state.admitted != Some(true) {
                recover(state, now);
            }
            state.admitted = *granted;
            Ok(Answer::Done)
        }
        Op::Recover => {
            recover(state, now);
            Ok(Answer::Done)
        }
        Op::Handover { number, step } => {
            // Whole or not at all.
            let mut next = state.clone();
            let answer = handover(&mut next, policy, now, *number, step)?;
            *state = next;
            Ok(answer)
        }
    }
}

/// The holds whose time is over.
pub(crate) fn over(state: &State, now: &Now) -> BTreeSet<u64> {
    let ended = |hold: &&Hold| {
        if hold.lift != Lift::Time {
            return false;
        }
        let same_clock = hold.since.run == state.run
            || (hold.since.boot.is_some() && hold.since.boot == now.boot);
        if same_clock {
            now.up_ms.saturating_sub(hold.since.up_ms) >= hold.for_ms
        } else {
            now.day_ms >= hold.until_day_ms
        }
    };
    let gone = state.holds.iter().filter(ended);
    gone.map(|hold| hold.id).collect()
}

/// What changes by itself: holds that end, a crash loop that is over.
fn pass(state: &mut State, policy: &Policy, now: &Now) {
    let gone = over(state, now);
    if !gone.is_empty() {
        state.holds.retain(|hold| !gone.contains(&hold.id));
        recover(state, now);
    }
    state.lasted_ms = state.lasted_ms.max(state.open_for(now));
    see_brake(state, policy);
    if state.looping && !in_loop(state, policy, now) {
        state.looping = false;
        recover(state, now);
    }
    if let Some(round) = &state.round
        && state.since(&round.wanted, now) >= policy.recovered_ms
        && state.open_for(now) >= policy.recovered_ms
    {
        state.round = None;
    }
}

/// Every session takes a turn again.
fn recover(state: &mut State, now: &Now) {
    if let Some(leaving) = &mut state.leaving {
        leaving.before_round = true;
    }
    state.round = Some(Round {
        wanted: state.stamp(now),
        had: BTreeSet::new(),
    });
}

fn in_loop(state: &State, policy: &Policy, now: &Now) -> bool {
    state.looping && state.open_for(now) < policy.brake_window_ms
}

/// Old crashes were forgotten by the brake of then.
fn brake_unseen(state: &State, policy: &Policy) -> bool {
    let tighter =
        |it: Brake| policy.brake_crashes < it.crashes || policy.brake_window_ms > it.window_ms;
    state.brake_unseen || state.brake.is_some_and(tighter)
}

pub(crate) fn see_brake(state: &mut State, policy: &Policy) {
    state.brake_unseen = brake_unseen(state, policy);
    state.brake = Some(Brake {
        crashes: policy.brake_crashes,
        window_ms: policy.brake_window_ms,
    });
}

fn open(
    state: &mut State,
    policy: &Policy,
    now: &Now,
    older: Option<u64>,
) -> Result<Answer, Refusal> {
    if older.is_some_and(|number| number > LARGEST) {
        return Err(invalid("older"));
    }
    let first = state.opened.is_none();
    state.run += 1;
    let stamp = state.stamp(now);
    if state.lasted_ms >= policy.brake_window_ms {
        state.crashes.clear();
        state.looping = false;
    }
    state.lasted_ms = 0;
    see_brake(state, policy);
    state.brake_unseen |= !first && now.boot.is_none();
    if !first && !state.closed {
        // Times of another boot cannot be compared, so they count.
        state.crashes.retain(|at| {
            at.boot.is_none()
                || at.boot != now.boot
                || now.up_ms.saturating_sub(at.up_ms) < policy.brake_window_ms
        });
        state.crashes.push(stamp.clone());
        if state.crashes.len() > MOST_CRASHES {
            state.crashes.remove(0);
        }
        state.looping |= state.crashes.len() >= policy.brake_crashes as usize;
    }
    state.opened = Some(stamp);
    state.closed = false;
    // It has to be told again: what was true may have changed meanwhile.
    state.admitted = None;
    // Whether and when it left was known only to the process before.
    left(state, now, End::Unknown, None);
    if let Some(number) = older {
        lose(state, now, number);
    }
    recover(state, now);
    Ok(Answer::Done)
}

/// The state is an older copy: whatever may have changed since is unknown.
fn lose(state: &mut State, now: &Now, number: u64) {
    state.owner = Owner::Unknown;
    state.steps.clear();
    state.imported = None;
    state.import_gate = None;
    state.handover = state.handover.max(number);
    state.floor = state.floor.max(number);
    state.lost = state.lost.max(number);
    // A late answer to a lost hold ends no other.
    state.next_hold = state.next_hold.max(number + 1);
    state.all_anew = true;
    for login in state.logins.values_mut() {
        login.usable = false;
    }
    for session in state.sessions.values_mut() {
        session.last = session.last.max(number);
        for kind in Kind::ALL {
            if let Some(entry) = session.slot(kind) {
                entry.stage = Stage::Unknown;
            }
        }
    }
    spend_all(state);
    add_hold(state, now, person_hold("older_copy"));
}

fn spend_all(state: &mut State) {
    state.used.spent = true;
    state.strangers = true;
    for session in state.sessions.values_mut() {
        session.used.spent = true;
    }
}

/// What has to be true for everything that leaves, at every look.
fn standing(state: &State, policy: &Policy, attempt: &Attempt) -> Result<(), Refusal> {
    if state.closed {
        return Err(Reason::Closed.into());
    }
    if state.owner != Owner::New {
        return Err(Reason::Owner { owner: state.owner }.into());
    }
    if let Some(hold) = state.hold_for(attempt.groups.as_ref()) {
        let hold = hold.reason.clone();
        return Err(Reason::Held { hold }.into());
    }
    if !policy.places.contains(&attempt.place) {
        return Err(Reason::Place.into());
    }
    if policy.confirm_needed {
        return Err(Reason::ConfirmNeeded.into());
    }
    if policy.admission_needed && state.admitted != Some(true) {
        let known = state.admitted.is_some();
        return Err(Reason::NotAdmitted { known }.into());
    }
    let login = state.logins.get(&attempt.place.machine);
    if state.all_anew || !login.is_some_and(|it| it.usable && it.generation == attempt.login) {
        return Err(Reason::Login.into());
    }
    Ok(())
}

fn valid(attempt: &Attempt) -> Result<(), Refusal> {
    text("id", &attempt.id)?;
    text("session", &attempt.session)?;
    if attempt.number == 0 || attempt.number > LARGEST {
        return Err(invalid("number"));
    }
    if (attempt.kind == Kind::Start) != attempt.worker.is_none() {
        return Err(invalid("worker"));
    }
    if attempt
        .groups
        .as_ref()
        .is_some_and(|groups| groups.is_empty() || groups.len() > 64)
    {
        return Err(invalid("groups"));
    }
    Ok(())
}

fn admit(
    state: &mut State,
    policy: &Policy,
    now: &Now,
    attempt: &Attempt,
) -> Result<Answer, Refusal> {
    if let Err(refusal) = valid(attempt)
        .and_then(|()| unused(state, attempt))
        .and_then(|()| may_leave(state, policy, now, attempt))
    {
        // It waits, for whatever reason: a recovery goes on.
        let stamp = state.stamp(now);
        if let Some(round) = &mut state.round {
            round.wanted = stamp.clone();
        }
        let waits = matches!(refusal.why, Reason::Pace | Reason::Leaving);
        if waits && attempt.by != By::Unasked {
            state.waited = Some(stamp);
        }
        return Err(refusal);
    }
    make_room(state, policy, now, &attempt.session)?;
    let spent = state.strangers && !state.sessions.contains_key(&attempt.session);
    let session = state.session(&attempt.session);
    session.used.spent |= spent;
    session.last = attempt.number;
    let used = session.used.clone();
    let charge = uses_points(attempt).then(|| Charge {
        session: use_point(state, now, policy.alone.session, used),
        account: use_point(state, now, policy.alone.account, state.used.clone()),
    });
    state.leaving = Some(Leaving {
        attempt: attempt.clone(),
        at: state.stamp(now),
        before_round: false,
        charge,
    });
    Ok(Answer::Done)
}

/// The write of the admitted attempt is over. Only now it counts, as of its
/// first byte. If nobody knows when that was, it counts as of now.
pub(crate) fn left(state: &mut State, now: &Now, end: End, first_byte: Option<Stamp>) {
    let Some(leaving) = state.leaving.take() else {
        return;
    };
    let attempt = leaving.attempt;
    let at = first_byte.unwrap_or_else(|| state.stamp(now));
    let stage = match end {
        End::NotWritten => return,
        End::Written => Stage::Sent,
        End::Unknown => Stage::Unknown,
    };
    let run = state.run;
    let Some(session) = state.sessions.get_mut(&attempt.session) else {
        return;
    };
    if attempt.by == By::Unasked && attempt.kind == Kind::Turn {
        session.unasked = session.unasked.saturating_add(1);
    }
    if attempt.by == By::Person && attempt.kind == Kind::Start {
        session.person_run = Some(run);
    }
    *session.slot(attempt.kind) = Some(Entry {
        attempt: attempt.clone(),
        stage,
    });
    if let Some(charge) = leaving.charge {
        // Nothing comes back before it has left.
        let as_of = |used| Used {
            at: Some(at.clone()),
            ..used
        };
        session.used = as_of(charge.session);
        state.used = as_of(charge.account);
    }
    if paced(state, &attempt) {
        state.last_start = Some(at.clone());
        if !leaving.before_round
            && let Some(round) = &mut state.round
        {
            round.had.insert(attempt.session.clone());
        }
    }
    if attempt.by == By::Unasked {
        state.last_unasked = Some(at.clone());
    }
    if attempt.kind == Kind::Start {
        state.starts = recent(state, now, &state.starts);
        state.starts.push(at);
    } else if attempt.kind == Kind::Aside {
        state.asides = recent(state, now, &state.asides);
        state.asides.push(at);
    }
}

fn uses_points(attempt: &Attempt) -> bool {
    attempt.by != By::Person && attempt.kind != Kind::Start
}

/// Its number was not used before.
fn unused(state: &State, attempt: &Attempt) -> Result<(), Refusal> {
    let session = state.sessions.get(&attempt.session);
    if attempt.number <= session.map_or(state.floor, |session| session.last) {
        return Err(Reason::Repeated.into());
    }
    Ok(())
}

/// Every rule. It is asked for the admission and again before the first byte.
fn may_leave(state: &State, policy: &Policy, now: &Now, attempt: &Attempt) -> Result<(), Refusal> {
    if state
        .leaving
        .as_ref()
        .is_some_and(|it| it.attempt != *attempt)
    {
        return Err(wait(Reason::Leaving, 1));
    }
    standing(state, policy, attempt)?;
    let known = state.sessions.get(&attempt.session);
    let none = Session::default();
    let session = known.unwrap_or(&none);
    fits(session, attempt)?;
    crash_loop(state, policy, now, session, attempt)?;
    if attempt.by != By::Person {
        alone(state, policy, now, known, attempt)?;
    }
    if attempt.kind == Kind::Aside {
        aside(state, policy, now, attempt)?;
    }
    limits(state, policy, now, attempt)?;
    pace(state, policy, now, attempt)
}

/// What the session already has, or needs to have.
fn fits(session: &Session, attempt: &Attempt) -> Result<(), Refusal> {
    if !session.carried.is_empty() {
        return Err(Reason::Open.into());
    }
    if attempt.kind == Kind::Start {
        return if session.idle() {
            Ok(())
        } else {
            Err(Reason::Open.into())
        };
    }
    let worker = session.start.as_ref().filter(|start| {
        start.stage == Stage::Began
            && Some(start.attempt.number) == attempt.worker
            && start.attempt.login == attempt.login
            && start.attempt.place == attempt.place
    });
    if worker.is_none() {
        return Err(Reason::Worker.into());
    }
    if session.entry(attempt.kind).is_some() {
        return Err(Reason::Open.into());
    }
    let runs = session
        .turn
        .as_ref()
        .is_some_and(|turn| turn.stage == Stage::Began);
    if attempt.kind == Kind::More && !runs {
        return Err(Reason::Worker.into());
    }
    if attempt.kind == Kind::Turn && session.more.is_some() {
        return Err(Reason::Open.into());
    }
    Ok(())
}

fn crash_loop(
    state: &State,
    policy: &Policy,
    now: &Now,
    session: &Session,
    attempt: &Attempt,
) -> Result<(), Refusal> {
    if attempt.by != By::Person && brake_unseen(state, policy) {
        return Err(Reason::CrashLoop.into());
    }
    if !in_loop(state, policy, now) {
        return Ok(());
    }
    let passes = match (attempt.kind, attempt.by) {
        (Kind::Start, By::Person) => {
            policy.brake_lets_person && session.person_run != Some(state.run)
        }
        (Kind::Start, _) | (_, By::Unasked) => false,
        (_, By::Person | By::Program) => true,
    };
    if passes {
        return Ok(());
    }
    let rest = policy.brake_window_ms.saturating_sub(state.open_for(now));
    Err(wait(Reason::CrashLoop, rest))
}

/// The limits of what no person sends.
fn alone(
    state: &State,
    policy: &Policy,
    now: &Now,
    known: Option<&Session>,
    attempt: &Attempt,
) -> Result<(), Refusal> {
    let limits = &policy.alone;
    if attempt.kind == Kind::Aside {
        return Err(Reason::PersonNeeded.into());
    }
    if known.is_some_and(|it| it.failed > limits.restarts) {
        return Err(Reason::PersonNeeded.into());
    }
    if attempt.by == By::Unasked
        && attempt.kind == Kind::Turn
        && known.map_or(0, |it| it.unasked) >= limits.unasked_in_row
    {
        return Err(Reason::PersonNeeded.into());
    }
    if uses_points(attempt) {
        let spent = known.map_or(state.strangers, |it| {
            !has_point(state, now, limits.session, &it.used)
        });
        if spent || !has_point(state, now, limits.account, &state.used) {
            return Err(Reason::Spent.into());
        }
    }
    Ok(())
}

fn debt(state: &State, now: &Now, used: &Used) -> u64 {
    let passed = used.at.as_ref().map_or(0, |at| state.since(at, now));
    used.ms.saturating_sub(passed)
}

fn has_point(state: &State, now: &Now, points: Points, used: &Used) -> bool {
    let all = u64::from(points.full).saturating_mul(points.back_ms);
    !used.spent && debt(state, now, used).saturating_add(points.back_ms) <= all
}

fn use_point(state: &State, now: &Now, points: Points, mut used: Used) -> Used {
    used.ms = debt(state, now, &used).saturating_add(points.back_ms);
    used.at = Some(state.stamp(now));
    // Kept now, so that no later time or restart forgets it.
    used.spent |= !has_point(state, now, points, &used);
    used
}

fn aside(state: &State, policy: &Policy, now: &Now, attempt: &Attempt) -> Result<(), Refusal> {
    if state.aside_unclear {
        return Err(Reason::AsideUnclear.into());
    }
    let limits = policy.aside;
    let busy = state
        .sessions
        .iter()
        .any(|(id, it)| *id != attempt.session && it.aside.is_some());
    if busy {
        return Err(Reason::AsideLimit.into());
    }
    let rest =
        |at: Option<&Stamp>, ms: u64| at.map_or(0, |at| ms.saturating_sub(state.since(at, now)));
    let asked = recent(state, now, &state.asides);
    let mut ms = rest(asked.last(), limits.gap_ms)
        .max(rest(state.aside_failed.as_ref(), limits.after_failure_ms));
    if asked.len() >= limits.per_hour as usize {
        ms = ms.max(rest(asked.first(), HOUR_MS)).max(1);
    }
    if ms > 0 {
        return Err(wait(Reason::AsideLimit, ms));
    }
    Ok(())
}

fn recent(state: &State, now: &Now, all: &[Stamp]) -> Vec<Stamp> {
    all.iter()
        .filter(|at| state.since(at, now) < HOUR_MS)
        .cloned()
        .collect()
}

/// Only a person may use the final starts of an hour.
pub const KEPT_FOR_PEOPLE: u32 = 5;

fn limits(state: &State, policy: &Policy, now: &Now, attempt: &Attempt) -> Result<(), Refusal> {
    let limits = policy.limits;
    let count = |kind: Kind| {
        let all = state.sessions.values();
        all.filter(|session| session.entry(kind).is_some()).count()
    };
    match attempt.kind {
        Kind::Start => {
            if count(Kind::Start) >= limits.sessions_at_once as usize {
                return Err(Reason::SessionsAtOnce.into());
            }
            let starts = recent(state, now, &state.starts);
            let mut most = limits.starts_per_hour;
            if attempt.by != By::Person {
                most = most.saturating_sub(KEPT_FOR_PEOPLE);
            }
            if let Some(over) = starts.len().checked_sub(most as usize) {
                // There is room again when the last one that is over has aged.
                let first = starts.get(over).map_or(0, |at| state.since(at, now));
                return Err(wait(Reason::StartsPerHour, HOUR_MS.saturating_sub(first)));
            }
        }
        Kind::Turn if count(Kind::Turn) >= limits.turns_at_once as usize => {
            return Err(Reason::TurnsAtOnce.into());
        }
        Kind::Turn | Kind::More | Kind::Aside => {}
    }
    Ok(())
}

/// Every start waits for its turn, and while the account recovers the first
/// turn of each session as well.
fn paced(state: &State, attempt: &Attempt) -> bool {
    let first = |round: &Round| !round.had.contains(&attempt.session);
    attempt.kind == Kind::Start
        || (attempt.kind == Kind::Turn && state.round.as_ref().is_some_and(first))
}

fn pace(state: &State, policy: &Policy, now: &Now, attempt: &Attempt) -> Result<(), Refusal> {
    let since = |at: Option<&Stamp>| at.map_or(u64::MAX, |at| state.since(at, now));
    let last = since(state.last_start.as_ref());
    let mut rest = 0;
    if paced(state, attempt) {
        rest = policy.first_start_ms.saturating_sub(state.open_for(now));
        rest = rest.max(policy.start_gap_ms.saturating_sub(last));
        if attempt.by != By::Person && state.round.is_some() {
            rest = rest.max(policy.alone.recovery_gap_ms.saturating_sub(last));
        }
    }
    if attempt.by == By::Unasked {
        let gap = policy.alone.unasked_gap_ms;
        rest = rest.max(gap.saturating_sub(since(state.last_unasked.as_ref())));
        // Who was asked for goes first. One that still waits asks again soon.
        let asked = policy.start_gap_ms.saturating_mul(2);
        rest = rest.max(asked.saturating_sub(since(state.waited.as_ref())));
    }
    if rest > 0 {
        return Err(wait(Reason::Pace, rest));
    }
    Ok(())
}

/// Forgets the idle session with the lowest number if there are too many.
fn make_room(state: &mut State, policy: &Policy, now: &Now, id: &str) -> Result<(), Refusal> {
    if state.sessions.contains_key(id) {
        return Ok(());
    }
    // Who used up the one start of a loop is not forgotten in it.
    let once = in_loop(state, policy, now).then_some(state.run);
    while state.sessions.len() >= policy.limits.sessions_kept as usize {
        let oldest = state
            .sessions
            .iter()
            .filter(|(_, it)| {
                it.idle()
                    && it.failed == 0
                    && it.unasked == 0
                    && !it.used.spent
                    && (once.is_none() || it.person_run != once)
                    && debt(state, now, &it.used) == 0
            })
            .min_by_key(|(_, it)| it.last)
            .map(|(id, it)| (id.clone(), it.last));
        let Some((oldest, last)) = oldest else {
            return Err(Reason::SessionsKept.into());
        };
        state.sessions.remove(&oldest);
        state.floor = state.floor.max(last);
    }
    Ok(())
}

/// The last look, directly before the first byte of the admitted attempt.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn look(
    state: &State,
    policy: &Policy,
    now: &Now,
    attempt: &Attempt,
) -> Result<(), Refusal> {
    let leaving = state.leaving.as_ref().filter(|it| it.attempt == *attempt);
    let leaving = leaving.ok_or(Reason::Expired)?;
    if leaving.at.run != state.run || state.since(&leaving.at, now) >= policy.lease_ms {
        return Err(Reason::Expired.into());
    }
    may_leave(state, policy, now, attempt)
}

fn report_of(state: &mut State, now: &Now, report: &Report) -> Result<Answer, Refusal> {
    let own = |it: &Leaving| {
        it.attempt.session == report.session
            && it.attempt.number == report.number
            && it.attempt.id == report.id
    };
    if state.leaving.as_ref().is_some_and(own) {
        // While it is leaving only the one who writes knows.
        return Err(wait(Reason::Leaving, 1));
    }
    let stamp = state.stamp(now);
    let Some(session) = state.sessions.get_mut(&report.session) else {
        return Ok(Answer::NoMatch);
    };
    if report.number == 0 {
        // Of the old owner. Only an end settles it.
        let ended = report.what == Reported::Ended && session.carried.remove(&report.id);
        return Ok(if ended { Answer::Done } else { Answer::NoMatch });
    }
    let kind = Kind::ALL.into_iter().find(|kind| {
        session.entry(*kind).is_some_and(|entry| {
            entry.attempt.number == report.number && entry.attempt.id == report.id
        })
    });
    let Some(kind) = kind else {
        return Ok(Answer::NoMatch);
    };
    let mut person = false;
    let slot = session.slot(kind);
    let stage = slot.as_ref().map(|entry| entry.stage);
    match (report.what, stage) {
        (Reported::Began, Some(Stage::Began)) => return Ok(Answer::Same),
        (Reported::Began, _) => {
            if slot.as_ref().is_some_and(|it| it.attempt.by == By::Person) {
                person = true;
            }
            if kind == Kind::More {
                *slot = None;
            } else if let Some(entry) = slot {
                entry.stage = Stage::Began;
            }
        }
        (Reported::NotWritten, Some(Stage::Began)) => {
            return Ok(Answer::NoMatch);
        }
        (Reported::NotWritten | Reported::Ended, _) => *slot = None,
        (Reported::Failed | Reported::Unclear, _) => {
            *slot = None;
            if kind == Kind::Aside {
                state.aside_failed = Some(stamp);
                state.aside_unclear |= report.what == Reported::Unclear;
            } else {
                session.failed = session.failed.saturating_add(1);
            }
        }
    }
    if person {
        // The worker has it, so the session goes on for a person.
        session.unasked = 0;
        session.failed = 0;
        if state.strangers {
            session.used.spent = false;
        }
    }
    if kind == Kind::Start && session.start.is_none() {
        // What the worker had begun ended with it. The rest stays open.
        for kind in [Kind::Turn, Kind::Aside] {
            let slot = session.slot(kind);
            if slot.as_ref().is_some_and(|it| it.stage == Stage::Began) {
                *slot = None;
            }
        }
    }
    Ok(Answer::Done)
}

struct NewHold {
    reason: String,
    lift: Lift,
    group: Option<String>,
    login: Option<Login>,
    for_ms: u64,
}

fn person_hold(reason: &str) -> NewHold {
    NewHold {
        reason: reason.into(),
        lift: Lift::Person,
        group: None,
        login: None,
        for_ms: 0,
    }
}

/// Adds a hold, or renews the same one. Others stay as they are, and none
/// becomes shorter.
fn add_hold(state: &mut State, now: &Now, mut new: NewHold) {
    let same = |hold: &Hold, new: &NewHold| {
        hold.reason == new.reason
            && hold.lift == new.lift
            && hold.group == new.group
            && hold.login.as_ref().map(|it| &it.machine) == new.login.as_ref().map(|it| &it.machine)
    };
    let find = |state: &State, new: &NewHold| state.holds.iter().position(|it| same(it, new));
    if state.holds.len() >= MOST_HOLDS && find(state, &new).is_none() {
        // This one cannot be kept, so it counts as the worst that it could
        // be: a person has to look, and all Machines have to sign in again.
        new = person_hold("too_many_holds");
        state.all_anew = true;
        for login in state.logins.values_mut() {
            login.usable = false;
        }
    }
    let mut for_ms = new.for_ms;
    let mut until_day_ms = 0;
    if let Some(at) = find(state, &new) {
        let old = state.holds.remove(at);
        let same_clock =
            old.since.run == state.run || (old.since.boot.is_some() && old.since.boot == now.boot);
        let rest = if same_clock {
            let passed = now.up_ms.saturating_sub(old.since.up_ms);
            old.for_ms.saturating_sub(passed)
        } else {
            old.until_day_ms.saturating_sub(now.day_ms)
        };
        for_ms = for_ms.max(rest);
        until_day_ms = old.until_day_ms;
    }
    let hold = Hold {
        id: state.next_hold,
        reason: new.reason,
        lift: new.lift,
        group: new.group,
        login: new.login,
        since: state.stamp(now),
        for_ms,
        until_day_ms: until_day_ms.max(now.day_ms.saturating_add(for_ms)),
    };
    state.next_hold += 1;
    state.holds.push(hold);
}

fn signal_of(
    state: &mut State,
    policy: &Policy,
    now: &Now,
    signal: &Signal,
) -> Result<Answer, Refusal> {
    text("name", &signal.name)?;
    if let Some(group) = &signal.group {
        text("group", group)?;
    }
    let Some(rules) = policy.signals.get(&signal.name) else {
        if policy.unlisted_signal_holds {
            hold_by(state, policy, now, signal, &SignalRule::unlisted());
            return Ok(Answer::Done);
        }
        return Ok(Answer::Unlisted);
    };
    let mut answer = Answer::Late;
    for rule in rules {
        if hold_by(state, policy, now, signal, rule) {
            answer = Answer::Done;
        }
    }
    Ok(answer)
}

/// The hold of one rule. `false`: it was about a sign-in that was replaced.
fn hold_by(
    state: &mut State,
    policy: &Policy,
    now: &Now,
    signal: &Signal,
    rule: &SignalRule,
) -> bool {
    let mut new = person_hold(&rule.reason);
    match rule.lift {
        Lift::Person => {
            if rule.by_group {
                new.group.clone_from(&signal.group);
            }
        }
        Lift::Login => {
            let known = signal
                .login
                .as_ref()
                .and_then(|login| Some((login, state.logins.get(&login.machine)?.generation)));
            match known {
                Some((login, current)) if login.generation < current => return false,
                Some((login, current)) if login.generation == current => {
                    new.lift = Lift::Login;
                    new.login = Some(login.clone());
                }
                // Nobody can say which sign-in ends it.
                _ => {}
            }
        }
        Lift::Time => {
            new.lift = Lift::Time;
            new.for_ms = signal
                .for_ms
                .filter(|ms| *ms <= policy.longest_hold_ms)
                .unwrap_or(rule.untold_ms)
                .max(rule.least_ms);
            if rule.by_group {
                new.group.clone_from(&signal.group);
            }
        }
    }
    add_hold(state, now, new);
    true
}

fn logged_in(
    state: &mut State,
    policy: &Policy,
    now: &Now,
    login: &Login,
) -> Result<Answer, Refusal> {
    if !policy
        .places
        .iter()
        .any(|place| place.machine == login.machine)
    {
        return Err(Reason::Place.into());
    }
    if login.generation == 0 || login.generation > LARGEST {
        return Err(invalid("generation"));
    }
    if login.generation <= state.lost {
        return Ok(Answer::Late);
    }
    if let Some(known) = state.logins.get(&login.machine) {
        if login.generation == known.generation && known.usable {
            return Ok(Answer::Same);
        }
        if login.generation <= known.generation && !state.returned(login) {
            return Ok(Answer::Late);
        }
    }
    state.logins.insert(
        login.machine.clone(),
        SignedIn {
            generation: login.generation,
            usable: true,
        },
    );
    let signed = |place: &Place| state.logins.get(&place.machine).is_some_and(|it| it.usable);
    state.all_anew &= !policy.places.iter().all(signed);
    state.holds.retain(|hold| {
        hold.lift != Lift::Login
            || hold
                .login
                .as_ref()
                .is_none_or(|it| it.machine != login.machine || it.generation >= login.generation)
    });
    // Somebody else may have signed in: ask again.
    state.admitted = None;
    recover(state, now);
    Ok(Answer::Done)
}

fn handover(
    state: &mut State,
    policy: &Policy,
    now: &Now,
    number: u64,
    step: &Step,
) -> Result<Answer, Refusal> {
    if number == 0 || number > LARGEST {
        return Err(invalid("number"));
    }
    let same = number == state.handover;
    if same && state.steps.last() == Some(step) {
        return Ok(Answer::Same);
    }
    let taken = state.steps.len();
    let fits = match step {
        // Begins a handover. One that is over never comes again.
        Step::Disabled { proof } => {
            text("proof", proof)?;
            number > state.handover && taken == 0 && state.owner != Owner::New
        }
        Step::TurnsEnded { proof } => {
            text("proof", proof)?;
            same && taken == 1
        }
        Step::Uncertain { items } => {
            if items.len() > MOST_ITEMS {
                return Err(invalid("items"));
            }
            for item in items {
                text("session", &item.session)?;
                text("id", &item.id)?;
            }
            same && taken == 2
        }
        Step::Recorded { .. } => same && taken == 3,
        Step::Enabled => same && taken == 4,
        Step::OwnLogin { approval } => {
            text("approval", approval)?;
            // A restore raised the number and forgot the step. Nobody else
            // owned the account, so its person may open it once more.
            let lost = state.owner == Owner::Unknown
                && state.lost > 0
                && state.handover == state.lost
                && number > state.handover;
            policy.own_login_allowed && taken == 0 && (state.handover == 0 || lost)
        }
        Step::GivenBack => {
            if state.leaving.is_some() || !state.sessions.values().all(Session::idle) {
                return Err(Reason::Open.into());
            }
            if same && taken == 0 && state.owner == Owner::Old {
                return Ok(Answer::Same);
            }
            same && taken > 0
        }
    };
    if !fits {
        return Err(Reason::Order.into());
    }
    state.handover = number;
    match step {
        Step::GivenBack => {
            state.owner = Owner::Old;
            state.steps.clear();
            state.imported = None;
            state.import_gate = None;
            // Two owners never use the same sign-in.
            for login in state.logins.values_mut() {
                login.usable = false;
            }
            return Ok(Answer::Done);
        }
        Step::Uncertain { items } => {
            for item in items {
                let session = state.session(&item.session);
                session.carried.insert(item.id.clone());
            }
        }
        Step::Recorded { carried } => record(state, policy, now, carried)?,
        Step::Disabled { .. } | Step::TurnsEnded { .. } | Step::Enabled | Step::OwnLogin { .. } => {
        }
    }
    state.steps.push(step.clone());
    if matches!(step, Step::Enabled | Step::OwnLogin { .. }) {
        state.owner = Owner::New;
        // The old owner may have started something a moment ago.
        state.last_start = Some(state.stamp(now));
        recover(state, now);
    } else {
        state.owner = Owner::Moving;
    }
    Ok(Answer::Done)
}

/// Takes over what the old owner knew. What it did not tell counts as the
/// worst that could be true.
fn record(state: &mut State, policy: &Policy, now: &Now, carried: &Carried) -> Result<(), Refusal> {
    for (told, missing) in [
        (&carried.holds, "holds_not_told"),
        (&carried.usage_limits, "usage_limits_not_told"),
    ] {
        let Some(holds) = told else {
            add_hold(state, now, person_hold(missing));
            continue;
        };
        if holds.len() > MOST_HOLDS / 4 {
            return Err(invalid("holds"));
        }
        for hold in holds {
            text("reason", &hold.reason)?;
            let mut new = person_hold(&hold.reason);
            new.group.clone_from(&hold.group);
            if let Some(ms) = hold.for_ms {
                new.lift = Lift::Time;
                new.for_ms = ms.min(LONGEST_MS);
            }
            add_hold(state, now, new);
        }
    }
    if carried.verification_open != Some(false) {
        add_hold(state, now, person_hold("verification_open"));
    }
    if carried.stops_open != Some(false) {
        add_hold(state, now, person_hold("stop_orders_open"));
    }
    for login in &carried.logins {
        logged_in(state, policy, now, login)?;
    }
    state.admitted = carried.admitted;
    let stamp = state.stamp(now);
    let times = |told: Option<u32>, most: u32| {
        let count = told.unwrap_or(most).min(most) as usize;
        vec![stamp.clone(); count]
    };
    state.starts = times(carried.starts_last_hour, policy.limits.starts_per_hour);
    state.asides = times(carried.asides_last_hour, policy.aside.per_hour);
    state.aside_unclear = carried.aside_unclear != Some(false);
    let used = |told: Option<u32>, points: Points| {
        let told = told.unwrap_or(points.full);
        Used {
            ms: u64::from(told.min(points.full)).saturating_mul(points.back_ms),
            at: Some(stamp.clone()),
            spent: told >= points.full,
        }
    };
    state.used = used(carried.points_used, policy.alone.account);
    state.strangers = carried.sessions.is_none();
    let none = BTreeMap::new();
    let told = carried.sessions.as_ref().unwrap_or(&none);
    if told.len() > MOST_ITEMS {
        return Err(invalid("sessions"));
    }
    for id in told.keys() {
        text("session", id)?;
        state.session(id);
    }
    let unknown = CarriedSession::default();
    for (id, session) in &mut state.sessions {
        let told = told.get(id).unwrap_or(&unknown);
        session.used = used(told.points_used, policy.alone.session);
        session.unasked = told.unasked.unwrap_or(policy.alone.unasked_in_row);
        session.failed = told.failed.unwrap_or(policy.alone.restarts + 1);
    }
    Ok(())
}

impl State {
    /// The sign-in that this account gave back, and that a complete later
    /// handover imported once more. Only then may the same generation count
    /// again. A lost, older or unknown one never does, and a hold that waits
    /// for a newer sign-in stays.
    #[must_use]
    pub fn returned(&self, login: &Login) -> bool {
        self.owner == Owner::New
            && self.steps.last() == Some(&Step::Enabled)
            && !self.all_anew
            && login.generation > self.lost
            && self.imported.as_ref().is_some_and(|it| {
                it.number == self.handover
                    && it.machine == login.machine
                    && it.generation == login.generation
            })
            && self
                .logins
                .get(&login.machine)
                .is_some_and(|it| it.generation == login.generation && !it.usable)
    }

    /// The first hold in the way of something that draws on `groups`. If they
    /// are not known, every hold is.
    #[must_use]
    pub fn hold_for(&self, groups: Option<&BTreeSet<String>>) -> Option<&Hold> {
        self.holds.iter().find(|hold| match (&hold.group, groups) {
            (Some(group), Some(groups)) => groups.contains(group),
            _ => true,
        })
    }

    /// Read-only queue preview, including while a worker is asleep. Admission
    /// and the last look still check identity, worker, holds and every limit.
    pub fn notice_fits(&self, policy: &Policy, now: &Now, attempt: &Attempt) -> bool {
        self.notice(policy, now, attempt)
            .is_ok_and(|holders| holders.is_empty())
    }

    /// The sessions of which one would have to end first, if a place is all
    /// that the start for this notice lacks. Otherwise why it waits.
    pub fn notice_waits_for(
        &self,
        policy: &Policy,
        now: &Now,
        attempt: &Attempt,
    ) -> Result<Vec<String>, Reason> {
        self.notice(policy, now, attempt).map_err(|it| it.why)
    }

    fn notice(
        &self,
        policy: &Policy,
        now: &Now,
        attempt: &Attempt,
    ) -> Result<Vec<String>, Refusal> {
        let known = self.sessions.get(&attempt.session);
        let mut holders = Vec::new();
        if known.is_none_or(|s| s.start.is_none()) {
            let mut start = attempt.clone();
            start.kind = Kind::Start;
            if let Err(refusal) = limits(self, policy, now, &start) {
                if refusal.why != Reason::SessionsAtOnce {
                    return Err(refusal);
                }
                // The starts of this hour count behind the places.
                let mut roomy = policy.clone();
                roomy.limits.sessions_at_once = u32::MAX;
                limits(self, &roomy, now, &start)?;
                holders = self
                    .sessions
                    .iter()
                    .filter(|(_, it)| it.start.is_some())
                    .map(|(id, _)| id.clone())
                    .collect();
            }
            pace(self, policy, now, &start)?;
        }
        if attempt.kind != Kind::Turn || attempt.by != By::Unasked {
            return Err(Reason::PersonNeeded.into());
        }
        if self.leaving.is_some() {
            return Err(Reason::Leaving.into());
        }
        let known_or_new = known.cloned().unwrap_or_default();
        crash_loop(self, policy, now, &known_or_new, attempt)?;
        alone(self, policy, now, known, attempt)?;
        limits(self, policy, now, attempt)?;
        pace(self, policy, now, attempt)?;
        Ok(holders)
    }
}
