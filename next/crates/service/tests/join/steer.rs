use super::*;
#[tasks::test]
#[ignore = "staged session"]
async fn steer_delivery() -> Result<()> {
    for case in [
        "injected",
        "unsupported",
        "not_delivered",
        "unknown",
        "refusal",
        "google-stop",
        "google-wrap",
        "google-wrap-cut",
        "google-cancel",
        "google-cancel-protocol",
    ] {
        scenario(case).await?;
    }
    Ok(())
}
#[tasks::test]
#[ignore = "staged session"]
async fn steer_cuts() -> Result<()> {
    for case in ["end", "held", "lost", "restart", "timeout", "exit", "late"] {
        scenario(case).await?;
    }
    Ok(())
}
fn blocks_return(path: &std::path::Path) -> Result<bool> {
    let refusal = calls::refusal(path)?;
    if let Some(text) = &refusal {
        assert!(
            text.contains("no rollback for n-a")
                || text.contains("additions to a running turn before rollback for n-a"),
            "{text}"
        );
    }
    Ok(refusal.is_some())
}

async fn refused_before_steering(service: &Joined, request: Value) -> Result<()> {
    let (status, result) = post(service, request).await?;
    assert_eq!(status, 409, "{result:?}");
    assert!(matches!(result,Response::Problem(p) if p.rule.starts_with("not accepted: ")));
    let lookup = json!({"tag":"lookup","session":"n-a","operation":"edit"});
    assert!(
        matches!(post(service,lookup).await?.1,Response::Problem(p) if p.rule=="never accepted")
    );
    Ok(())
}

#[tasks::test]
#[ignore = "staged session"]
async fn steer_source_is_consumed_once_even_on_disconnect() -> Result<()> {
    for case in ["queued", "draft"] {
        scenario(case).await?;
    }
    Ok(())
}
#[tasks::test]
#[ignore = "staged session"]
async fn steer_restores_queued() -> Result<()> {
    outcomes("queued").await
}
#[tasks::test]
#[ignore = "staged session"]
async fn steer_restores_draft() -> Result<()> {
    outcomes("draft").await
}

async fn outcomes(source: &str) -> Result<()> {
    for case in [
        "not_delivered",
        "middle",
        "ack-end",
        "ack-block",
        "ack-unknown",
        "google-negative",
        "held",
        "end",
        "refusal",
        "unsupported",
        "unknown",
        "injected",
        "restart",
        "late",
    ] {
        scenario(&format!("{source}:{case}")).await?;
    }
    Ok(())
}

