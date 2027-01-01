use super::*;
use std::time::Duration;

fn installed(peer: &Machine, id: &str) -> Value {
    peer.sent()
        .into_iter()
        .find(|f| f["command"]["request"]["action"]["grant"]["parent_session_id"] == id)
        .expect("install")["command"]
        .clone()
}
fn ack(link: &Link<Store>, c: Connection, install: &Value, ok: bool) -> Value {
    let body = if ok {
        json!({"kind":"call_gateway"})
    } else {
        json!({"kind":"refused","reason":"unavailable"})
    };
    link.receive(c,&json!({"type":"event","event":{"event":"execution_response","request_id":install["request_id"],"response":body}}).to_string(),4).unwrap();
    install["request"]["action"]["grant"].clone()
}
fn ask(link: &Link<Store>, c: Connection, g: &Value, id: &str) -> Result<(), Error> {
    link.receive(c,&json!({"type":"event","event":{"event":"managed_call","grant":g,"request_id":id,"action":{"kind":"agent_status"}}}).to_string(),5)
}
fn answer(peer: &Machine, id: &str) -> Value {
    let replies: Vec<_> = peer
        .sent()
        .into_iter()
        .filter(|f| {
            f["command"]["command"] == "managed_call_reply" && f["command"]["request_id"] == id
        })
        .collect();
    assert_eq!(replies.len(), 1, "{id}");
    replies[0]["command"]["response"].clone()
}
#[test]
fn reconnect_replaces_grant_and_lost_machine_reinstalls() {
    let (store, link) = setup(Some("w"));
    run(async {
        link.enable_calls("svc".into(), |s, _| async move {
            json!({"parent":s.launch.session_id})
        })
        .unwrap();
        let first = Machine::new(&store, None);
        let a = open(&link, &first, "a", vec![worker(0)]).unwrap();
        let g = ack(&link, a, &installed(&first, "n-a"), true);
        ask(&link, a, &g, "ok").unwrap();
        tokio::task::yield_now().await;
        assert_eq!(answer(&first, "ok")["parent"], "n-a");
        let second = Machine::new(&store, None);
        let b = open(&link, &second, "b", vec![worker(0)]).unwrap();
        let h = ack(&link, b, &installed(&second, "n-a"), true);
        assert_ne!(g, h);
        assert!(matches!(ask(&link, a, &h, "foreign"), Err(Error::Stale)));
        ask(&link, b, &g, "old").unwrap();
        let mut forged = h.clone();
        forged["mcp"] = json!(true);
        ask(&link, b, &forged, "changed").unwrap();
        store.pause();
        ask(&link, b, &h, "held").unwrap();
        tokio::task::yield_now().await;
        for id in ["old", "changed", "held"] {
            assert_eq!(answer(&second, id)["state"], "error");
        }
        assert!(!store.kept().iter().any(|v| v.contains("agent_status")));
    });
}
#[test]
fn install_before_start_failure_does_not_prevent_start() {
    let (store, link) = setup(None);
    run(async {
        link.enable_calls("svc".into(), |_, _| async { json!(true) })
            .unwrap();
        let m = Machine::new(&store, None);
        let c = open(&link, &m, "a", vec![]).unwrap();
        unknown(link.start(&commit(&store, "start", Action::Start)).await);
        let sent = m.sent();
        assert!(
            sent.iter()
                .position(|v| v["command"]["command"] == "execution")
                .unwrap()
                < sent
                    .iter()
                    .position(|v| v["frame"]["type"] == "core_command")
                    .unwrap()
        );
        let g = ack(&link, c, &installed(&m, "n-a"), false);
        m.deliver(
            &link,
            c,
            &frame(json!({"type":"snapshot","worker":worker(0)})),
            5,
        )
        .unwrap();
        ask(&link, c, &g, "no").unwrap();
        assert_eq!(answer(&m, "no")["state"], "error");
    });
}
#[test]
fn limits_and_timeout_leave_line_free() {
    let store = Store::with_large_history(true);
    let link = store.link();
    link.enroll(enrollment()).unwrap();
    run(async {
        tokio::time::pause();
        link.enable_calls("svc".into(), |_, _| async {
            std::future::pending::<Value>().await
        })
        .unwrap();
        let m = Machine::new(&store, None);
        let c = open(&link, &m, "a", vec![]).unwrap();
        for n in 0..5 {
            let id = format!("n-{n}");
            link.bind(session(&id, None)).unwrap();
            let a = store.approve(Request {
                attempt: Attempt {
                    number: 0,
                    attempt_id: format!("s{n}"),
                    session: id.clone(),
                    epoch: 2,
                },
                action: Action::Start,
            });
            unknown(link.start(&a).await);
            let g = ack(&link, c, &installed(&m, &id), true);
            let mut w = worker(0);
            w["session_id"] = json!(id);
            w["launch"] = json!(session(&id, None).launch);
            m.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 5)
                .unwrap();
            for k in 0..2 {
                ask(&link, c, &g, &format!("q{n}{k}")).unwrap();
            }
            if n == 0 {
                ask(&link, c, &g, "third").unwrap();
            }
        }
        tokio::task::yield_now().await;
        for id in ["third", "q40", "q41"] {
            assert_eq!(answer(&m, id)["error"]["code"], "busy");
        }
        link.receive(c, r#"{"type":"heartbeat","sent_at_ms":6}"#, 6)
            .unwrap();
        tokio::time::advance(Duration::from_secs(9)).await;
        tokio::task::yield_now().await;
        for n in 0..4 {
            for k in 0..2 {
                assert_eq!(
                    answer(&m, &format!("q{n}{k}"))["error"]["admission"],
                    "unknown"
                );
            }
        }
    });
}

