//! What the controls say about an account's quota, recorded before the
//! decision was taken out of them. A changed digest is a changed answer.
use super::quota_hold_tests::{HOUR, Rng, SESSIONS, START, World, usage};
use super::*;
use sha2::Sha256;

const STEPS: u32 = 1_500;
const RECORDED: &str = "ac268dd085115ea647dbab19473e5440d59e3019552b1f1c802800b80ac22690";

/// A session of a named Claude account beside the Antigravity ones.
fn claude() -> SessionMeta {
    let mut meta = crate::store::fixtures::session("claude");
    meta.provider = "claude-code".into();
    meta.provider_account_id = ACCOUNT.parse().unwrap();
    meta.machine_id = "ovh".into();
    meta.owner_user_id = Some("owner".into());
    meta
}

fn random_state(rng: &mut Rng) -> AccountState {
    [
        AccountState::Ok,
        AccountState::VerificationRequired,
        AccountState::RateLimited,
        AccountState::RateLimited,
        AccountState::Suspended,
        AccountState::Blocked,
        AccountState::UnknownRefusal,
        AccountState::NeedsAttention,
    ][usize::try_from(rng.below(8)).unwrap()]
}

/// Every answer about every session, and the record they were given for.
async fn answers(world: &World) -> String {
    let now = world.now();
    let controls = &world.controls;
    let record = world.control().await;
    let mut out = format!(
        "{:?} {} {:?} {}|",
        record.state, record.reason, record.until_ms, record.revision
    );
    let metas = SESSIONS
        .map(|(id, _, _)| meta(&world.fake, id))
        .into_iter()
        .chain([claude()]);
    for meta in metas {
        out += &format!(
            "{:?} {:?};",
            controls.inspect_quota_hold(&meta, now),
            controls.gate(&meta)
        );
    }
    out += &format!(
        "{} {}",
        controls.account_is_stopped(ACCOUNT),
        controls.account_has_active_issue(ACCOUNT, now)
    );
    out
}

async fn record(url: &str) -> String {
    let mut rng = Rng(7);
    let mut world = World::on(url).await;
    let mut actor = None;
    let mut digest = Sha256::new();
    let mut seen = [0_u32; 4];
    for _ in 0..STEPS {
        let now = world.now();
        let (session, _, _) = SESSIONS[usize::try_from(rng.below(3)).unwrap()];
        let mut result = Ok(());
        match rng.below(16) {
            0..=2 => world.refuse(session).await,
            3..=4 => {
                let mut reset = || {
                    (rng.below(2) == 0).then(|| {
                        now / 1000 * 1000 + rng.hours() - i64::from(rng.below(3) == 0) * 6 * HOUR
                    })
                };
                let resets = [reset(), reset()];
                world.usage((rng.below(4) > 0).then(|| usage(resets)));
            }
            5..=8 => world.at(now + rng.hours() / 4),
            9 => {
                let kept = actor.clone().filter(|_| rng.below(2) == 0);
                world.restart(kept).await;
            }
            10 => world.enforce(rng.below(3) > 0),
            11 => {
                let next = random_state(&mut rng);
                let reason = [
                    "rate_limited",
                    "rate_limited:gemini",
                    "rate_limited:claude_gpt",
                    "owner_clear",
                ][usize::try_from(rng.below(4)).unwrap()];
                let until = (rng.below(4) > 0).then(|| now + rng.hours() - HOUR);
                let control = world.control().await;
                world
                    .controls
                    .enter(&control, next, reason, until, None, false)
                    .await
                    .unwrap();
            }
            _ => result = world.dispatch(session).await,
        }
        if let Some(sent) = world.sent().filter(|_| rng.below(8) > 0) {
            actor = Some(sent);
        }
        let answer = answers(&world).await;
        seen[0] += u32::from(answer.contains("Confirmed("));
        seen[1] += u32::from(answer.contains("None { control_revision"));
        seen[2] += u32::from(answer.ends_with("true true"));
        seen[3] += u32::from(result.is_err());
        digest.update(format!("{result:?}|{answer}\n"));
    }
    assert!(seen.iter().all(|count| *count > 50), "{seen:?}");
    format!("{:x}", digest.finalize())
}

