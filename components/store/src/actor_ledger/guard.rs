//! Limits on work that keeps itself going (`chg-tfmpjh`). Everything added to
//! the ledger is paid from the balance of the lane that caused it. A lane at
//! zero is not served: messages from another actor wait until the owner releases
//! them, everything else goes on slowly, with what the balance gets back.
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OptionalExtension as _, Params, params};

use super::{HomeWriter, Transition, TurnMeta, core_rows, ledger::now_ms};
// The embedding host supplies immutable registration data.
#[path = "../ledger_registration.rs"]
mod host;
pub(super) use host::POLICY;

#[derive(Clone, Copy)]
pub(crate) struct Policy {
    pub guard_floor: u32,
    pub required_reader: fn(&rusqlite::Connection) -> Result<Option<u32>>,
    pub restricted: &'static [&'static str],
    pub digest: fn(&[u8]) -> String,
}

pub(super) mod prompts;
pub use prompts::{PromptPayer, only_held_before, prompt_holds, prompts_held};

/// Balances are stored in parts of a point, so that a refill of a few points an
/// hour is exact at any time: a limit that gives back `n` points an hour gives
/// back `n` parts each millisecond.
const POINT: i64 = 3_600_000;

/// A balance: how much it holds, and what it gets back. Constants only, so
/// that no configuration can raise one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub points: i64,
    pub per_hour: i64,
}

/// New actors that messages made: how far a chain of them can grow.
const NEW_ACTORS: Limit = Limit {
    points: 500,
    per_hour: 10 * 60,
};
/// Everything but what persons ask for.
const HOME: Limit = Limit {
    points: 10_000,
    per_hour: 5 * 3_600,
};
/// Balances of the whole Home, which is no actor.
const NEW_ACTORS_KEY: (&str, &str) = ("", "new_actors");
const HOME_KEY: (&str, &str) = ("", "home");
/// What one turn may add.
const MOST_IN_A_TURN: i64 = 1_000;
/// Payload that costs as much as an entry.
const PAGE: usize = 16 * 1024;

/// Where the input of an actor comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Actor(String),
    /// Its own wakes.
    Wakes,
    /// The results of its effects.
    Effects,
    /// Rows of Rust Core.
    Core,
    /// A direct call of the host. Every call counts as one unless its caller
    /// says otherwise.
    #[default]
    Host,
    /// A direct call for an agent.
    Agent,
    /// A direct call for a signed-in person.
    Person,
}

const ACTOR: &str = "actor:";

impl Source {
    /// As it is stored.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Actor(name) => format!("{ACTOR}{name}"),
            Self::Wakes => "wakes".into(),
            Self::Effects => "effects".into(),
            Self::Core => "core".into(),
            Self::Host => "host".into(),
            Self::Agent => "agent".into(),
            Self::Person => "person".into(),
        }
    }

    /// The kind of the source, without any name in it.
    #[must_use]
    pub fn kind(&self) -> String {
        match self {
            Self::Actor(name) => kind_of(name).into(),
            other => other.key(),
        }
    }

    pub(super) fn parse(key: &str) -> Option<Self> {
        if let Some(name) = key.strip_prefix(ACTOR) {
            return Some(Self::Actor(name.into()));
        }
        [
            Self::Wakes,
            Self::Effects,
            Self::Core,
            Self::Host,
            Self::Agent,
            Self::Person,
        ]
        .into_iter()
        .find(|source| source.key() == key)
    }

    /// Whether a lane at zero waits for the owner. Only what is stored as a message
    /// can do so for ever and lose nothing. The others may finish something that a
    /// person waits for, such as the prompt that runs, so they are slowed instead.
    #[must_use]
    pub const fn waits_for_owner(&self) -> bool {
        matches!(self, Self::Actor(_))
    }

    #[must_use]
    pub const fn limit(&self) -> Limit {
        match self {
            Self::Actor(_) | Self::Core | Self::Agent => Limit {
                points: 600,
                per_hour: 5 * 60,
            },
            // More than messages get back, so that a loop of both ends in a hold
            // and does not settle at a slow pace.
            Self::Wakes => Limit {
                points: 600,
                per_hour: 10 * 60,
            },
            Self::Effects | Self::Host => Limit {
                points: 3_000,
                per_hour: 30 * 60,
            },
            Self::Person => Limit {
                points: 3_000,
                per_hour: 60 * 60,
            },
        }
    }
}

