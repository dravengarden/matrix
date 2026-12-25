use super::super::guard::{self, HoldReason, Zero};
use super::*;

const ZERO: Zero = Zero {
    reason: HoldReason::Lane,
    points: 600,
    until_ms: None,
    enforced: true,
};

fn owed(home: &HomeWriter) -> Result<Vec<OwedAlarm>> {
    owed_alarms(&home.db, 10)
}

#[test]
fn an_alarm_outlives_the_release_of_its_hold() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    guard::hold(&home.db, ("session:x", "actor:notices:x"), ZERO, 5)?;
    let hold = guard::holds(&home.db)?.remove(0);
    let first = owed(&home)?.remove(0);
    assert!(first.waits);
    assert_eq!(first.session_id.as_deref(), Some("x"));
    home.release_hold(hold.id)?.unwrap();
    assert!(guard::holds(&home.db)?.is_empty());
    assert_eq!(owed(&home)?, std::slice::from_ref(&first));

    // The same lane again is another alarm, and a late mark ends only the first.
    guard::hold(&home.db, ("session:x", "actor:notices:x"), ZERO, 6)?;
    home.alarms_told(&[(first.id, false)], 7)?;
    let left = owed(&home)?;
    assert_eq!(left.len(), 2);
    assert_ne!(left[0].id, first.id);
    assert_eq!(left[0].ended_at_ms, None);
    // Now that the beginning of the first was told, its end is owed too.
    assert_eq!(left[1].id, first.id);
    assert!(left[1].ended_at_ms.is_some());
    home.alarms_told(&[(first.id, true)], 8)?;
    assert_eq!(owed(&home)?, left[..1]);
    Ok(())
}

#[test]
fn a_mark_ends_no_hold_and_takes_only_what_is_owed() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    guard::hold(&home.db, ("session:x", "actor:notices:x"), ZERO, 5)?;
    let first = owed(&home)?.remove(0);
    // An end that has not come, and an alarm that does not exist.
    home.alarms_told(&[(first.id, true), (first.id + 1, false)], 6)?;
    assert_eq!(owed(&home)?, std::slice::from_ref(&first));
    home.alarms_told(&[(first.id, false)], 7)?;
    assert_eq!(owed(&home)?, []);
    assert_eq!(
        guard::holds(&home.db)?.len(),
        1,
        "it still waits for the owner"
    );
    // Its end can still be told, however long that takes.
    assert_eq!(home.prune_alarms(i64::MAX)?, 0);
    let hold = guard::holds(&home.db)?.remove(0);
    home.release_hold(hold.id)?.unwrap();
    assert_eq!(owed(&home)?.len(), 1);
    assert_eq!(home.prune_alarms(i64::MAX)?, 0);
    home.alarms_told(&[(first.id, true)], 8)?;
    assert_eq!(home.prune_alarms(i64::MAX)?, 1);
    Ok(())
}

#[test]
fn one_without_a_hold_has_no_end() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let zero = Zero {
        reason: HoldReason::Attempts,
        ..ZERO
    };
    guard::alarm(&home.db, ("session:x", "actor:notices:x"), zero, None, 5)?;
    let row = owed(&home)?.remove(0);
    assert!(row.waits);
    home.alarms_told(&[row.told()], 6)?;
    assert_eq!(owed(&home)?, []);
    assert_eq!(home.prune_alarms(i64::MAX)?, 1);
    Ok(())
}

#[test]
fn a_slowed_lane_that_goes_quiet_ends_once_and_the_next_storm_is_told_again() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    let now = now_ms();
    home.use_up("session:x", Source::Wakes)?;
    home.use_up("session:x", Source::Actor("notices:x".into()))?;
    let begun = owed(&home)?;
    assert_eq!(
        begun.iter().map(|it| it.waits).collect::<Vec<_>>(),
        [false, true]
    );
    let told: Vec<_> = begun.iter().map(OwedAlarm::told).collect();
    home.alarms_told(&told, now)?;

    // Its time comes again and again while it is slowed. Half of 600 points is back
    // after half an hour.
    let minute = 60_000;
    assert_eq!(home.end_recovered_holds(now + 25 * minute)?, 0);
    assert_eq!(owed(&home)?, []);
    assert_eq!(home.end_recovered_holds(now + 31 * minute)?, 1);
    assert_eq!(
        home.end_recovered_holds(i64::MAX)?,
        0,
        "never what waits for the owner"
    );
    let ended = owed(&home)?;
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].id, begun[0].id);
    assert_eq!(ended[0].ended_at_ms, Some(now + 31 * minute));

    home.use_up("session:x", Source::Wakes)?;
    let again = owed(&home)?;
    assert_eq!(again.len(), 2);
    assert_ne!(again[0].id, begun[0].id);
    Ok(())
}

#[test]
fn a_note_ends_by_itself_even_where_a_hold_would_wait_for_the_owner() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let use_all = |home: &mut HomeWriter| -> Result<()> {
        home.use_up("session:x", Source::Actor("notices:x".into()))?;
        for _ in 0..40 {
            guard::prompts::charge(&home.db, "session:x", now_ms())?;
        }
        Ok(())
    };
    // The ledger is not marked for the guard, so nothing waits.
    use_all(&mut home)?;
    assert_eq!(home.end_recovered_holds(now_ms())?, 0);
    let day = 24 * 3_600_000;
    assert_eq!(home.end_recovered_holds(now_ms() + day)?, 2);

    home.enforce_guard()?;
    use_all(&mut home)?;
    assert_eq!(home.end_recovered_holds(now_ms() + day)?, 0);
    assert_eq!(guard::holds(&home.db)?.len(), 2);
    Ok(())
}

#[test]
fn a_recovery_by_use_ends_the_note_and_the_hold() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let key = ("session:x", "wakes");
    let zero = |enforced| Zero {
        until_ms: Some(1),
        enforced,
        ..ZERO
    };
    guard::hold(&home.db, key, zero(false), 1)?;
    guard::hold(&home.db, key, zero(true), 2)?;
    let both = owed(&home)?;
    assert_eq!(both.len(), 2);
    let told: Vec<_> = both.iter().map(OwedAlarm::told).collect();
    home.alarms_told(&told, 3)?;
    let lane = Lane {
        actor: key.0.into(),
        source: Source::Wakes,
    };
    guard::pay(&home.db, &lane, 1, now_ms())?;
    assert!(guard::holds(&home.db)?.is_empty());
    assert_eq!(owed(&home)?.len(), 2);
    Ok(())
}

#[test]
fn what_an_automation_asks_of_itself_and_automatic_prompts_wait_for_the_owner() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    home.use_up("automation:x", Source::Wakes)?;
    for _ in 0..40 {
        guard::prompts::charge(&home.db, "session:x", now_ms())?;
    }
    let owed = owed(&home)?;
    assert_eq!(owed.len(), 2);
    assert!(owed.iter().all(|it| it.waits && it.enforced), "{owed:?}");
    Ok(())
}

#[test]
fn only_what_was_told_is_removed_after_its_time() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    for at_ms in [1, 2] {
        guard::hold(&home.db, ("session:x", "actor:notices:x"), ZERO, at_ms)?;
        let hold = guard::holds(&home.db)?.remove(0);
        home.release_hold(hold.id)?.unwrap();
    }
    let both = owed(&home)?;
    home.alarms_told(&[(both[0].id, false), (both[0].id, true)], 100)?;
    assert_eq!(home.prune_alarms(100)?, 0, "not before its time");
    assert_eq!(home.prune_alarms(i64::MAX)?, 1);
    assert_eq!(owed(&home)?, both[1..], "nobody has accepted it");
    Ok(())
}
