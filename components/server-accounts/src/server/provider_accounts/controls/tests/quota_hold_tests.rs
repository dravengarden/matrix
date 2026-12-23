//! Known quota holds decide dispatches (req-a8k4mg): fixed scenarios, the
//! Provider Pack's vectors, a replay of the real refusals, and randomized
//! sequences checked against an independent model and the durable limit.
use super::*;
use policy::quota_hold::QuotaHolds;
use policy::{CLAUDE_GPT_GROUP, GEMINI_GROUP};

pub(super) const HOUR: i64 = 3_600_000;
/// 2026-12-20T00:00:00Z.
pub(super) const START: i64 = 1_797_724_800_000;
const GROUPS: [&str; 2] = [GEMINI_GROUP, CLAUDE_GPT_GROUP];
/// A session of each quota group and one whose model names none.
pub(super) const SESSIONS: [(&str, &str, Option<&str>); 3] = [
    ("s1", "gemini-4-neon", Some(GEMINI_GROUP)),
    ("s2", "claude-opus-5-5", Some(CLAUDE_GPT_GROUP)),
    ("s3", "default", None),
];

fn refusal() -> String {
    proxy_error(
        "antigravity_backend_refusal:rate_limited",
        &json!({"antigravity_backend": {"class": "rate_limited"}}),
    )
}

/// A usage observation: when each of [`GROUPS`] resets, or quota left.
pub(super) fn usage(resets: [Option<i64>; 2]) -> Value {
    let bucket = |name: &str, reset: Option<i64>| {
        json!({"limitName": name, "primary": {
            "usedPercent": if reset.is_some() { 100 } else { 10 },
            "resetsAt": reset.unwrap_or(START + 9_000 * HOUR) / 1000,
        }})
    };
    json!({"rateLimitsByLimitId": {
        "g": bucket("Gemini Models", resets[0]),
        "c": bucket("Claude and GPT models", resets[1]),
    }})
}

pub(super) struct World {
    pub(super) fake: Arc<Fake>,
    pub(super) controls: Controls,
    changes: tokio::sync::mpsc::Receiver<policy::quota_hold::Change>,
    _root: tempfile::TempDir,
}

impl World {
    async fn new() -> Self {
        Self::on("sqlite::memory:").await
    }

    pub(super) async fn on(url: &str) -> Self {
        let (fake, controls, root) = fixture_on(url).await;
        fake.add("s3", Status::Running);
        for (session, model, _) in SESSIONS {
            fake.models.lock().insert(session.into(), model.into());
        }
        let (sender, changes) = tokio::sync::mpsc::channel(4096);
        controls.cache.quota_changes.set(sender).unwrap();
        let world = Self {
            fake,
            controls,
            changes,
            _root: root,
        };
        world.at(START);
        world
    }

    pub(super) fn at(&self, now: i64) {
        *self.fake.clock.lock() = Some(now);
    }

    pub(super) fn now(&self) -> i64 {
        self.fake.now_ms()
    }

    pub(super) fn enforce(&self, on: bool) {
        self.fake.limit_only.store(!on, Ordering::Relaxed);
    }

    pub(super) fn usage(&self, limits: Option<Value>) {
        *self.fake.rate_limits.lock() = limits;
    }

    pub(super) async fn refuse(&self, session: &str) {
        end(&self.controls, &self.fake, session, &refusal()).await;
    }

    pub(super) async fn dispatch(&self, session: &str) -> Result<(), String> {
        self.controls.before_dispatch(session).await
    }

    pub(super) async fn control(&self) -> Control {
        control(&self.controls).await
    }

    /// The holds that decide now, or `None` when the durable limit does.
    async fn holds(&self) -> Option<QuotaHolds> {
        let control = self.control().await;
        self.controls
            .cache
            .with_quota_holds(ACCOUNT, Some(&control), |_, holds| holds.clone())
    }

