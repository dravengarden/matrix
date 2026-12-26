//! Frozen client. Keep these calls intact on compatible additions.
use crate::ledger::{Authority, Class, Outcome, Sent, Tables, Turn, Writer, read_object};
use anyhow::{Result, ensure};
use tempfile::tempdir;

struct Rows;
impl Tables for Rows {
    const NAME: &'static str = "rows";
}

fn check(scope: &str, sender: Option<&str>, recipient: &str, bytes: &[u8]) -> Result<()> {
    ensure!(scope == "a" && sender.is_none_or(|id| id == "first"));
    ensure!(!recipient.is_empty() && bytes == b"{}", "invalid input");
    Ok(())
}

fn request(epoch: i64) -> Turn<'static> {
    Turn::new(
        &Authority::new("a", "device", 1),
        "first",
        epoch,
        0,
        "op",
        [1; 32],
        chrono::Utc::now().timestamp_millis(),
    )
}

#[test]
fn atomic_turn_survives_reopen_and_replay() -> Result<()> {
    let dir = tempdir()?;
    let open = || Writer::open(dir.path(), 10, 65536, None, &[], &[], check);
    let mut writer = open()?;
    let object = writer.stage(b"object")?;
    let digest = object.digest().to_owned();
    let mut turn = request(writer.epoch()?);
    turn.component("one");
    turn.keep(object);
    turn.send("second", b"{}");
    turn.wake(1, b"{}");
    turn.intent("action", Class::Unverifiable, b"{}", 10);
    let receipt = writer.commit::<Rows>(turn, b"state", |rows| {
        rows.hold_staged("row", &digest)?;
        ensure!(matches!(rows.send("one", "third", b"{}")?, Sent::Queued));
        Ok(())
    })?;
    assert!(!receipt.replay);
    assert_eq!(receipt.revision, 1);
    drop(writer);
    let mut writer = open()?;
    assert_eq!(read_object(dir.path(), &digest)?, b"object");
    let replay = writer.commit::<Rows>(request(writer.epoch()?), b"state", |_| {
        panic!("replayed rows")
    })?;
    assert!(replay.replay);
    assert_eq!(replay.id, receipt.id);
    let mut actors = writer
        .due(chrono::Utc::now().timestamp_millis(), 10)?
        .into_iter()
        .map(|d| d.actor)
        .collect::<Vec<_>>();
    actors.sort();
    assert_eq!(actors, ["first", "second", "third"]);
    assert!(writer.holds()?.is_empty());
    let previous = writer.attempt(&Authority::new("a", "device", 1), "action")?;
    let attempt = writer.start(&previous)?;
    writer.mark_may_have_sent(&attempt)?;
    writer.complete(&attempt, Outcome::Applied, 10)
}

#[test]
fn rejection_rolls_back_all_queued_work_and_revision() -> Result<()> {
    let dir = tempdir()?;
    let mut writer = Writer::open(dir.path(), 10, 65536, None, &[], &[], check)?;
    let epoch = writer.epoch()?;
    for source in ["message", "wake", "rows"] {
        let mut turn = request(epoch);
        turn.send("second", b"{}");
        match source {
            "message" => turn.send("third", b"null"),
            "wake" => turn.wake(1, b"null"),
            _ => {}
        }
        let result = writer.commit::<Rows>(turn, b"state", |rows| {
            ensure!(source == "rows");
            let _ = rows.send("one", "third", b"null")?;
            Ok(())
        });
        assert_eq!(result.err().unwrap().to_string(), "invalid input");
        assert!(
            writer
                .due(chrono::Utc::now().timestamp_millis(), 10)?
                .is_empty()
        );
    }
    assert!(
        !writer
            .commit::<Rows>(request(epoch), b"state", |_| Ok(()))?
            .replay
    );
    Ok(())
}

#[test]
fn stale_epoch_and_revoked_authority_cannot_commit() -> Result<()> {
    let dir = tempdir()?;
    let mut writer = Writer::open(dir.path(), 10, 65536, None, &[], &[], check)?;
    let epoch = writer.epoch()?;
    assert!(
        writer
            .commit::<Rows>(request(epoch + 1), b"", |_| Ok(()))
            .is_err()
    );
    drop(writer);
    let mut writer = Writer::open(dir.path(), 10, 65536, None, &[], &[("device", 2)], check)?;
    assert!(
        writer
            .commit::<Rows>(request(writer.epoch()?), b"", |_| Ok(()))
            .is_err()
    );
    Ok(())
}

fn dropped_failure(reject_message: bool) -> Result<()> {
    use crate::actor_ledger::LedgerReads as _;

    let dir = tempdir()?;
    let mut writer = Writer::open(dir.path(), 10, 65536, None, &[], &[], check)?;
    let epoch = writer.epoch()?;
    let object = writer.stage(b"held")?;
    let mut turn = request(epoch);
    turn.send("second", b"{}");
    let result = writer.commit::<Rows>(turn, b"state", |rows| {
        rows.hold("previous", object)?;
        if reject_message {
            assert!(rows.send("one", "third", b"null").is_err());
        } else {
            assert!(rows.hold_staged("missing", &"0".repeat(64)).is_err());
        }
        rows.release("other")?;
        Ok(())
    });
    assert!(result.is_err());
    assert!(writer.due(i64::MAX, 10)?.is_empty());
    let count: i64 =
        writer
            .writer
            .db()
            .query_row("SELECT count(*) FROM core_objects", [], |row| row.get(0))?;
    assert_eq!(count, 0);
    let retry = writer.commit::<Rows>(request(epoch), b"state", |rows| {
        ensure!(matches!(rows.send("one", "third", b"{}")?, Sent::Queued));
        Ok(())
    })?;
    assert!(!retry.replay);
    assert_eq!(retry.revision, 1);
    assert_eq!(writer.due(i64::MAX, 10)?.len(), 1);
    Ok(())
}

#[test]
fn dropped_rejection_aborts_commit() -> Result<()> {
    dropped_failure(true)
}

#[test]
fn dropped_unknown_digest_aborts_commit() -> Result<()> {
    dropped_failure(false)
}

#[test]
fn invalid_domain_aborts_before_rows() -> Result<()> {
    struct Empty;
    impl Tables for Empty {
        const NAME: &'static str = "";
    }
    struct Malformed;
    impl Tables for Malformed {
        const NAME: &'static str = "My Rows";
    }
    let dir = tempdir()?;
    let mut writer = Writer::open(dir.path(), 10, 65536, None, &[], &[], check)?;
    let epoch = writer.epoch()?;
    let empty = writer.commit::<Empty>(request(epoch), b"", |_| {
        panic!("invalid domain reached rows")
    });
    assert_eq!(empty.err().unwrap().to_string(), "invalid Core domain");
    let malformed = writer.commit::<Malformed>(request(epoch), b"", |_| {
        panic!("invalid domain reached rows")
    });
    assert_eq!(malformed.err().unwrap().to_string(), "invalid Core domain");
    assert!(
        !writer
            .commit::<Rows>(request(epoch), b"", |_| Ok(()))?
            .replay
    );
    Ok(())
}
