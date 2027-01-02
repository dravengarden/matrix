use super::*;
use tokio::io::{AsyncReadExt, DuplexStream};

async fn pair(room: usize) -> (Wire<DuplexStream>, DuplexStream) {
    let (near, far) = tokio::io::duplex(room);
    let ws = WebSocketStream::from_raw_socket(Gated::new(near), Role::Server, Some(config())).await;
    (Wire::new(ws), far)
}
fn quiet() -> Task<'static> {
    Task::from_waker(Waker::noop())
}
async fn peer(far: DuplexStream) -> WebSocketStream<DuplexStream> {
    let config = WebSocketConfig::default()
        .max_frame_size(None)
        .max_message_size(None);
    WebSocketStream::from_raw_socket(far, Role::Client, Some(config)).await
}
async fn lease(wire: &Mutex<Wire<DuplexStream>>, text: &str) -> io::Result<()> {
    let mut at = 0;
    while at < text.len() {
        let n = poll_fn(|cx| wire.lock().unwrap().leased(cx, &text.as_bytes()[at..])).await?;
        assert!(n > 0);
        at += n;
    }
    Ok(())
}

#[tasks::test]
async fn every_size_and_every_room_keeps_the_frame() {
    for size in [2, 3, 125, 126, 127, 65_535, 65_536, 200_000] {
        for room in [1, 2, 3, 9, 10, 11, 1000, 300_000] {
            if size / room > 70_000 {
                continue;
            }
            let (wire, far) = pair(room).await;
            let (wire, text) = (Mutex::new(wire), "x".repeat(size));
            let mut far = peer(far).await;
            let (sent, got) = tokio::join!(lease(&wire, &text), far.next());
            sent.unwrap();
            assert_eq!(got.unwrap().unwrap().to_text().unwrap(), text);
            assert!(!wire.lock().unwrap().ws.get_ref().shut);
        }
    }
}

#[tasks::test]
async fn nothing_left_is_told_as_nothing() {
    let (mut wire, mut far) = pair(8).await;
    // The first control fills the line, so the lease cannot begin.
    wire.control(b"0123456789").unwrap();
    assert!(wire.leased(&mut quiet(), b"prompt").is_pending());
    assert!(wire.part.is_none());
    let mut bytes = [0; 8];
    far.read_exact(&mut bytes).await.unwrap();
    assert_eq!(&bytes, b"\x81\x0a012345");
    poll_fn(|cx| wire.drain(cx)).await.unwrap();
    assert!(wire.queue.is_empty());
    let mut rest = [0; 4];
    far.read_exact(&mut rest).await.unwrap();
    assert_eq!(&rest, b"6789");
}

/// One attempt behind a slow reader leaves nothing for a later drain.
#[tasks::test]
async fn an_attempt_goes_now_or_never() {
    let (wire, far) = pair(8).await;
    let mut far = peer(far).await;
    let (closed, _open) = oneshot::channel();
    let mut line = Controls {
        floor: floor::Floor::open(None, "", ""),
        challenge: None,
        socket: Arc::new(Mutex::new(wire)),
        _closed: closed,
    };
    let socket = line.socket.clone();
    line.control("0123456789").unwrap();
    assert_eq!(line.attempt("question"), Ok(false));
    let drained = async || {
        while !socket.lock().unwrap().queue.is_empty() {
            poll_fn(|cx| socket.lock().unwrap().drain(cx))
                .await
                .unwrap();
        }
    };
    let ((), got) = tokio::join!(drained(), far.next());
    assert_eq!(got.unwrap().unwrap().to_text().unwrap(), "0123456789");
    // Full, but without a queue: also then nothing is kept.
    line.control("123456").unwrap();
    assert_eq!(line.attempt("question"), Ok(false));
    assert!(socket.lock().unwrap().queue.is_empty());
    assert_eq!(
        far.next().await.unwrap().unwrap().to_text().unwrap(),
        "123456"
    );
    // With room it goes, and nothing else came before it.
    assert_eq!(line.attempt("now"), Ok(true));
    assert_eq!(far.next().await.unwrap().unwrap().to_text().unwrap(), "now");
}