/// `session` of `session:X`.
fn kind_of(actor: &str) -> &str {
    actor.split(':').next().unwrap_or(actor)
}

/// One actor with one source of its input.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Lane {
    pub actor: String,
    pub source: Source,
}

/// Kinds of actors whose effects prompt an agent without a limit on prompts. What such
/// an actor asks of itself could keep prompting, so it waits for the owner and is not
/// slowed. A kind leaves this list when its prompts are paid like those of a session.
const PROMPT_UNPAID: [&str; 3] = ["automation", "automation-body", "swarm"];

impl Lane {
    fn waits_for_owner(&self) -> bool {
        self.source.waits_for_owner()
            || (matches!(self.source, Source::Wakes | Source::Effects)
                && PROMPT_UNPAID.contains(&kind_of(&self.actor)))
    }
}

/// Why something waits for the owner. The names are those of the signal
/// `actor.work_held`. The last two raise an alarm only: the entry or effect itself
/// says that it waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldReason {
    /// A lane has used its balance.
    Lane,
    /// Too many new actors.
    NewActors,
    /// The whole Home has used its balance and waits for points.
    Home,
    /// Automatic prompts of a session or an account.
    Prompts,
    /// An entry or effect was tried too often.
    Attempts,
    /// An entry whose turn fails is parked.
    FailedTurns,
}

impl HoldReason {
    const ALL: [Self; 6] = [
        Self::Lane,
        Self::NewActors,
        Self::Home,
        Self::Prompts,
        Self::Attempts,
        Self::FailedTurns,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lane => "lane",
            Self::NewActors => "new_actors",
            Self::Home => "home",
            Self::Prompts => "prompts",
            Self::Attempts => "attempts",
            Self::FailedTurns => "failed_turns",
        }
    }
}

/// Something that waits for the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub id: i64,
    pub reason: HoldReason,
    /// The receiving actor. Empty for the whole Home.
    pub actor: String,
    /// See [`Source::key`].
    pub source: String,
    /// Points used when it was held.
    pub points: i64,
    pub held_at_ms: i64,
    /// When it goes on by itself. `None`: not before the owner releases it.
    pub until_ms: Option<i64>,
    /// False if it is only noted, and nothing waits.
    pub enforced: bool,
}

impl Hold {
    /// The lane that is held, for the reason `Lane`.
    #[must_use]
    pub fn lane(&self) -> Option<Lane> {
        let source = Source::parse(&self.source).filter(|_| self.reason == HoldReason::Lane)?;
        Some(Lane {
            actor: self.actor.clone(),
            source,
        })
    }
}

pub(super) fn install(tx: &Connection) -> Result<()> {
    tx.execute_batch(include_str!("guard.sql"))?;
    forget_full(tx, now_ms())
}

/// The time of the guard: never before the latest one that anything was paid at, so a
/// clock that goes back gives nothing back, and neither does its return.
const TIME: &str = "max(?1,(SELECT at_ms FROM guard_clock))";

fn time(db: &Connection, now: i64) -> Result<i64> {
    Ok(db
        .prepare_cached(&format!("SELECT {TIME}"))?
        .query_row([now], |row| row.get(0))?)
}

