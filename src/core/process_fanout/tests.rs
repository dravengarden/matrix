use super::*;
use Message::*;

#[test]
fn audience_uses_the_first_known_identity() {
    let own = Identity {
        owner: Some("a"),
        automation: false,
    };
    let run = Identity {
        automation: true,
        ..own
    };
    let unowned = Identity { owner: None, ..own };
    let cases = [
        (Usage, [true, true, true]),
        (Machines, [true, true, true]),
        (PublicError, [true, true, true]),
        (AccountUsageChanged("a"), [true, false, false]),
        (CallApproval { current: None }, [false, false, false]),
        (CallApproval { current: Some(own) }, [true, false, true]),
        (CallApproval { current: Some(run) }, [true, false, false]),
        (
            CallApproval {
                current: Some(unowned),
            },
            [true, true, true],
        ),
        (
            CallApproval {
                current: Some(Identity { owner: None, ..run }),
            },
            [false, false, false],
        ),
    ];
    for (message, expected) in cases {
        check(message, expected);
    }
    let error = |current, left_out, captured| SessionError {
        current,
        left_out,
        captured,
    };
    check(
        error(Some(run), Some(own), Some(unowned)),
        [true, false, false],
    );
    check(error(None, Some(own), Some(unowned)), [true, false, true]);
    check(error(None, Some(run), None), [true, false, false]);
    check(error(None, None, Some(own)), [true, false, true]);
    check(error(None, None, Some(run)), [true, false, false]);
    check(error(None, None, Some(unowned)), [true, true, true]);
    check(error(None, None, None), [false, false, true]);
}

fn check(message: Message<'_>, expected: [bool; 3]) {
    let viewers = [("a", false), ("b", false), ("c", true)];
    for ((user, sees_all), allowed) in viewers.into_iter().zip(expected) {
        assert_eq!(
            receives(Viewer { user, sees_all }, &message),
            allowed,
            "{message:?} for {user}"
        );
    }
}

#[tokio::test]
async fn concurrent_publishers_share_one_order() {
    let publisher = Publisher::new(|_: &(usize, usize)| true);
    let mut first = publisher.subscribe();
    let mut second = publisher.client();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for source in 0..2 {
            let send = &publisher;
            let barrier = &start;
            scope.spawn(move || {
                barrier.wait();
                for i in 0..100 {
                    assert_eq!(send.send(Arc::new((source, i))).unwrap(), 2);
                }
            });
        }
    });
    drop(publisher);
    let mut counts = [0; 2];
    while let Ok(frame) = first.recv().await {
        assert!(Arc::ptr_eq(&frame, &second.recv().await.unwrap()));
        let (source, index) = *frame;
        assert_eq!(index, counts[source]);
        counts[source] += 1;
    }
    assert_eq!(counts, [100, 100]);
    assert_eq!(second.recv().await, Err(RecvError::Closed));
}

#[tokio::test]
async fn stalled_client_ends_on_lag_and_releases_frames() {
    let publisher = Publisher::new(|value: &usize| *value != 0);
    let mut fast = publisher.subscribe();
    let mut stalled = publisher.client();
    let mut frames = Vec::new();
    for i in 1..=2048 {
        assert_eq!(publisher.send(Arc::new(0)).unwrap(), 0);
        let frame = Arc::new(i);
        frames.push(Arc::downgrade(&frame));
        publisher.send(frame).unwrap();
        assert_eq!(*fast.try_recv().unwrap(), i);
    }
    assert!(frames[..1024].iter().all(|frame| frame.upgrade().is_none()));
    assert_eq!(stalled.recv().await, Err(RecvError::Lagged(1024)));
    assert!(frames.iter().all(|frame| frame.upgrade().is_none()));
    let mut fresh = publisher.client();
    assert_eq!(publisher.send(Arc::new(2049)).unwrap(), 2);
    assert_eq!(stalled.recv().await, Err(RecvError::Closed));
    assert_eq!(*fresh.recv().await.unwrap(), 2049);
}
