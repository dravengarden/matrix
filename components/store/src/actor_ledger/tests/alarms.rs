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
    assert!(first.from_actor);
    assert_eq!(first.session_id.as_deref(), Some("x"));
    home.release_hold(hold.id)?.unwrap();
    assert!(guard::holds(&home.db)?.is_empty());
    assert_eq!(owed(&home)?, std::slice::from_ref(&first));

    // The same lane again is another alarm, and a late mark ends only the first.
    guard::hold(&home.db, ("session:x", "actor:notices:x"), ZERO, 6)?;
    home.alarms_told(&[first.id], 7)?;
    let left = owed(&home)?;
    assert_eq!(left.len(), 1);
    assert_ne!(left[0].id, first.id);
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
    home.alarms_told(&[both[0].id], 100)?;
    assert_eq!(home.prune_alarms(100)?, 0, "not before its time");
    assert_eq!(home.prune_alarms(i64::MAX)?, 1);
    assert_eq!(owed(&home)?, both[1..], "nobody has accepted it");
    Ok(())
}