/// Points used of `limit` at `now`, in parts, and the generation of the balance.
fn stored(
    db: &Connection,
    (actor, source): (&str, &str),
    limit: Limit,
    now: i64,
) -> Result<Option<(i64, i64)>> {
    let row = db
        .prepare_cached(
            "SELECT used,at_ms,generation FROM guard_balances WHERE actor=? AND source=?",
        )?
        .query_row([actor, source], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    let Some((used, at_ms, generation)): Option<(i64, i64, i64)> = row else {
        return Ok(None);
    };
    let back = time(db, now)?
        .saturating_sub(at_ms)
        .max(0)
        .saturating_mul(limit.per_hour);
    let used = used.saturating_sub(back);
    Ok((used > 0).then_some((used, generation)))
}

fn used(db: &Connection, key: (&str, &str), limit: Limit, now: i64) -> Result<i64> {
    Ok(stored(db, key, limit, now)?.map_or(0, |(used, _)| used))
}

/// What a balance is after a payment.
pub(super) struct Taken {
    /// In parts.
    used: i64,
    at_ms: i64,
    generation: i64,
}

/// Take `points` from a balance. It can go below zero: whoever was let through is let
/// through whole.
pub(super) fn take(
    tx: &Connection,
    key: (&str, &str),
    limit: Limit,
    points: i64,
    now: i64,
) -> Result<Taken> {
    let at_ms = time(tx, now)?;
    let (before, generation) = match stored(tx, key, limit, at_ms)? {
        Some(known) => known,
        None => (0, next_generation(tx)?),
    };
    let used = before.saturating_add(points.saturating_mul(POINT));
    tx.prepare_cached("UPDATE guard_clock SET at_ms=?1 WHERE at_ms<?1")?
        .execute([at_ms])?;
    tx.prepare_cached("INSERT OR REPLACE INTO guard_balances VALUES(?,?,?,?,?)")?
        .execute(params![key.0, key.1, used, at_ms, generation])?;
    Ok(Taken {
        used,
        at_ms,
        generation,
    })
}

/// A balance that begins full is another one than the one before it.
fn next_generation(tx: &Connection) -> Result<i64> {
    Ok(tx
        .prepare_cached("UPDATE guard_clock SET generation=generation+1 RETURNING generation")?
        .query_row([], |row| row.get(0))?)
}

/// Give a point back to the balance that it was taken from. If that was full since, or
/// the owner has released it, the point is back already.
fn give_back(tx: &Connection, key: (&str, &str), generation: i64) -> Result<()> {
    tx.prepare_cached(
        "UPDATE guard_balances SET used=max(0,used-?) WHERE actor=? AND source=? AND generation=?",
    )?
    .execute(params![POINT, key.0, key.1, generation])?;
    Ok(())
}

/// Points of `limit` that are left at `now`. Zero or less: nothing goes on.
#[cfg(test)]
pub(super) fn left(db: &Connection, key: (&str, &str), limit: Limit, now: i64) -> Result<i64> {
    // A part of a point is no point.
    Ok((limit.points * POINT - used(db, key, limit, now)?).div_euclid(POINT))
}

/// Points of the whole Home that are used at `now`, in percent.
#[cfg(test)]
pub(super) fn home_percent(db: &Connection, now: i64) -> Result<i64> {
    Ok((HOME.points - left(db, HOME_KEY, HOME, now)?) * 100 / HOME.points)
}

const HOLDS: &str = "SELECT id,reason,actor,source,points,held_at_ms,until_ms,enforced
    FROM guard_holds";

fn select(db: &Connection, which: &str) -> Result<Vec<Hold>> {
    select_with(db, which, [])
}

fn select_with(db: &Connection, which: &str, with: impl Params) -> Result<Vec<Hold>> {
    let mut query = db.prepare_cached(&format!("{HOLDS} {which}"))?;
    let rows = query.query_map(with, |row| {
        let reason: String = row.get(1)?;
        // One of a later release stays unknown here, and stays held.
        let reason = HoldReason::ALL.into_iter().find(|it| it.as_str() == reason);
        let Some(reason) = reason else {
            return Ok(None);
        };
        Ok(Some(Hold {
            id: row.get(0)?,
            reason,
            actor: row.get(2)?,
            source: row.get(3)?,
            points: row.get(4)?,
            held_at_ms: row.get(5)?,
            until_ms: row.get(6)?,
            enforced: row.get(7)?,
        }))
    })?;
    Ok(rows
        .filter_map(Result::transpose)
        .collect::<Result<_, _>>()?)
}

/// What waits for the owner, the oldest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn holds(db: &Connection) -> Result<Vec<Hold>> {
    select(db, "ORDER BY id LIMIT 1000")
}

/// An alarm that nobody has accepted yet. It is offered until somebody does, also after
/// the release of its hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Untold {
    pub id: i64,
    pub reason: String,
    pub operation: String,
    pub held_at_ms: i64,
    pub enforced: bool,
}