    /// A new Controller over the same store, with what the actor kept.
    pub(super) async fn restart(&mut self, actor: Option<(QuotaHolds, i64)>) -> bool {
        let store = self.controls.store.clone();
        self.controls = Controls::new(self.fake.clone(), store, Arc::default());
        let (sender, changes) = tokio::sync::mpsc::channel(4096);
        self.controls.cache.quota_changes.set(sender).unwrap();
        self.changes = changes;
        self.controls.refresh().await.unwrap();
        actor.is_some_and(|(holds, revision)| {
            self.controls
                .cache
                .restore_quota_holds(ACCOUNT, holds, revision)
        })
    }

    /// The last change the actor was sent since the previous call.
    pub(super) fn sent(&mut self) -> Option<(QuotaHolds, i64)> {
        std::iter::from_fn(|| self.changes.try_recv().ok())
            .last()
            .map(|change| (change.after, change.revision))
    }

    fn card(&self) -> Value {
        self.controls
            .read_value(&[(ACCOUNT.parse().unwrap(), "antigravity".into())])["accounts"][0]
            .clone()
    }
}

/// Both groups refused: Gemini for an hour, Claude and GPT for four.
async fn both_refused() -> World {
    let world = World::new().await;
    world.usage(Some(usage([Some(START + HOUR), Some(START + 4 * HOUR)])));
    world.refuse("s2").await;
    world.refuse("s1").await;
    world.usage(None);
    let limit = world.control().await;
    assert_eq!(limit.reason, "rate_limited");
    assert_eq!(limit.until_ms, Some(START + 4 * HOUR));
    world
}

#[tokio::test]
async fn a_group_runs_after_its_own_hold_and_leaves_the_widened_limit_alone() {
    let world = both_refused().await;
    let limit = world.control().await;
    parked(world.dispatch("s1").await, "Gemini quota");
    parked(world.dispatch("s2").await, "Claude and GPT quota");
    // An unknown model waits for the last hold.
    parked(world.dispatch("s3").await, "Claude and GPT quota");
    let card = world.card();
    assert_eq!(card["quota_holds"]["groups"]["gemini"], START + HOUR);
    assert_eq!(
        card["quota_holds"]["groups"]["claude_gpt"],
        START + 4 * HOUR
    );
    // A worker may start: only an account-wide hold keeps it from it.
    assert!(
        world
            .controls
            .revival_gate(&meta(&world.fake, "s1"))
            .is_ok()
    );
    world.at(START + HOUR);
    // The queue scan sees the hold's end, not the limit's.
    assert!(
        world
            .controls
            .parked_reason(&meta(&world.fake, "s1"))
            .is_none()
    );
    assert!(
        world
            .controls
            .handoff_reason(&meta(&world.fake, "s1"))
            .is_some()
    );
    world.dispatch("s1").await.unwrap();
    assert!(
        world
            .controls
            .handoff_reason(&meta(&world.fake, "s1"))
            .is_none()
    );
    // Neither cleared nor shortened, and no recovery of the other group.
    assert_eq!(world.control().await, limit);
    parked(world.dispatch("s2").await, "Claude and GPT quota");
    // Off, the limit parks Gemini again at once; on, it runs again.
    world.enforce(false);
    parked(world.dispatch("s1").await, "account is rate-limited");
    assert!(world.card()["quota_holds"].is_null());
    assert!(
        world
            .controls
            .revival_gate(&meta(&world.fake, "s1"))
            .is_err()
    );
    world.enforce(true);
    world.dispatch("s1").await.unwrap();
}