#[test]
fn protected_parent_cannot_use_a_previously_confirmed_grant() {
    let (store, link) = setup(Some("w"));
    run(async {
        link.enable_calls("svc".into(), |_, _| async { json!(true) })
            .unwrap();
        let m = Machine::new(&store, None);
        let c = open(&link, &m, "a", vec![worker(0)]).unwrap();
        let g = ack(&link, c, &installed(&m, "n-a"), true);
        store.pin_vendor(machine_link::Vendor::Anthropic);
        ask(&link, c, &g, "changed").unwrap();
        tokio::task::yield_now().await;
        assert_eq!(answer(&m, "changed")["state"], "error");
    });
}

#[test]
fn reply_overflow_keeps_partial_prompt_on_the_line() {
    for n in [8, 63, 66, 200] {
        let (store, link) = setup(Some("w"));
        run(async {
            // CPU throttling must not spend the fake account's 40 ms
            // deadline while the executor is descheduled.
            tokio::time::pause();
            link.enable_calls("svc".into(), |_, _| async {
                std::future::pending::<Value>().await
            })
            .unwrap();
            let m = Machine::new(&store, None);
            let c = open(&link, &m, "a", vec![worker(0)]).unwrap();
            let g = ack(&link, c, &installed(&m, "n-a"), true);
            let a = commit(&store, "prompt", Action::Prompt("hello".into()));
            let partial = m.bytes() + 5;
            m.stall_after(partial);
            let mut write = std::pin::pin!(link.write(&a, "hello"));
            // Pending can also mean admission has not finished. Start
            // pressure only at the exact byte boundary, never after Ready.
            let started = std::time::Instant::now();
            std::future::poll_fn(|cx| {
                if let std::task::Poll::Ready(outcome) = write.as_mut().poll(cx) {
                    panic!("finished before the partial write: {outcome:?}");
                }
                if m.bytes() < partial {
                    // The native silence timer can briefly hold the link.
                    // Keep virtual time still until the writer gets the lock.
                    assert!(started.elapsed() < Duration::from_secs(3));
                    cx.waker().wake_by_ref();
                    std::task::Poll::Pending
                } else {
                    std::task::Poll::Ready(())
                }
            })
            .await;
            assert_eq!(m.bytes(), partial);
            let refusal = frame(
                json!({"type":"command_ack","command_id":"prompt","session_id":"n-a",
                "accepted":false,"reason":"worker is shutting down"}),
            );
            m.deliver(&link, c, &refusal, 5).unwrap();
            unknown(link.lookup("prompt").await);
            let mut failed = None;
            for k in 0..n {
                if let Err(e) = ask(&link, c, &g, &format!("q{k}")) {
                    failed = Some((k, format!("{e:?}")));
                    break;
                }
            }
            m.resume();
            let out = tokio::time::timeout(Duration::from_secs(3), write).await;
            assert!(failed.is_none(), "{failed:?}");
            assert!(m.attached());
            unknown(out.unwrap());
            m.deliver(&link, c, &refusal, 6).unwrap();
            assert!(matches!(
                link.lookup("prompt").await,
                Outcome::NotWritten(_)
            ));
            assert_eq!(
                m.commands()
                    .iter()
                    .filter(|c| c["command"] == "prompt")
                    .count(),
                1
            );
        });
    }
}