/// The alarms that are still to be told, the oldest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn untold(db: &Connection) -> Result<Vec<Untold>> {
    let mut query = db.prepare_cached(
        "SELECT id,reason,operation,held_at_ms,enforced FROM guard_alarms
         WHERE told_at_ms IS NULL ORDER BY id LIMIT 1000",
    )?;
    let rows = query.query_map([], |row| {
        Ok(Untold {
            id: row.get(0)?,
            reason: row.get(1)?,
            operation: row.get(2)?,
            held_at_ms: row.get(3)?,
            enforced: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// How many entries wait in a lane.
///
/// # Errors
/// When the ledger cannot be read.
pub fn waiting(db: &Connection, actor: &str, source: &str) -> Result<i64> {
    let of = source_of("d", "l");
    Ok(db
        .prepare_cached(&format!(
            "SELECT count(*) FROM deliveries d JOIN log l USING(receipt)
             WHERE d.recipient=?1 AND d.parked=0 AND {of}=?2"
        ))?
        .query_row([actor, source], |row| row.get(0))?)
}

/// SQL for [`Source::key`] of a row of `deliveries`, with its sender's row of
/// `log`.
fn source_of(delivery: &str, log: &str) -> String {
    format!(
        "(CASE {delivery}.kind WHEN 'wake' THEN 'wakes' WHEN 'effect' THEN 'effects' ELSE
            CASE WHEN {delivery}.undelivered=0 AND substr({log}.actor,1,{len})='{prefix}'
                THEN 'core' ELSE '{ACTOR}'||{log}.actor END END)",
        len = core_rows::SENDER.len(),
        prefix = core_rows::SENDER,
    )
}

/// True for a hold `g` that is in force at ?1.
const WAITS: &str = "g.enforced=1 AND (g.until_ms IS NULL
    OR g.until_ms>max(?1,(SELECT at_ms FROM guard_clock)))";

/// SQL that is true for a row `first` of `deliveries` that may be taken at ?1.
/// It belongs inside the choice: an entry that waits must hide no other one.
pub(super) fn eligible() -> String {
    let source = source_of("first", "sl");
    format!(
        "NOT EXISTS(SELECT 1 FROM guard_holds g JOIN log sl ON sl.receipt=first.receipt
            WHERE g.actor=first.recipient AND g.reason='lane' AND {WAITS}
                AND g.source={source})
         AND (first.kind='effect' OR NOT EXISTS(SELECT 1 FROM guard_holds g
            WHERE g.actor='' AND g.reason='home' AND {WAITS}))
         AND (first.kind<>'message' OR NOT EXISTS(SELECT 1 FROM guard_holds g
                WHERE g.actor='' AND g.reason='new_actors' AND {WAITS})
            OR EXISTS(SELECT 1 FROM actors known WHERE known.actor=first.recipient))"
    )
}

/// When the first slowed lane goes on, after `now`.
pub(super) fn next_after(db: &Connection, now: i64) -> Result<Option<i64>> {
    Ok(db
        .prepare_cached(&format!(
            "SELECT min(until_ms) FROM guard_holds WHERE enforced=1 AND until_ms>{TIME}"
        ))?
        .query_row([now], |row| row.get(0))?)
}

/// The lane has nothing left, and nothing was written. This is no failure of the
/// input: it stays where it is, and goes on when the lane does.
#[derive(Debug, PartialEq, Eq)]
pub struct GuardRefused;

impl std::fmt::Display for GuardRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("actor held")
    }
}

impl std::error::Error for GuardRefused {}

/// The hold stops automatic prompts. Only the owner of the session ends it, with
/// [`HomeWriter::release_prompts`].
#[derive(Debug, PartialEq, Eq)]
pub struct OwnerReleases;

impl std::fmt::Display for OwnerReleases {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the owner of the session releases this hold")
    }
}

impl std::error::Error for OwnerReleases {}

/// The lane of a queued entry of `actor`.
pub(super) fn lane_of(tx: &Connection, delivery: i64, actor: &str) -> Result<Option<Lane>> {
    let source: Option<String> = tx
        .prepare_cached(&format!(
            "SELECT {} FROM deliveries d JOIN log l USING(receipt) WHERE d.id=? AND d.recipient=?",
            source_of("d", "l")
        ))?
        .query_row(params![delivery, actor], |row| row.get(0))
        .optional()?;
    Ok(source
        .and_then(|key| Source::parse(&key))
        .map(|source| Lane {
            actor: actor.into(),
            source,
        }))
}

/// How an input came, as far as the limits of the Home care.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Came {
    Direct,
    Queued,
    /// Queued, and its actor does not exist yet.
    QueuedForNew,
}