#[tokio::test]
async fn an_ended_hold_still_used_up_is_extended_under_a_running_limit() {
    let world = both_refused().await;
    let limit = world.control().await;
    world.at(START + HOUR);
    world.usage(Some(usage([Some(START + 6 * HOUR), None])));
    parked(world.dispatch("s1").await, "Gemini quota");
    assert_eq!(world.control().await, limit);
    // The limit ends first. Claude resumes; Gemini waits for its own reset.
    world.usage(None);
    world.at(START + 4 * HOUR);
    world.dispatch("s2").await.unwrap();
    assert_eq!(world.control().await.state, AccountState::Ok);
    parked(world.dispatch("s1").await, "Gemini quota");
    assert_eq!(world.card()["state"], "ok");
    assert_eq!(
        world.card()["quota_holds"]["groups"]["gemini"],
        START + 6 * HOUR
    );
    // The owner can clear a hold that outlasts the limit.
    let control = world.control().await;
    assert!(world.controls.quota_held(ACCOUNT, &control));
    let revision = Some(control.revision);
    world
        .controls
        .enter(
            &control,
            AccountState::Ok,
            "owner_clear",
            None,
            revision,
            false,
        )
        .await
        .unwrap();
    world.dispatch("s1").await.unwrap();
}

#[tokio::test]
async fn an_extension_after_the_limit_was_cleared_is_durable() {
    let world = both_refused().await;
    world.at(START + 4 * HOUR);
    // Claude's dispatch ends the limit; Gemini's ended hold is still unproven.
    world.dispatch("s2").await.unwrap();
    assert_eq!(world.control().await.state, AccountState::Ok);
    world.usage(Some(usage([Some(START + 6 * HOUR), None])));
    parked(world.dispatch("s1").await, "Gemini quota");
    let limit = world.control().await;
    assert_eq!(limit.reason, "rate_limited:gemini");
    assert_eq!(limit.until_ms, Some(START + 6 * HOUR));
    world.dispatch("s2").await.unwrap();
}

#[tokio::test]
async fn a_restart_uses_the_actors_holds_or_the_durable_limit() {
    let mut world = both_refused().await;
    let actor = world.sent();
    world.at(START + 2 * HOUR);
    // Without the actor the widened limit decides for every group.
    assert!(!world.restart(None).await);
    parked(world.dispatch("s1").await, "account is rate-limited");
    assert!(world.card()["quota_holds"].is_null());
    // An actor that missed the last refusal is not believed.
    let (holds, revision) = actor.unwrap();
    let missed = Some((holds.clone(), revision - 1));
    assert!(!world.restart(missed).await);
    parked(world.dispatch("s1").await, "account is rate-limited");
    assert!(world.restart(Some((holds, revision))).await);
    world.dispatch("s1").await.unwrap();
    parked(world.dispatch("s2").await, "Claude and GPT quota");
}

#[tokio::test]
async fn a_refusal_during_a_recovery_outlives_it() {
    let world = both_refused().await;
    world.at(START + HOUR);
    // The recovery read its usage before the refusal was committed.
    let (_, ()) = tokio::join!(world.dispatch("s1"), world.refuse("s1"));
    parked(world.dispatch("s1").await, "Gemini quota");
    assert_eq!(
        world.holds().await.unwrap().groups[GEMINI_GROUP],
        START + 2 * HOUR
    );
    // Two refusals at once keep both groups' own ends.
    let world = World::new().await;
    world.usage(Some(usage([Some(START + HOUR), Some(START + 4 * HOUR)])));
    tokio::join!(world.refuse("s1"), world.refuse("s2"));
    let holds = world.holds().await.unwrap();
    assert_eq!(holds.groups[GEMINI_GROUP], START + HOUR);
    assert_eq!(holds.groups[CLAUDE_GPT_GROUP], START + 4 * HOUR);
}

#[tokio::test]
async fn an_abandoned_owner_clear_leaves_no_hold_behind() {
    let world = both_refused().await;
    let control = world.control().await;
    // The record was written, but not by a caller that lived to see it.
    let write = world.controls.begin_quota_write(ACCOUNT).await;
    world
        .controls
        .store
        .set_account_state(&StateChange {
            account_id: ACCOUNT,
            owner_user_id: "owner",
            provider_id: "antigravity",
            state: AccountState::Ok,
            reason: "owner_clear",
            until_ms: None,
            expected_revision: Some(control.revision),
            fence: None,
            now_ms: START,
        })
        .await
        .unwrap()
        .unwrap();
    drop(write);
    world.dispatch("s1").await.unwrap();
    world.dispatch("s2").await.unwrap();
}

