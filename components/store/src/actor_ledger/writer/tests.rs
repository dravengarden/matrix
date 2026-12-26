use super::*;

const BACKGROUND: WriteClass = WriteClass::Background { bytes: 100 };

/// The queue alone, so that no writer takes anything in between.
#[test]
fn only_gathering_background_work_makes_room() -> Result<()> {
    let job = || -> Work { work(|_| Ok(()), |_| ()) };
    let refused = |queue: &Queue| queue.push_now(job()).unwrap_err().is::<LedgerBusy>();

    let queue = Queue::default();
    queue.push(BACKGROUND, job())?;
    queue.push(BACKGROUND, job())?;
    queue.push_now(job())?;
    assert!(refused(&queue), "one at a time");
    let taken = |next| match next {
        Next::Commit(jobs) => jobs.len(),
        _ => 0,
    };
    assert_eq!(taken(queue.next()), 1, "first, and in a commit of its own");
    assert!(refused(&queue), "the writer works");
    assert_eq!(taken(queue.next()), 2, "the others are not lost");
    assert!(refused(&queue));

    for class in [WriteClass::Command, WriteClass::Control] {
        let queue = Queue::default();
        queue.push(class, job())?;
        assert!(refused(&queue));
        assert_eq!(taken(queue.next()), 1, "nothing of it was accepted");
    }
    let queue = Queue::default();
    queue.push_outside(Box::new(|_| ()))?;
    assert!(refused(&queue));
    assert!(matches!(queue.next(), Next::Outside(_)));
    assert!(refused(&queue));

    let queue = Queue::default();
    queue.waiting.lock().closed = true;
    let closed = queue.push_now(job()).unwrap_err();
    assert_eq!(closed.to_string(), "ledger closed");
    Ok(())
}

/// A hanging write is seen also if nothing but this one waits.
#[test]
fn a_write_that_must_not_wait_counts_as_owed() -> Result<()> {
    let queue = Queue::default();
    assert!(queue.waiting.lock().progress.owed_since.is_none());
    queue.push_now(work(|_| Ok(()), |_| ()))?;
    assert!(queue.waiting.lock().progress.owed_since.is_some());
    Ok(())
}