#[tokio::test]
async fn the_answers_about_a_quota_outage_are_the_recorded_ones() {
    assert_eq!(record("sqlite::memory:").await, RECORDED);
}

/// Nothing is said for an account whose record is not known for certain.
#[tokio::test]
async fn an_unproven_record_confirms_no_outage_and_no_absence() {
    let world = World::on("sqlite::memory:").await;
    world.refuse("s1").await;
    let meta = meta(&world.fake, "s1");
    let now = START;
    let inspect = || world.controls.inspect_quota_hold(&meta, now);
    assert!(matches!(inspect(), QuotaHoldCheck::Confirmed(_)));
    let pending = &world.controls.cache.pending_signals;
    pending.lock().insert(ACCOUNT.into(), 1);
    assert_eq!(inspect(), QuotaHoldCheck::Unknown);
    pending.lock().clear();
    world.controls.cache.loaded.store(false, Ordering::Release);
    assert_eq!(inspect(), QuotaHoldCheck::Unknown);
    assert!(!world.controls.account_is_stopped(ACCOUNT));
    assert!(!world.controls.account_has_active_issue(ACCOUNT, now));
    let mut free = meta.clone();
    free.provider = "codex".into();
    world.controls.cache.loaded.store(true, Ordering::Release);
    assert_eq!(
        world.controls.inspect_quota_hold(&free, now),
        QuotaHoldCheck::Unknown
    );
}

/// A session that does not exist yet waits like one that has its model.
#[tokio::test]
async fn a_new_session_would_wait_for_the_quota_of_its_model() {
    let world = World::on("sqlite::memory:").await;
    world.refuse("s1").await;
    let known = meta(&world.fake, "s1");
    let mut new = known.clone();
    new.id = "not-there".into();
    let ask = |of: &SessionMeta, model| world.controls.inspect_new_session_hold(of, model, START);
    let waits = world.controls.inspect_quota_hold(&known, START);
    assert!(matches!(waits, QuotaHoldCheck::Confirmed(_)));
    assert_eq!(ask(&new, Some("gemini-4-neon")), waits);
    assert_eq!(ask(&new, None), waits);
    let other = ask(&new, Some("claude-opus-5-5"));
    assert!(matches!(other, QuotaHoldCheck::None { .. }));
    new.provider = "codex".into();
    assert_eq!(ask(&new, None), QuotaHoldCheck::Unknown);
}

/// What a usage reading can do for a Claude account: nothing while it is held
/// or limited, and a missing or old one no more than today at any time.
#[tokio::test]
async fn no_usage_reading_lets_a_held_claude_account_send() {
    let old = usage([Some(START - HOUR), Some(START - HOUR)]);
    let free = usage([None, None]);
    let used_up = usage([Some(START + HOUR), Some(START + HOUR)]);
    for state in AccountState::ALL {
        for until in [None, Some(START + 1), Some(START)] {
            let mut results = Vec::new();
            for reading in [None, Some(&old), Some(&free), Some(&used_up)] {
                let world = World::on("sqlite::memory:").await;
                let sessions = &world.fake.sessions;
                sessions.lock().insert("claude".into(), (claude(), false));
                let record = initial(ACCOUNT, "owner", "claude-code");
                world
                    .controls
                    .enter(&record, state, "rate_limited", until, None, false)
                    .await
                    .unwrap();
                world.usage(reading.cloned());
                let before = world.control().await;
                let sent = world.dispatch("claude").await.is_ok();
                let after = world.control().await;
                let ended = state == AccountState::RateLimited && until == Some(START);
                if !ended {
                    assert_eq!(sent, state == AccountState::Ok, "{state:?} {until:?}");
                    assert_eq!(after, before, "{state:?} {until:?}");
                }
                results.push((sent, after.state, after.reason, after.until_ms));
            }
            // A missing, an old and a free reading are one answer. Only a
            // limit that has ended by itself is lifted without a reading.
            assert_eq!(results[0], results[1], "{state:?} {until:?}");
            assert_eq!(results[0], results[2], "{state:?} {until:?}");
        }
    }
}