#[derive(Deserialize)]
struct Vector {
    name: String,
    steps: Vec<Value>,
}

#[tokio::test]
async fn enforced_dispatch_matches_the_provider_pack_vectors() {
    let vectors: Vec<Vector> = serde_json::from_str(include_str!(
        "../../../../../../../contracts/actor-sdk-v1/provider-packs/quota-hold-vectors.json"
    ))
    .unwrap();
    assert!(!vectors.is_empty());
    for Vector { name, steps } in vectors {
        let world = World::new().await;
        for (index, step) in steps.iter().enumerate() {
            let now = step["nowMs"].as_i64().unwrap();
            world.at(now);
            let group = step["group"].as_str();
            let reset = step["resetMs"].as_i64();
            match step["op"].as_str().unwrap() {
                "refuse" => {
                    let transition = policy::Transition {
                        state: AccountState::RateLimited,
                        reason: policy::rate_limit_reason(group),
                        stop_units: false,
                        until_ms: reset,
                    };
                    assert!(
                        world
                            .controls
                            .raise(ACCOUNT, "owner", "antigravity", &transition)
                            .await
                            .unwrap()
                    );
                }
                "settle" => {
                    let limits = usage(GROUPS.map(|g| reset.filter(|_| group == Some(g))));
                    world.controls.change_quota_holds(|known| {
                        known.settle(ACCOUNT, group, Some(&limits), now)
                    });
                }
                _ => {
                    let control = world.control().await;
                    let input = GateInput {
                        admitted: true,
                        control: Some(&control),
                        quota_group: group,
                        now_ms: now,
                    };
                    let gate = world
                        .controls
                        .decide_quota(&meta(&world.fake, "s1"), &input);
                    let until = step["heldUntilMs"].as_i64();
                    match (gate, until) {
                        (Gate::Park(reason), Some(until)) => {
                            assert!(
                                reason.contains(&policy::format_utc(until)),
                                "{name}, step {index}: {reason}"
                            );
                        }
                        (Gate::Proceed { .. }, None) => {}
                        (gate, _) => panic!("{name}, step {index}: {gate:?}"),
                    }
                }
            }
        }
    }
}

/// The two refusals in Hawk's journal of the 30 days before 2026-12-22, with
/// the dispatch that resumed the account after each. The journal names no
/// reset, so each is replayed with the default hour and with a reset just
/// before the account resumed.
const REAL: [(i64, usize, i64); 2] = [
    // 2026-12-12T15:52:59.279Z, account-wide; resumed 2026-12-13T01:49:16.881Z.
    (1_797_090_779_279, 2, 1_797_126_556_881),
    // 2026-12-19T17:07:30.032Z, Gemini; resumed 2026-12-20T01:00:48.467Z.
    (1_797_700_050_032, 0, 1_797_728_448_467),
];

#[tokio::test]
async fn the_real_refusals_replay_like_the_limit_until_a_second_group_is_refused() {
    let (mut compared, mut freed) = (0, 0);
    for (refused_at, refused, resumed_at) in REAL {
        for reset in [None, Some(resumed_at / 1000 * 1000 - 60_000)] {
            for second in [false, true] {
                let held = World::new().await;
                let limited = World::new().await;
                limited.enforce(false);
                let end = reset
                    .filter(|_| SESSIONS[refused].2.is_some())
                    .unwrap_or(refused_at + HOUR);
                let other = refused_at + 600_000;
                let mut now = refused_at;
                for world in [&held, &limited] {
                    world.at(now);
                    world.usage(reset.map(|reset| usage([Some(reset), None])));
                    world.refuse(SESSIONS[refused].0).await;
                }
                while now < resumed_at + HOUR {
                    now += 300_000;
                    for world in [&held, &limited] {
                        world.at(now);
                        if now >= end {
                            world.usage(None);
                        }
                        if second && now == other {
                            world.refuse("s2").await;
                        }
                    }
                    for (session, _, group) in SESSIONS {
                        let own = held.dispatch(session).await;
                        let limit = limited.dispatch(session).await;
                        compared += 1;
                        let waits = group
                            .is_none_or(|g| SESSIONS[refused].2.is_none_or(|refused| refused == g));
                        if waits && now < end {
                            assert!(own.is_err(), "{session} at {now}");
                        }
                        if second && own.is_ok() && limit.is_err() {
                            freed += 1;
                        } else {
                            assert_eq!(own.is_ok(), limit.is_ok(), "{session} at {now}");
                        }
                    }
                }
            }
        }
    }
    println!("replay: {compared} decisions compared, {freed} freed by independent holds");
    assert!(freed > 0);
}