/// Look once more, inside the commit.
pub(super) fn admit(tx: &Connection, lane: &Lane, came: Came, now: i64) -> Result<()> {
    let waits = |(actor, source): (&str, &str), reason: HoldReason| -> Result<bool> {
        Ok(tx
            .prepare_cached(&format!(
                "SELECT EXISTS(SELECT 1 FROM guard_holds g
                 WHERE g.actor=?2 AND g.source=?3 AND g.reason=?4 AND {WAITS})"
            ))?
            .query_row(params![now, actor, source, reason.as_str()], |row| {
                row.get(0)
            })?)
    };
    let message = matches!(lane.source, Source::Actor(_) | Source::Core);
    let refused = waits((&lane.actor, &lane.source.key()), HoldReason::Lane)?
        || (came != Came::Direct
            && lane.source != Source::Effects
            && waits(HOME_KEY, HoldReason::Home)?)
        || (came == Came::QueuedForNew && message && waits(NEW_ACTORS_KEY, HoldReason::NewActors)?);
    if refused {
        return Err(GuardRefused.into());
    }
    Ok(())
}

/// The turn that a commit makes, and who pays for it.
pub(super) struct Paying {
    lane: Lane,
    came: Came,
}

/// Find out who pays for a turn of `actor`, and whether it may go on. It is `new`
/// if this is its first turn.
pub(super) fn enter(
    tx: &Connection,
    actor: &str,
    meta: &TurnMeta<'_>,
    new: bool,
    now: i64,
) -> Result<Paying> {
    let (lane, came) = match meta.delivery {
        Some(id) => {
            let lane = lane_of(tx, id, actor)?.context("delivery already taken")?;
            (
                lane,
                if new {
                    Came::QueuedForNew
                } else {
                    Came::Queued
                },
            )
        }
        None => {
            let (actor, source) = (actor.into(), meta.source.clone());
            (Lane { actor, source }, Came::Direct)
        }
    };
    admit(tx, &lane, came, now)?;
    Ok(Paying { lane, came })
}

impl Paying {
    /// For all that the turn added.
    pub(super) fn pay_turn(&self, tx: &Connection, turn: &Transition<'_>, now: i64) -> Result<()> {
        let messages = turn.messages.iter().map(|it| cost(it.payload));
        let wakes = turn.wakes.iter().map(|it| cost(it.payload));
        let effects = turn.effects.iter().map(|it| cost(it.payload));
        // Nothing else bounds the number of direct calls.
        let call = i64::from(self.came == Came::Direct);
        let cost = call + messages.chain(wakes).chain(effects).sum::<i64>();
        check_turn(tx, cost)?;
        pay(tx, &self.lane, cost, now)?;
        if self.came == Came::QueuedForNew {
            made_actor(tx, now)?;
        }
        Ok(())
    }
}

/// What an entry costs.
pub(super) fn cost(payload: &[u8]) -> i64 {
    1 + i64::try_from(payload.len() / PAGE).unwrap_or(MOST_IN_A_TURN)
}

/// Adding more than any turn may is an error of that turn.
fn check_turn(tx: &Connection, cost: i64) -> Result<()> {
    ensure!(
        cost <= MOST_IN_A_TURN || !enforced(tx, POLICY)?,
        "one turn adds too much"
    );
    Ok(())
}

/// Whether anything waits. Before the ledger is marked, a rollback could select a
/// release without the guard, which would let everything go at once.
fn enforced(tx: &Connection, policy: Policy) -> Result<bool> {
    let reader = (policy.required_reader)(tx)?;
    Ok(reader.is_some_and(|reader| reader >= policy.guard_floor))
}

/// Pay for what `lane` added, in the same transaction. Never refuses.
pub(super) fn pay(tx: &Connection, lane: &Lane, points: i64, now: i64) -> Result<()> {
    if points == 0 {
        return Ok(());
    }
    let source = lane.source.key();
    let balance = Balance {
        key: (&lane.actor, &source),
        reason: HoldReason::Lane,
        limit: lane.source.limit(),
        until_owner: lane.waits_for_owner(),
    };
    balance.charge(tx, points, now)?;
    if lane.source != Source::Person {
        let home = Balance {
            key: HOME_KEY,
            reason: HoldReason::Home,
            limit: HOME,
            until_owner: false,
        };
        home.charge(tx, points, now)?;
    }
    Ok(())
}

/// Count an actor that a message made.
pub(super) fn made_actor(tx: &Connection, now: i64) -> Result<()> {
    let balance = Balance {
        key: NEW_ACTORS_KEY,
        reason: HoldReason::NewActors,
        limit: NEW_ACTORS,
        until_owner: true,
    };
    balance.charge(tx, 1, now)?;
    Ok(())
}