/// Unoptimized, one function this long needs most of the 2 MiB of a test
/// thread. The service itself has its usual threads in the staged tests.
async fn scenario(whole: &str) -> Result<()> {
    std::thread::scope(|threads| {
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn_scoped(threads, || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(run(whole))
            })?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}
#[tasks::test]
#[ignore = "staged session"]
async fn claim_isolation_steer_mode() -> Result<()> {
    scenario("changed-mode").await
}
/// A text that waits in the queue or in the drafts asks for the end like a new one.
#[tasks::test]
#[ignore = "staged session"]
async fn a_waiting_text_can_ask_to_wrap_up() -> Result<()> {
    for case in ["google-wrap-queued", "google-wrap-draft"] {
        scenario(case).await?;
    }
    Ok(())
}
/// A Stop and the end of its turn come between the check and the write.
#[tasks::test]
#[ignore = "staged session"]
async fn a_waiting_text_never_goes_out_after_a_stop() -> Result<()> {
    for case in ["google-wrap-queued-stop", "google-wrap-draft-stop"] {
        scenario(case).await?;
    }
    Ok(())
}
#[tasks::test]
#[ignore = "staged session"]
async fn claim_isolation_wrap_revision() -> Result<()> {
    scenario("google-wrap-revision").await
}
#[tasks::test]
#[ignore = "staged session"]
async fn claim_isolation_changed_at_write() -> Result<()> {
    scenario("changed-at-write").await
}
#[tasks::test]
#[ignore = "staged session"]
async fn claim_isolation_storage_cuts() -> Result<()> {
    scenario("failed-write").await
}

async fn run(whole: &str) -> Result<()> {
    eprintln!("case {whole}");
    let (source, case) = whole.split_once(':').unwrap_or((
        if matches!(whole, "queued" | "draft") {
            whole
        } else {
            ""
        },
        whole,
    ));
    let root = tempfile::tempdir()?;
    let path = std::env::var_os("STEER_TEST_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.path().to_owned())
        .join("db");
    let db = Journal::create(&path, &path.with_extension("witness"))?;
    Joined::install_events(&db)?;
    let plugins = catalog().await?;
    let service = fixture_service(db.clone(), plugins.clone(), "fixture".into()).with_steer(true);
    let service = if case.starts_with("google") {
        service.with_provider_kinds([(
            plugins.pin("fixture")?.digest().to_owned(),
            service::join::ProviderKind::Antigravity,
        )])
    } else {
        service
    };
    let wrap = case.starts_with("google-wrap");
    let consume = !source.is_empty();
    let service = if consume {
        service
            .with_front_steering(true)
            .with_steer_source(true, true)
    } else if wrap {
        service
            .with_queue_control(true)
            .with_front_steering(true)
            .with_steer_source(false, true)
    } else {
        service
    };
    let create = json!({"tag":"create","provider":"fixture","session":"n-a","operation":"one","first":"first text"});
    call(&service, create.clone()).await?;
    assert_eq!(history(&service).await?["items"][0]["text"], "first text");

    let store = Store::default();
    let account = account::adapter(db.clone(), service.clone(), store.clone());
    let link = machine_link::Link::new("node".into(), account, store.clone());
    let peer = Machine::new(&store, None);
    link.enroll(enrollment()).unwrap();
    let c = link.connect(peer.clone(), challenge("first"), 0).unwrap();
    let feed = |text: String| link.receive(c, &text, 1).unwrap();
    feed(hello("first").to_string());
    feed(inventory(vec![]));
    peer.allow_google();
    link.bind(session("n-a", None)).unwrap();
    let send = || async {
        let claim = service.reserve("n-a")?.expect("expected committed effect");
        let attempt = claim.request().attempt.clone();
        assert_eq!(&attempt, &claim.request().attempt);
        assert_eq!(claim.by(), account_authority::By::Person);
        assert!(db.attempt(&attempt.attempt_id)?.is_none());
        assert!(matches!(claim.send(&link).await?, Outcome::Unknown(_)));
        assert!(service.reserve("n-a")?.is_none());
        Ok::<_, anyhow::Error>(attempt)
    };
    let start = send().await?;
    assert_eq!(peer.commands().len(), 1);
    link.bind(session("n-a", Some("w"))).unwrap();
    let mut started_worker = worker(0);
    if wrap {
        started_worker["wrap_up_steering"] = json!(true);
        started_worker["supports_current_turn"] = json!(false);
    }
    feed(frame(json!({"type":"snapshot","worker":started_worker})));
    feed(event(0, json!({"event":"status","state":"running"})));
    let state = account::state(&db)?;
    let entry = state.sessions["n-a"].start.as_ref().unwrap();
    assert_eq!(entry.attempt.id, start.attempt_id);
    assert_eq!(entry.stage, account_authority::Stage::Began);
    service.record_result(
        &start,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    service.step("n-a", 1).await?;
    service.step("n-a", 1).await?;
    // A later committed turn cannot hide the previous turn's unsent effect.
    let second = json!({"tag":"prompt","session":"n-a","operation":"two","text":"queued"});
    call(&service, second.clone()).await?;

    let prompt = send().await?;
    feed(started(1, &prompt.attempt_id));
    let proof = link.lookup(&prompt.attempt_id).await;
    assert!(matches!(proof, Outcome::Written(_)));
    service.record_result(&prompt, &proof)?;
    service.step("n-a", 2).await?;
    service.step("n-a", 2).await?;
    assert!(service.reserve("n-a")?.is_none());
    let page = history(&service).await?;
    assert_eq!(page["items"][0]["state"]["tag"], "running");
    service.follow("n-a", "w", 3).await?;
    let page = history(&service).await?;
    if wrap {
        assert!(page["summary"]["steer"].is_null());
        let target = json!({"worker_epoch":"w","turn_id":prompt.attempt_id});
        let mut front = json!({"tag":"prompt","session":"n-a","operation":"front","front":true,"wrap":target,"text":"next"});
        let mut text = "next";
        if case.starts_with("google-wrap-queued") {
            // It waits behind another one, and a text on its way is none.
            let call_it = |prompt: &str| json!({"tag":"send_now","session":"n-a","operation":"front","prompt":prompt,"wrap":target});
            call(
                &service,
                json!({"tag":"prompt","session":"n-a","operation":"before","front":true,"text":"before"}),
            )
            .await?;
            let gone = post(&service, call_it("one")).await?;
            assert!(!gone.0.is_success(), "{gone:?}");
            front = call_it("two");
            text = "queued";
        }
        if case.starts_with("google-wrap-draft") {
            call(
                &service,
                json!({"tag":"save_draft","session":"n-a","operation":"saved","text":"next"}),
            )
            .await?;
            front["draft"] = json!({"id":"saved","revision":1});
        }
        front["wrap"]["turn_id"] = json!("stale");
        assert!(!post(&service, front.clone()).await?.0.is_success());
        front["wrap"] = target.clone();
        if case.ends_with("-stop") {
            use std::sync::{Mutex, mpsc};
            // The clock is read once more after the checks. Hold it there. A
            // draft reads it before too, while it looks at the queue.
            let skip = std::sync::atomic::AtomicBool::new(case.contains("draft"));
            let (reached, at) = mpsc::channel();
            let (go, wait) = mpsc::channel::<()>();
            let hold = Mutex::new(Some((reached, wait)));
            let slow = service.clone().with_clock(move || {
                if !skip.swap(false, std::sync::atomic::Ordering::Relaxed)
                    && let Some((reached, wait)) = hold.lock().unwrap().take()
                {
                    reached.send(()).unwrap();
                    let _ = wait.recv_timeout(std::time::Duration::from_secs(20));
                }
                0
            });
            let sent = std::thread::Builder::new()
                .stack_size(8 << 20)
                .spawn(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?
                        .block_on(post(&slow, front))
                })?;
            at.recv_timeout(std::time::Duration::from_secs(20))?;
            call(
                &service,
                json!({"tag":"stop","session":"n-a","operation":"stop","prompt":"one"}),
            )
            .await?;
            feed(event(
                2,
                json!({"event":"turn_ended","turn_id":prompt.attempt_id,"stop_reason":"Cancelled"}),
            ));
            service.recover(4).await?;
            service.recover(5).await?;
            go.send(())?;
            let (status, answer) = sent.join().unwrap()?;
            eprintln!("{case}: {status} {answer:?}");
            // For a draft the choice after a Stop comes first. It was already
            // asked inside the write.
            let queued = case.contains("queued");
            let why = if queued {
                "The active turn changed"
            } else {
                "Choose whether to send or drop"
            };
            assert!(
                matches!(&answer,Response::Problem(p) if p.rule.contains(why)),
                "{answer:?}"
            );
            service.recover(6).await?;
            assert!(service.reserve("n-a")?.is_none(), "sent after a Stop");
            let page = history(&service).await?;
            let waits = page["queue"]["prompts"].as_array();
            assert!(
                waits.is_some_and(|all| all.contains(&json!("two"))),
                "{page}"
            );
            assert_eq!(page["summary"]["drafts"] == 1, !queued, "{page}");
            assert!(!waits.is_some_and(|all| all.contains(&json!("front"))));
            assert_eq!(peer.commands().len(), 2);
            return Ok(());
        }
        call(&service, front.clone()).await?;
        call(&service, front).await?;
        if case == "google-wrap-revision" {
            service.recover(4).await?;
            let early = service.reserve("n-a")?.unwrap();
            call(
                &service,
                json!({"tag":"prompt","session":"n-a","operation":"another","text":"one more"}),
            )
            .await?;
            early.send(&link).await?;
            feed(json!({"type":"ping"}).to_string());
            assert_eq!(peer.commands().len(), 2);
            service.recover(5).await?;
            assert!(service.reserve("n-a")?.is_none());
            let page = history(&service).await?;
            assert_eq!(page["queue"]["prompts"], json!(["front", "two", "another"]));
            for body in ["next", "one more"] {
                assert!(
                    page["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|item| item["text"] == body)
                );
            }
            return Ok(());
        }
        if case == "google-wrap-cut" {
            link.disconnect(c).unwrap();
            service.recover(4).await?;
            assert!(service.reserve("n-a")?.is_none());
            assert_eq!(peer.commands().len(), 2);
            return Ok(());
        }
        if case == "google-wrap-late" {
            // The turn ends before the hint is sent, then the front prompt runs.
            feed(event(
                2,
                json!({"event":"turn_ended","turn_id":prompt.attempt_id,"stop_reason":"EndTurn"}),
            ));
            service.step("n-a", 4).await?;
            service.step("n-a", 4).await?;
            service.follow("n-a", "w", 4).await?;
            service.recover(5).await?;
            let next = send().await?;
            assert_eq!(peer.commands()[2]["command"], "prompt");
            assert_eq!(peer.commands()[2]["content"][0]["text"], "next");
            feed(started(3, &next.attempt_id));
            let proof = link.lookup(&next.attempt_id).await;
            service.record_result(&next, &proof)?;
            service.step("n-a", 6).await?;
            service.step("n-a", 6).await?;
            service.follow("n-a", "w", 6).await?;
            service.recover(7).await?;
            assert!(service.reserve("n-a")?.is_none());
            // an old target for the new turn is refused and stores no prompt
            let old = json!({"tag":"prompt","session":"n-a","operation":"front2","front":true,"wrap":target,"text":"x"});
            let r = post(&service, old).await?;
            println!("RV old wrap target {r:?}");
            assert!(!r.0.is_success());
            let same = json!({"tag":"prompt","session":"n-a","operation":"front","front":true,"wrap":target,"text":"next"});
            call(&service, same).await?;
            assert!(service.reserve("n-a")?.is_none());
            assert_eq!(peer.commands().len(), 3);
            println!("RV wrap late ok; rollback {:?}", calls::refusal(&path)?);
            return Ok(());
        }
        let _hint = send().await?;
        assert_eq!(
            peer.commands()[2],
            json!({"command":"wrap_up_hint","session_id":"n-a","target":target})
        );
        feed(event(
            2,
            json!({"event":"turn_ended","turn_id":prompt.attempt_id,"stop_reason":"EndTurn"}),
        ));
        service.step("n-a", 4).await?;
        service.step("n-a", 4).await?;
        link.flush_reports().unwrap();
        assert!(account::state(&db)?.sessions["n-a"].more.is_none());
        service.follow("n-a", "w", 4).await?;
        let _front = send().await?;
        assert_eq!(peer.commands()[3]["content"][0]["text"], text);
        assert_eq!(peer.commands().len(), 4);
        return Ok(());
    }
    assert_eq!(page["summary"]["steer"]["prompt"], "one");
    let mut q = json!({"tag":"steer","session":"n-a","operation":"edit","prompt":"one","text":"additional"});
    if consume {
        q["target"] = json!({"worker_epoch":"w","turn_id":prompt.attempt_id});
        if source == "draft" {
            call(
                &service,
                json!({"tag":"save_draft","session":"n-a","operation":"saved","text":"additional"}),
            )
            .await?;
            q["consume_source"] = json!({"kind":"draft","id":"saved","revision":1});
            let mut stale = q.clone();
            stale["consume_source"]["revision"] = json!(2);
            refused_before_steering(&service, stale).await?;
        } else {
            q["text"] = json!("queued");
            q["consume_source"] = json!({"kind":"queued","id":"two"});
        }
        let mut changed = q.clone();
        changed["text"] = json!("other");
        refused_before_steering(&service, changed).await?;
        refused_before_steering(&service.clone().with_steer_source(false, true), q.clone()).await?;
    }

    let mut stale = q.clone();
    stale["target"] = json!({"worker_epoch":"other","turn_id":"previous"});
    refused_before_steering(&service, stale).await?;
    let disabled = service.clone().with_steer(false);
    assert!(history(&disabled).await?["summary"]["steer"].is_null());
    refused_before_steering(&disabled, q.clone()).await?;
    for (k, v) in [("prompt", "two"), ("text", " /option")] {
        let mut wrong = q.clone();
        wrong[k] = json!(v);
        refused_before_steering(&service, wrong).await?;
    }
    use service::http::Backend;
    assert!(
        service
            .execute(
                Caller::AgentSession {
                    session: "n-a".into()
                },
                serde_json::from_value(q.clone())?
            )
            .await
            .is_err()
    );
    assert!(!blocks_return(&path)?);
    if consume {
        assert_eq!(history(&service).await?["queue"]["prompts"], json!(["two"]));
        if source == "draft" {
            assert_eq!(
                call(&service, json!({"tag":"drafts","session":"n-a"})).await?["items"][0]["id"],
                "saved"
            );
        }
    }
    cut("before")?;
    let receipt = call(&service, q.clone()).await?;
    cut("accepted")?;
    let verify = async |returned: bool| {
        if !consume {
            return Ok::<_, anyhow::Error>(());
        }
        if source == "draft" {
            let ds = call(&service, json!({"tag":"drafts","session":"n-a"})).await?;
            let rows = ds["items"].as_array().unwrap();
            assert_eq!(rows.len(), usize::from(returned), "{whole}");
            if returned {
                assert_eq!(rows[0]["id"], "saved");
                assert_eq!(rows[0]["text"], "additional");
            }
        } else {
            let h = history(&service).await?;
            assert_eq!(
                h["queue"]["prompts"],
                if returned { json!(["two"]) } else { json!([]) },
                "{whole}"
            );
            assert_eq!(
                h["items"].as_array().unwrap().len(),
                1 + usize::from(returned)
            );
            if returned {
                assert_eq!(h["items"][1]["text"], "queued");
            }
        }
        Ok(())
    };
    if consume {
        let mut wrong = q.clone();
        wrong.as_object_mut().unwrap().remove("consume_source");
        assert_eq!(post(&service, wrong).await?.0, 409);
        if source == "draft" {
            assert_eq!(
                call(&service, json!({"tag":"drafts","session":"n-a"})).await?["items"],
                json!([])
            );
        } else {
            let page = history(&service).await?;
            assert_eq!(page["queue"]["prompts"], json!([]));
            assert_eq!(page["items"].as_array().unwrap().len(), 1);
        }
    }
    assert_eq!(receipt, call(&service, q.clone()).await?);
    let mut wrong = q.clone();
    wrong["text"] = json!("different");
    assert!(!post(&service, wrong).await?.0.is_success());
    let state = || async {
        let answer = call(
            &service,
            json!({"tag":"lookup","operation":"edit","session":"n-a"}),
        )
        .await?;
        let item = &answer["record"]["items"][0]["steers"][0];
        assert_eq!(
            item["text"],
            if source == "queued" {
                "queued"
            } else {
                "additional"
            }
        );
        Ok::<_, anyhow::Error>(item["state"].clone())
    };
    assert_eq!(state().await?, "waiting");
    assert!(blocks_return(&path)?);
    let end = |reason: &str| {
        event(
            2,
            json!({"event":"turn_ended","turn_id":prompt.attempt_id,"stop_reason":reason}),
        )
    };
    if matches!(case, "held" | "end") {
        if case == "held" {
            service
                .clone()
                .with_admission(|_| service::join::StartGate::AccountHold)
                .recover(5)
                .await?;
        } else {
            feed(end("EndTurn"));
            service.recover(5).await?;
        }
        assert_eq!(state().await?, "not_delivered");
        assert_eq!(peer.commands().len(), 2);
        verify(true).await?;
        // Its attempt is on record, although nothing was sent.
        assert!(blocks_return(&path)?);
        return Ok(());
    }
    if matches!(case, "changed-mode" | "failed-write" | "changed-at-write") {
        service.recover(5).await?;
        let early = service.reserve("n-a")?.unwrap();
        if case == "changed-at-write" {
            // Model a conditional update matching no rows after the final preview.
            rusqlite::Connection::open(path.join("ledger.sqlite"))?.execute_batch(
                "CREATE TRIGGER skip_claim BEFORE UPDATE OF state ON service_steers
                 WHEN NEW.state='sending' BEGIN SELECT RAISE(IGNORE); END;",
            )?;
        } else if case == "failed-write" {
            rusqlite::Connection::open(path.join("ledger.sqlite"))?.execute_batch(
                "CREATE TRIGGER fail_claim BEFORE UPDATE OF state ON service_steers
                 WHEN NEW.state='sending' BEGIN SELECT RAISE(ABORT,'write failed'); END;",
            )?;
        } else {
            db.write_with(|tx| {
                tx.execute("INSERT INTO service_modes(session,name,desired,revision) VALUES('n-a','mode',?,1)",[json!("read-only").to_string()])?;
                Ok(())
            })?;
        }
        early.send(&link).await?;
        assert_eq!(peer.commands().len(), 2);
        let ping = link.receive(c, &json!({"type":"ping"}).to_string(), 1);
        if case == "failed-write" {
            assert!(matches!(ping, Err(machine_link::Error::Closed)));
        } else {
            ping.unwrap();
            if case == "changed-at-write" {
                assert_eq!(state().await?, "waiting");
                return Ok(());
            }
            assert!(service.reserve("n-a")?.is_none());
            service.recover(6).await?;
            assert_eq!(state().await?, "not_delivered");
        }
        return Ok(());
    }
    let more = send().await?;
    cut("sent")?;
    assert_eq!(peer.commands()[2]["next_checkpoint"], false);
    assert_eq!(state().await?, "sending");
    assert!(blocks_return(&path)?);
    if case.starts_with("ack-") {
        let reason = match case {
            "ack-end" => "current turn is unavailable",
            "ack-block" => "invalid steering content",
            _ => "delivery_ambiguous: original prompt handoff unconfirmed",
        };
        if case == "ack-end" {
            feed(end("EndTurn"));
        }
        let raw = frame(json!({"type":"command_ack","session_id":"n-a",
            "command_id":more.attempt_id,"accepted":false,"reason":reason}));
        feed(raw.clone());
        feed(raw);
        if case == "ack-unknown" {
            assert_eq!(state().await?, "sending");
            feed(end("EndTurn"));
            service.recover(u64::MAX / 2).await?;
            assert_eq!(state().await?, "unclear");
            verify(false).await?;
        } else {
            assert_eq!(state().await?, "not_delivered");
            assert!(matches!(
                link.lookup(&more.attempt_id).await,
                Outcome::NotWritten(_)
            ));
            assert!(account::state(&db)?.sessions["n-a"].more.is_none());
            verify(true).await?;
        }
        assert_eq!(receipt, call(&service, q.clone()).await?);
        assert_eq!(peer.commands().len(), 3);
        return Ok(());
    }
    if case == "kill" {
        std::process::Command::new("kill")
            .args(["-KILL", &std::process::id().to_string()])
            .status()?;
        anyhow::bail!("kill failed")
    }
    if case == "middle" {
        call(
            &service,
            json!({"tag":"prompt","session":"n-a","operation":"tail","text":"after"}),
        )
        .await?;
        if source == "draft" {
            call(
                &service,
                json!({"tag":"save_draft","session":"n-a","operation":"newer","text":"later"}),
            )
            .await?;
        }
        feed(event(
            2,
            json!({"event":"command_rejected","command_id":more.attempt_id,"message":"rejected"}),
        ));
        assert_eq!(state().await?, "not_delivered");
        let page = history(&service).await?;
        assert_eq!(page["queue"]["prompts"], json!(["two", "tail"]));
        if source == "draft" {
            let ds = call(&service, json!({"tag":"drafts","session":"n-a"})).await?;
            assert_eq!(ds["items"][0]["id"], "saved");
            assert_eq!(ds["items"][1]["id"], "newer");
        }
        assert_eq!(receipt, call(&service, q.clone()).await?);
        feed(event(
            3,
            json!({"event":"turn_ended","turn_id":prompt.attempt_id,"stop_reason":"EndTurn"}),
        ));
        service.follow("n-a", "w", 5).await?;
        for t in 6..10 {
            service.recover(t).await?;
        }
        send().await?;
        assert_eq!(peer.commands()[3]["content"][0]["text"], "queued");
        return Ok(());
    }
    let result = |id: &str, value: &str| json!({"event":"update","update":{"sessionUpdate":"cowboy_steering_result","cmid":id,"outcome":value}});
    let expected = match case {
        "queued" | "draft" | "lost" => {
            link.disconnect(c).unwrap();
            "unclear"
        }
        "restart" => {
            Joined::install_events(&db)?;
            link.flush_reports().unwrap();
            "unclear"
        }
        "exit" => {
            feed(event(2, json!({"event":"status","state":"exited"})));
            "unclear"
        }
        "timeout" | "late" => {
            feed(end("EndTurn"));
            service.recover(59999).await?;
            assert_eq!(state().await?, "sending");

            service.recover(60000).await?;
            link.flush_reports().unwrap();
            assert_eq!(state().await?, "unclear");
            assert!(account::state(&db)?.sessions["n-a"].more.is_none());
            if case == "late" {
                feed(event(3, result(&more.attempt_id, "injected")));
                "taken"
            } else {
                let next = send().await?;
                assert_ne!(next.attempt_id, more.attempt_id);
                "unclear"
            }
        }
        "google-negative" => {
            feed(event(2, result(&more.attempt_id, "not_delivered")));
            assert_eq!(state().await?, "unclear");
            verify(false).await?;
            feed(event(
                3,
                json!({"event":"turn_ended","turn_id":prompt.attempt_id,"stop_reason":"Cancelled"}),
            ));
            "unclear"
        }
        "google-stop" => {
            call(
                &service,
                json!({"tag":"stop","session":"n-a","operation":"stop","prompt":"one"}),
            )
            .await?;
            send().await?;
            feed(event(2, result(&more.attempt_id, "not_delivered")));
            "unclear"
        }
        "google-cancel" | "google-cancel-protocol" => {
            feed(end(if case == "google-cancel" {
                "Cancelled"
            } else {
                "cancelled"
            }));
            feed(event(3, result(&more.attempt_id, "not_delivered")));
            "unclear"
        }
        "refusal" => {
            feed(event(
                2,
                json!({"event":"command_rejected","command_id":more.attempt_id,"message":"rejected"}),
            ));
            "not_delivered"
        }
        _ => {
            feed(event(2, result("other", "injected")));
            assert_eq!(state().await?, "sending");

            feed(event(3, result(&more.attempt_id, case)));
            cut(case)?;
            match case {
                "injected" => "taken",
                "unknown" => "unclear",
                _ => "not_delivered",
            }
        }
    };
    assert_eq!(state().await?, expected);
    verify(expected == "not_delivered").await?;
    // Once handed over, no outcome opens the way back.
    assert!(blocks_return(&path)?, "{case}");
    if expected == "taken" {
        assert!(matches!(
            link.lookup(&more.attempt_id).await,
            Outcome::Written(_)
        ));
    }
    if expected == "not_delivered" {
        assert!(matches!(
            link.lookup(&more.attempt_id).await,
            Outcome::NotWritten(_)
        ));
    }
    assert_eq!(receipt, call(&service, q).await?);
    assert_eq!(
        peer.commands()
            .iter()
            .filter(|v| v["command"] == "steer")
            .count(),
        1
    );
    Ok(())
}

#[tasks::test]
#[ignore = "staged session"]
async fn steer_kill_after_write() -> Result<()> {
    use std::os::unix::process::ExitStatusExt;
    if std::env::var_os("STEER_TEST_PATH").is_some() {
        return scenario("kill").await;
    }
    let root = tempfile::tempdir()?;
    let status = std::process::Command::new(std::env::current_exe()?)
        .args(["--ignored", "--exact", "steer::steer_kill_after_write"])
        .env("STEER_TEST_PATH", root.path())
        .status()?;
    assert_eq!(status.signal(), Some(9));
    let path = root.path().join("db");
    let db = Journal::open(&path, &path.with_extension("witness"))?;
    Joined::install_events(&db)?;
    let service = fixture_service(db, catalog().await?, "fixture".into()).with_steer(true);
    for t in 4..7 {
        service.recover(t).await?;
        let page = history(&service).await?;
        assert_eq!(page["items"][0]["steers"][0]["state"], "unclear");
        assert_eq!(page["items"][0]["steers"][0]["text"], "additional");
        assert!(service.reserve("n-a")?.is_none());
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged session"]
async fn rv_wrap_late() -> Result<()> {
    scenario("google-wrap-late").await
}

fn cut(step: &str) -> Result<()> {
    if std::env::var("STEER_TEST_CUT").as_deref() == Ok(step)
        && std::env::var_os("STEER_TEST_PATH").is_some()
    {
        std::process::Command::new("kill")
            .args(["-KILL", &std::process::id().to_string()])
            .status()?;
        anyhow::bail!("kill failed");
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged session"]
async fn steer_source_kill_boundaries() -> Result<()> {
    use std::os::unix::process::ExitStatusExt;
    if let Ok(source) = std::env::var("STEER_TEST_SOURCE") {
        let stage = std::env::var("STEER_TEST_CUT")?;
        let result = match stage.as_str() {
            "unknown" | "injected" => stage.as_str(),
            _ => "not_delivered",
        };
        return scenario(&format!("{source}:{result}")).await;
    }
    let plugins = catalog().await?;
    for source in ["queued", "draft"] {
        for stage in [
            "before",
            "accepted",
            "sent",
            "not_delivered",
            "unknown",
            "injected",
        ] {
            eprintln!("cut {source} {stage}");
            let root = tempfile::tempdir()?;
            let status = std::process::Command::new(std::env::current_exe()?)
                .args([
                    "--ignored",
                    "--exact",
                    "steer::steer_source_kill_boundaries",
                ])
                .env("STEER_TEST_PATH", root.path())
                .env("STEER_TEST_SOURCE", source)
                .env("STEER_TEST_CUT", stage)
                .status()?;
            assert_eq!(status.signal(), Some(9));
            let path = root.path().join("db");
            let db = Journal::open(&path, &path.with_extension("witness"))?;
            Joined::install_events(&db)?;
            let service = fixture_service(db, plugins.clone(), "fixture".into())
                .with_steer(true)
                .with_front_steering(true)
                .with_steer_source(true, true);
            for t in 5..8 {
                service.recover(t).await?;
            }
            let h = history(&service).await?;
            let restored = matches!(stage, "before" | "accepted" | "not_delivered");
            if stage == "before" {
                assert!(h["items"][0]["steers"].is_null());
            } else {
                let addition = &h["items"][0]["steers"][0];
                assert_eq!(addition["operation"], "edit");
                assert_eq!(
                    addition["text"],
                    if source == "queued" {
                        "queued"
                    } else {
                        "additional"
                    }
                );
                assert_eq!(
                    addition["state"],
                    match stage {
                        "injected" => "taken",
                        "unknown" | "sent" => "unclear",
                        _ => "not_delivered",
                    }
                );
            }
            if source == "queued" {
                assert_eq!(
                    h["queue"]["prompts"],
                    if restored { json!(["two"]) } else { json!([]) }
                );
                if restored {
                    assert_eq!(h["items"][1]["text"], "queued");
                }
            } else {
                let drafts = call(&service, json!({"tag":"drafts","session":"n-a"})).await?;
                assert_eq!(
                    drafts["items"].as_array().unwrap().len(),
                    usize::from(restored)
                );
                if restored {
                    assert_eq!(drafts["items"][0]["id"], "saved");
                    assert_eq!(drafts["items"][0]["text"], "additional");
                }
            }
            assert!(service.reserve("n-a")?.is_none());
        }
    }
    Ok(())
}