/// SplitMix64: the sequences are the same on every run.
pub(super) struct Rng(pub(super) u64);

impl Rng {
    pub(super) fn below(&mut self, bound: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % bound
    }

    pub(super) fn hours(&mut self) -> i64 {
        // Whole seconds: usage reports resets in seconds.
        i64::try_from(1 + self.below(6 * 3600)).unwrap() * 1000
    }
}

/// What the test itself knows, independent of the code under test.
#[derive(Default)]
struct Model {
    /// The latest end of each group's refusals; `None` is account-wide.
    refused: HashMap<Option<&'static str>, i64>,
    /// The latest end usage or a refusal ever gave each group.
    explained: HashMap<&'static str, i64>,
    resets: [Option<i64>; 2],
    readable: bool,
    /// The deciding holds after the previous step.
    holds: QuotaHolds,
}

#[derive(Default, Debug)]
struct Seen {
    dispatches: u32,
    ran: u32,
    parked: u32,
    by_limit: u32,
    freed: u32,
    refusals: u32,
    restarts: u32,
    restored: u32,
}

impl Seen {
    fn add(&mut self, other: &Self) {
        self.dispatches += other.dispatches;
        self.ran += other.ran;
        self.parked += other.parked;
        self.by_limit += other.by_limit;
        self.freed += other.freed;
        self.refusals += other.refusals;
        self.restarts += other.restarts;
        self.restored += other.restored;
    }
}

impl Model {
    fn reset(&self, group: Option<&str>, now: i64) -> Option<i64> {
        let index = GROUPS.iter().position(|g| Some(*g) == group)?;
        self.resets[index].filter(|reset| self.readable && *reset > now)
    }

    fn refuse(&mut self, group: Option<&'static str>, now: i64) {
        let until = self.reset(group, now).unwrap_or(now + HOUR);
        let end = self.refused.entry(group).or_insert(until);
        *end = until.max(*end);
        if let Some(group) = group {
            let end = self.explained.entry(group).or_insert(until);
            *end = until.max(*end);
        }
    }

    /// Whether a refusal that applies to `group` still runs.
    fn refused(&self, group: Option<&str>, now: i64) -> bool {
        self.refused.iter().any(|(refused, until)| {
            *until > now && (refused.is_none() || group.is_none() || *refused == group)
        })
    }
}

/// The rule before independent holds, restated: what the durable limit
/// decides for one dispatch and the record it leaves.
fn limit_rule(
    before: &Control,
    group: Option<&str>,
    limits: Option<&Value>,
    now: i64,
) -> (Result<(), String>, (AccountState, String, Option<i64>)) {
    let mut record = before.clone();
    let ask = |record: &Control| {
        policy::gate(&GateInput {
            admitted: true,
            control: Some(record),
            quota_group: group,
            now_ms: now,
        })
    };
    if ask(&record)
        == (Gate::Proceed {
            clears_rate_limit: true,
        })
    {
        let scope = policy::rate_limit_scope(&before.reason);
        (record.state, record.reason, record.until_ms) =
            match policy::hold_after_expiry(scope, limits, now) {
                Some((reason, until)) => (AccountState::RateLimited, reason, Some(until)),
                None => (AccountState::Ok, "rate_limit_ended".into(), None),
            };
    }
    let result = match ask(&record) {
        Gate::Park(reason) => Err(wait(&reason)),
        Gate::Proceed { .. } => Ok(()),
    };
    (result, (record.state, record.reason, record.until_ms))
}