#[test]
fn memory_answer_waits_for_partial_prompt_on_its_own_line() {
    for disconnect in [false, true] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "live", vec![worker(0)]).unwrap();
        let a = commit(&store, "prompt", Action::Prompt("hello".into()));
        peer.stall_after(1);
        run(async {
            let mut write = std::pin::pin!(link.write(&a, "hello"));
            stalled(write.as_mut(), &peer, 1).await;
            assert_eq!(peer.bytes(), 1);
            let grant = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let check = grant.clone();
            link.memory(
                c,
                machine_wire::MachineCommand::MemoryRelayReply {
                    request_id: "answer".into(),
                    response: machine_wire::MemoryResponse {
                        status: 200,
                        body: "private".into(),
                    },
                },
            )
            .unwrap();
            link.memory_reply(c, "revoked".into(), move || {
                assert!(
                    !check.load(std::sync::atomic::Ordering::SeqCst),
                    "checked before flush"
                );
                machine_wire::MemoryResponse {
                    status: 403,
                    body: "denied".into(),
                }
            })
            .unwrap();
            for n in 2..32 {
                link.memory_reply(
                    c,
                    format!("busy{n}"),
                    machine_wire::MemoryResponse::unavailable,
                )
                .unwrap();
            }
            link.memory_reply(c, "overflow".into(), || panic!("overflow retained"))
                .unwrap();
            grant.store(false, std::sync::atomic::Ordering::SeqCst);
            assert!(
                !peer
                    .sent()
                    .iter()
                    .any(|v| v["command"]["request_id"] == "answer")
            );
            if !disconnect {
                peer.resume();
                unknown(write.await);
            }
        });
        if disconnect {
            let next = Machine::new(&store, None);
            open(&link, &next, "next", vec![worker(0)]).unwrap();
            assert!(
                !next
                    .sent()
                    .iter()
                    .any(|v| v.to_string().contains("private"))
            );
        } else {
            let frames = peer.sent();
            let offset = frames
                .iter()
                .position(|v| v["frame"]["command"]["command"] == "prompt")
                .unwrap();
            assert_eq!(frames[offset + 1]["command"]["response"]["body"], "private");
            assert_eq!(frames[offset + 2]["command"]["response"]["status"], 403);
            let overflow = frames
                .iter()
                .find(|f| f["command"]["request_id"] == "overflow")
                .unwrap();
            assert_eq!(overflow["command"]["response"]["status"], 503);
            assert_eq!(
                frames
                    .iter()
                    .filter(|v| v["command"]["request_id"] == "answer")
                    .count(),
                1
            );
        }
    }
}

#[test]
fn shutdown_ignores_paused_wait_until_reply_is_ready() {
    let (store, link) = setup(Some("w"));
    run(async {
        tokio::time::pause();
        link.enable_calls("svc".into(), |_, _| async {
            machine_link::pause_wait_reply(
                tokio::time::Instant::now() + Duration::from_millis(250),
            )
            .await;
            // Keep the completed snapshot in the handler until we observe the drain decision.
            tokio::time::sleep(Duration::from_millis(100)).await;
            json!({"state":"running"})
        })
        .unwrap();
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
        let grant = ack(&link, c, &installed(&peer, "n-a"), true);
        let action = json!({"kind":"agent_invoke","action":"calls.wait","operation":"w1","arguments":{"call_id":"child"}});
        let frame = json!({"type":"event","event":{"event":"managed_call","grant":grant,"request_id":"wait","action":action}});
        link.receive(c, &frame.to_string(), 5).unwrap();
        assert!(link.gateway_pending());
        tokio::task::yield_now().await;
        assert!(!link.gateway_pending());
        assert!(
            !peer
                .sent()
                .iter()
                .any(|f| f["command"]["request_id"] == "wait")
        );
        tokio::time::advance(Duration::from_millis(251)).await;
        tokio::task::yield_now().await;
        assert!(link.gateway_pending(), "reply is ready again");
        tokio::time::advance(Duration::from_millis(101)).await;
        tokio::task::yield_now().await;
        assert_eq!(answer(&peer, "wait")["state"], "running");
    });
}