#[tasks::test]
async fn header_only_counts_as_begun() {
    let (mut wire, _far) = pair(1).await;
    assert!(matches!(
        wire.leased(&mut quiet(), b"prompt"),
        Poll::Ready(Ok(1))
    ));
    assert!(wire.leased(&mut quiet(), b"rompt").is_pending());
    // No other frame may enter now, whoever asks.
    assert!(matches!(wire.control(b"{}"), Err(Error::Closed)));
    assert!(matches!(
        wire.leased(&mut quiet(), b"rompt"),
        Poll::Ready(Err(_))
    ));
}

/// Pings during an unfinished frame must be answered after it.
#[tasks::test]
async fn pong_waits_for_the_end_of_the_frame() {
    for queued in [false, true] {
        let (wire, far) = pair(100).await;
        let wire = Arc::new(Mutex::new(wire));
        let text = "x".repeat(100_000);
        let mut far = peer(far).await;
        if queued {
            wire.lock().unwrap().control(text.as_bytes()).unwrap();
        } else {
            assert!(matches!(
                wire.lock().unwrap().leased(&mut quiet(), text.as_bytes()),
                Poll::Ready(Ok(90))
            ));
        }
        for _ in 0..50 {
            far.send(Message::Ping(b"ping".to_vec().into()))
                .await
                .unwrap();
            assert!(matches!(
                poll_fn(|cx| wire.lock().unwrap().next(cx)).await,
                Some(Ok(Message::Ping(_)))
            ));
        }
        let server = wire.clone();
        let serving = tasks::spawn(async move {
            loop {
                tokio::select! {
                    r = poll_fn(|cx| server.lock().unwrap().drain(cx)) => r.unwrap(),
                    _ = poll_fn(|cx| server.lock().unwrap().next(cx)) => {}
                }
            }
        });
        let rest = async {
            if !queued {
                let mut at = 90;
                while at < text.len() {
                    at += poll_fn(|cx| wire.lock().unwrap().leased(cx, &text.as_bytes()[at..]))
                        .await
                        .unwrap();
                }
            }
        };
        let read = async {
            assert_eq!(far.next().await.unwrap().unwrap().to_text().unwrap(), text);
            assert!(matches!(
                timeout(Duration::from_secs(5), far.next()).await,
                Ok(Some(Ok(Message::Pong(_))))
            ));
        };
        tokio::join!(rest, read);
        serving.abort();
    }
}

#[tasks::test]
async fn queue_is_bounded_ordered_and_drained() {
    let (wire, far) = pair(1000).await;
    let wire = Arc::new(Mutex::new(wire));
    let part = "y".repeat(1 << 20);
    let mut taken = 0;
    loop {
        match wire
            .lock()
            .unwrap()
            .control(format!("{taken}{part}").as_bytes())
        {
            Ok(()) => taken += 1,
            Err(Error::Busy) => break,
            Err(e) => panic!("{e:?}"),
        }
    }
    assert!((15..=17).contains(&taken), "{taken}");
    assert!(wire.lock().unwrap().queue.len() <= QUEUE);
    let server = wire.clone();
    let serving = tasks::spawn(async move {
        loop {
            poll_fn(|cx| server.lock().unwrap().drain(cx))
                .await
                .unwrap();
        }
    });
    let mut far = peer(far).await;
    // The lease comes last and is woken without a timer.
    let read = async {
        for n in 0..taken {
            let got = far.next().await.unwrap().unwrap();
            assert_eq!(got.to_text().unwrap(), format!("{n}{part}"));
        }
        far.next().await.unwrap().unwrap()
    };
    let (sent, last) = timeout(Duration::from_secs(60), async {
        tokio::join!(lease(&wire, "prompt"), read)
    })
    .await
    .unwrap();
    sent.unwrap();
    assert_eq!(last.to_text().unwrap(), "prompt");
    assert!(!wire.lock().unwrap().stuck(Duration::ZERO));
    serving.abort();
}

#[tasks::test]
async fn a_reader_that_takes_nothing_is_stuck() {
    let (mut wire, _far) = pair(10).await;
    assert!(!wire.stuck(Duration::ZERO));
    wire.control(&[b'x'; 40]).unwrap();
    assert!(wire.stuck(Duration::ZERO) && !wire.stuck(Duration::from_secs(5)));
}