/// One dispatch and every rule it must keep.
async fn check_dispatch(world: &World, model: &Model, session: usize, seen: &mut Seen, at: &str) {
    let (name, _, group) = SESSIONS[session];
    let now = world.now();
    let before = world.control().await;
    let known = world.fake.quota_holds_enforced() && world.holds().await.is_some();
    let limits = world.fake.rate_limits.lock().clone();
    let expected = limit_rule(&before, group, limits.as_ref(), now);
    let result = world.dispatch(name).await;
    let after = world.control().await;
    seen.dispatches += 1;
    match &result {
        Ok(()) => {
            seen.ran += 1;
            assert!(!model.refused(group, now), "{at}: {name} ran while refused");
            if known {
                let held = model.holds.held_until(group, now);
                assert_eq!(held, None, "{at}: {name} ran while held");
            }
        }
        Err(_) => seen.parked += 1,
    }
    if !known {
        seen.by_limit += 1;
        assert_eq!(result, expected.0, "{at}: {name}");
        let record = (after.state, after.reason, after.until_ms);
        assert_eq!(record, expected.1, "{at}: {name}");
        return;
    }
    seen.freed += u32::from(result.is_ok() && expected.0.is_err());
    if before.state == AccountState::RateLimited && !before.rate_limit_ended(now) {
        assert_eq!(after.state, AccountState::RateLimited, "{at}: {name}");
        assert!(after.until_ms >= before.until_ms, "{at}: {name}");
        assert!(
            after.reason == before.reason || after.reason == "rate_limited",
            "{at}: {name}"
        );
    }
    let holds = world.holds().await.unwrap();
    let wide = holds.account_wide.is_some_and(|until| until > now);
    let revived = world.controls.revival_gate(&meta(&world.fake, name));
    assert_eq!(revived.is_err(), wide, "{at}: {name}");
    if let Err(reason) = result {
        let (scope, until) = holds.held_by(group, now).expect("a wait has a hold");
        assert!(
            reason.contains(&policy::format_utc(until)),
            "{at}: {reason}"
        );
        assert!(
            reason.contains(match scope {
                Some(GEMINI_GROUP) => "Gemini quota",
                Some(_) => "Claude and GPT quota",
                None => "account is rate-limited",
            }),
            "{at}: {reason}"
        );
        if let Some(group) = group {
            // Its own refusal, an account-wide one, or its own used-up quota.
            assert!(
                model.refused(Some(group), now)
                    || model.reset(Some(group), now).is_some()
                    || model.holds.held_until(Some(group), now).is_some(),
                "{at}: {name} parked by another group"
            );
        }
    }
}

/// Every hold of a group is one a refusal or usage gave that very group.
fn check_explained(model: &Model, now: i64, at: &str) {
    for (group, until) in model.holds.groups.iter().filter(|(_, until)| **until > now) {
        let explained = model.explained.get(group.as_str()).copied();
        assert!(explained >= Some(*until), "{at}: {group} held by another");
    }
}