struct Balance<'a> {
    key: (&'a str, &'a str),
    reason: HoldReason,
    limit: Limit,
    until_owner: bool,
}

impl Balance<'_> {
    /// Returns the generation that paid.
    fn charge(&self, tx: &Connection, points: i64, now: i64) -> Result<i64> {
        let limit = self.limit;
        let taken = take(tx, self.key, limit, points, now)?;
        let (used, now) = (taken.used, taken.at_ms);
        // At least one whole point must be left.
        let over = used - (limit.points - 1) * POINT;
        if over > 0 {
            let ready =
                now.saturating_add(over.saturating_add(limit.per_hour - 1) / limit.per_hour);
            let zero = Zero {
                reason: self.reason,
                points: used / POINT,
                until_ms: (!self.until_owner).then_some(ready),
                enforced: enforced(tx, POLICY)?,
            };
            hold(tx, self.key, zero, now)?;
            return Ok(taken.generation);
        }
        if used < limit.points * POINT / 2 {
            // It recovered by itself. The next time is a new one.
            let gone: Option<i64> = tx
                .prepare_cached(
                    "DELETE FROM guard_holds WHERE actor=? AND source=? AND reason=?
                     AND (enforced=0 OR until_ms IS NOT NULL) RETURNING id",
                )?
                .query_row([self.key.0, self.key.1, self.reason.as_str()], |row| {
                    row.get(0)
                })
                .optional()?;
            if let Some(id) = gone {
                end_alarms(tx, id, now)?;
            }
        }
        Ok(taken.generation)
    }
}

/// Say in the open transaction that a hold is gone. It may have two alarms: as a note,
/// and as a real one.
fn end_alarms(tx: &Connection, hold: i64, now: i64) -> Result<()> {
    tx.prepare_cached(
        "UPDATE guard_alarms SET ended_at_ms=? WHERE hold=? AND ended_at_ms IS NULL",
    )?
    .execute([now, hold])?;
    Ok(())
}

/// Holds that are over although nobody has used their lane since: at least half of the
/// balance is back, and they go on by themselves or were only noted, as
/// [`Balance::charge`] asks for. What waits for the owner is never one of them.
///
/// # Errors
/// When the ledger cannot be read.
pub fn recovered_holds(db: &Connection, now: i64) -> Result<Vec<i64>> {
    let mut ids = Vec::new();
    let now = time(db, now)?;
    // The whole Home first, so that a long list does not keep it.
    for hold in select(
        db,
        &format!("WHERE until_ms<={now} OR enforced=0 ORDER BY actor,id LIMIT 1000"),
    )? {
        let limit = match hold.reason {
            HoldReason::Home => HOME,
            HoldReason::NewActors => NEW_ACTORS,
            HoldReason::Prompts => prompts::limit(&hold.actor, POLICY.restricted),
            HoldReason::Lane => match Source::parse(&hold.source) {
                Some(source) => source.limit(),
                None => continue,
            },
            // They hold nothing.
            HoldReason::Attempts | HoldReason::FailedTurns => continue,
        };
        let used = used(db, (&hold.actor, &hold.source), limit, now)?;
        if used < limit.points * POINT / 2 {
            ids.push(hold.id);
        }
    }
    Ok(ids)
}

/// Forget balances that are full again: no limit gives back less than 12 points
/// an hour.
pub(super) fn forget_full(tx: &Connection, now: i64) -> Result<()> {
    tx.execute("DELETE FROM guard_balances WHERE used<=(?-at_ms)*12", [now])?;
    Ok(())
}