/// One random sequence. `switching` also turns enforcement off and on.
#[allow(clippy::too_many_lines)]
async fn sequence(seed: u64, steps: u32, enforced: bool, switching: bool, seen: &mut Seen) {
    let mut rng = Rng(seed);
    let mut world = World::new().await;
    world.enforce(enforced);
    let mut model = Model::default();
    let mut actor = None;
    for step in 0..steps {
        let at = format!("seed {seed}, step {step}");
        let turn = rng.below(20);
        // Refusals of an unknown model hold everything, so they are rarer.
        let known = turn <= 3 && rng.below(6) > 0;
        let pick = usize::try_from(rng.below(if known { 2 } else { 3 })).unwrap();
        let (session, _, group) = SESSIONS[pick];
        let now = world.now();
        match turn {
            0..=2 => {
                world.refuse(session).await;
                model.refuse(group, now);
                seen.refusals += 1;
            }
            3 => {
                // A refusal racing another refusal, or a dispatch.
                let (other, _, other_group) = SESSIONS[(pick + 1) % 3];
                model.refuse(group, now);
                seen.refusals += 1;
                if rng.below(2) == 0 {
                    tokio::join!(world.refuse(session), world.refuse(other));
                    model.refuse(other_group, now);
                    seen.refusals += 1;
                } else {
                    let _ = tokio::join!(world.dispatch(session), world.refuse(session));
                }
            }
            4..=5 => {
                model.readable = rng.below(4) > 0;
                for (index, group) in GROUPS.into_iter().enumerate() {
                    model.resets[index] = (rng.below(2) == 0).then(|| {
                        let reset = now / 1000 * 1000 + rng.hours();
                        let end = model.explained.entry(group).or_insert(reset);
                        *end = reset.max(*end);
                        reset
                    });
                }
                world.usage(model.readable.then(|| usage(model.resets)));
            }
            6..=8 => world.at(now + rng.hours() / 4),
            9..=10 => {
                // Exactly at, or just before, the next end.
                let ends = model.holds.groups.values().chain(model.refused.values());
                let next = ends.copied().filter(|end| *end > now).min();
                world.at(next.map_or(now, |end| end - i64::from(rng.below(3) == 0)));
            }
            11 => {
                let kept = actor.clone().filter(|_| rng.below(2) == 0);
                seen.restarts += 1;
                seen.restored += u32::from(world.restart(kept).await);
                model.holds = QuotaHolds::default();
            }
            12 if rng.below(4) == 0 => {
                let control = world.control().await;
                let ok = AccountState::Ok;
                world
                    .controls
                    .enter(&control, ok, "owner_clear", None, None, false)
                    .await
                    .unwrap();
                model.refused.clear();
            }
            13 if switching => world.enforce(rng.below(2) == 0),
            _ => check_dispatch(&world, &model, pick, seen, &at).await,
        }
        // The actor may miss a change; the next one it gets carries it.
        if let Some(sent) = world.sent().filter(|_| rng.below(8) > 0) {
            actor = Some(sent);
        }
        model.holds = world.holds().await.unwrap_or_default();
        check_explained(&model, world.now(), &at);
    }
}

/// Run one sequence per seed on every core.
async fn sequences(seeds: std::ops::Range<u64>, enforced: bool, switching: bool) -> Seen {
    let mut runs = tokio::task::JoinSet::new();
    for seed in seeds {
        runs.spawn(async move {
            let mut seen = Seen::default();
            sequence(seed, 600, enforced, switching, &mut seen).await;
            seen
        });
    }
    let mut total = Seen::default();
    while let Some(seen) = runs.join_next().await {
        total.add(&seen.unwrap());
    }
    println!("enforced {enforced}, switching {switching}: {total:?}");
    total
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn randomized_sequences_never_run_a_refused_group_or_park_another() {
    let seen = sequences(0..10, true, false).await;
    assert!(seen.freed > 20 && seen.by_limit > 20 && seen.restored > 20);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn switched_off_every_dispatch_follows_the_durable_limit_exactly() {
    let seen = sequences(0..6, false, false).await;
    assert_eq!(seen.by_limit, seen.dispatches);
    let seen = sequences(1_000..1_006, true, true).await;
    assert!(seen.freed > 0 && seen.by_limit > 0);
}

/// The same rules over many more sequences; run it after changing them.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "takes minutes"]
async fn many_randomized_sequences() {
    sequences(10_000..10_400, true, false).await;
    sequences(20_000..20_100, false, false).await;
    sequences(30_000..30_100, true, true).await;
}