impl HomeWriter {
    /// Remove what [`recovered_holds`] finds, with the end of its alarms. Nothing is let
    /// go by it: these lanes are served already.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn end_recovered_holds(&mut self, now: i64) -> Result<usize> {
        let tx = self.immediate()?;
        let ids = recovered_holds(&tx, now)?;
        for id in &ids {
            tx.prepare_cached("DELETE FROM guard_holds WHERE id=?")?
                .execute([id])?;
            end_alarms(&tx, *id, now)?;
        }
        tx.commit()?;
        Ok(ids.len())
    }

    /// The operator lets it go on, with a full balance. `None` if it is gone.
    ///
    /// # Errors
    /// [`OwnerReleases`] if it holds prompts, or when the ledger cannot be written.
    pub fn release_hold(&mut self, id: i64) -> Result<Option<Hold>> {
        let tx = self.immediate()?;
        let held = select(&tx, &format!("WHERE id={id}"))?.pop();
        let Some(held) = held else {
            return Ok(None);
        };
        ensure!(held.reason != HoldReason::Prompts, OwnerReleases);
        tx.execute("DELETE FROM guard_holds WHERE id=?", [id])?;
        tx.execute(
            "DELETE FROM guard_balances WHERE actor=? AND source=?",
            [&held.actor, &held.source],
        )?;
        end_alarms(&tx, id, now_ms())?;
        tx.commit()?;
        self.work_queued = true;
        Ok(Some(held))
    }

    /// Use up a lane, whatever its size is.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    #[cfg(any(test, feature = "test-support"))]
    pub fn use_up(&mut self, actor: &str, source: Source) -> Result<()> {
        let points = source.limit().points;
        let actor = actor.to_owned();
        pay(&self.db, &Lane { actor, source }, points, now_ms())
    }

    /// Let the guard act as in a ledger that is marked for it.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    #[cfg(any(test, feature = "test-support"))]
    pub fn enforce_guard(&mut self) -> Result<()> {
        self.db.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS ledger_use (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                reader INTEGER NOT NULL CHECK(reader>0)) STRICT;
             INSERT INTO ledger_use VALUES(1,{0})
                ON CONFLICT(singleton) DO UPDATE SET reader={0};",
            POLICY.guard_floor
        ))?;
        Ok(())
    }
}

/// What a balance at zero means.
#[derive(Clone, Copy, Debug)]
pub(super) struct Zero {
    pub reason: HoldReason,
    pub points: i64,
    /// `None`: until the owner releases it.
    pub until_ms: Option<i64>,
    pub enforced: bool,
}

/// Store a hold in the open transaction. The first time it raises an alarm too.
pub(super) fn hold(
    tx: &Connection,
    (actor, source): (&str, &str),
    zero: Zero,
    now: i64,
) -> Result<()> {
    let reason = zero.reason.as_str();
    let before: Option<bool> = tx
        .prepare_cached("SELECT enforced FROM guard_holds WHERE actor=? AND source=? AND reason=?")?
        .query_row([actor, source, reason], |row| row.get(0))
        .optional()?;
    let id = tx
        .prepare_cached(
            "INSERT INTO guard_holds(actor,source,reason,points,held_at_ms,until_ms,enforced)
             VALUES(?,?,?,?,?,?,?) ON CONFLICT(actor,source,reason) DO UPDATE SET
                until_ms=excluded.until_ms,enforced=max(enforced,excluded.enforced)
             RETURNING id",
        )?
        .query_row(
            params![
                actor,
                source,
                reason,
                zero.points,
                now,
                zero.until_ms,
                zero.enforced
            ],
            |row| row.get(0),
        )?;
    // Again only if what was a note becomes a real one.
    if before.is_none_or(|enforced| zero.enforced && !enforced) {
        alarm(tx, (actor, source), zero, Some(id), now)?;
    }
    Ok(())
}

/// Owe the owner a word about it. Once for each call. Without a `hold`, nothing ever
/// says that it is over.
pub(super) fn alarm(
    tx: &Connection,
    (actor, source): (&str, &str),
    zero: Zero,
    hold: Option<i64>,
    now: i64,
) -> Result<()> {
    let to = if actor.is_empty() {
        "home"
    } else {
        kind_of(actor)
    };
    let operation = Source::parse(source)
        .map_or_else(|| to.to_owned(), |source| format!("{}>{to}", source.kind()));
    let session = actor
        .strip_prefix("session:")
        .or_else(|| actor.strip_prefix("notices:"));
    tx.prepare_cached(
        "INSERT INTO guard_alarms(lane,reason,operation,session_id,count,pending,held_at_ms,
            enforced,waits,hold) VALUES(?,?,?,?,?,?,?,?,?,?)",
    )?
    .execute(params![
        format!("{source}>{actor}"),
        zero.reason.as_str(),
        operation,
        session,
        zero.points,
        waiting(tx, actor, source)?,
        now,
        zero.enforced,
        zero.until_ms.is_none(),
        hold
    ])?;
    Ok(())
}
