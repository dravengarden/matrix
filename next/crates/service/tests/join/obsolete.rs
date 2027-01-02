//! Recovery cases with a real Journal, staged Pack and scripted Machine.
use super::*;

struct Scene {
    lab: Lab,
    link: Line,
    peer: Machine,
    c: Connection,
    turn: String,
}

impl Scene {
    async fn new() -> Result<Self> {
        Self::with(false).await
    }
    async fn with(steer: bool) -> Result<Self> {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let cat = catalog().await?;
        let service = fixture_service(db.clone(), cat.clone(), "fixture".into()).with_steer(steer);
        let lab = Lab {
            root,
            db,
            cat,
            service,
            store: Store::default(),
        };
        let link = lab.line();
        let peer = lab.peer();
        link.enroll(enrollment()).unwrap();
        link.bind(session(SESSION, None)).unwrap();
        call(&lab.service,json!({"tag":"create","session":SESSION,"operation":"one","first":"first","provider":"fixture"})).await?;
        let c = open(&link, &peer, "first", vec![]);
        unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
        link.bind(session(SESSION, Some("w"))).unwrap();
        peer.deliver(&link, c, &snap("w", 0, "running"), 3).unwrap();
        peer.deliver(
            &link,
            c,
            &event(0, json!({"event":"status","state":"running"})),
            4,
        )
        .unwrap();
        lab.service.recover(5).await?;
        let p = lab.service.reserve(SESSION)?.unwrap();
        let turn = p.request().attempt.attempt_id.clone();
        unknown(p.send(&link).await?);
        peer.deliver(&link, c, &started(1, &turn), 5).unwrap();
        lab.service.recover(6).await?;
        Ok(Self {
            lab,
            link,
            peer,
            c,
            turn,
        })
    }
    fn feed(&self, raw: &str) {
        self.peer.deliver(&self.link, self.c, raw, 8).unwrap();
    }
    async fn queue(&self, kind: &str) -> Result<String> {
        match kind {
            "answer_permission"=>self.feed(&event(2,json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"}]}))),
            "write_prompt"=>self.feed(&ended(2,&self.turn)),
            "stop"=>{},
            _=>unreachable!(),
        }
        let svc = &self.lab.service;
        svc.recover(7).await?;
        self.link.disconnect(self.c).unwrap();
        let cmd = match kind {
            "answer_permission" => {
                json!({"tag":"approve","session":SESSION,"operation":"ok","request":"rq","option":"yes","epoch":1,"sequence":1})
            }
            "write_prompt" => prompt(),
            _ => stop(),
        };
        call(svc, cmd).await?;
        let row = self.lab.db.unclaimed(0, 8)?.pop().unwrap();
        assert_eq!(row.effect.kind, kind);
        Ok(row.effect.effect_id)
    }
    fn reconnect(&mut self, n: u64) {
        self.c = open(&self.link, &self.peer, "again", vec![worker(n)]);
    }
    fn retired(&self, id: &str) {
        assert!(
            matches!(self.lab.receipt(id), Some(Outcome::NotWritten(_))),
            "missing retirement {id}"
        );
        assert!(
            !self
                .lab
                .db
                .unclaimed(0, 8)
                .unwrap()
                .iter()
                .any(|p| p.effect.effect_id == id)
        );
    }
    async fn drive(&self, command: &str) -> Result<()> {
        let (_stop, rx) = tokio::sync::watch::channel(false);
        tokio::select! {
            r=self.lab.service.dispatch_until(&self.link,rx)=>panic!("dispatcher ended: {r:?}"),
            ()=until(|| self.peer.commands().iter().skip(2).any(|v|v["command"]==command))=>Ok(())
        }
    }
}
fn prompt() -> Value {
    json!({"tag":"prompt","session":SESSION,"operation":"next","text":"next"})
}
fn stop() -> Value {
    json!({"tag":"stop","session":SESSION,"operation":"halt","prompt":"one"})
}
fn resume() -> Value {
    json!({"tag":"resume","session":SESSION,"operation":"resume"})
}

fn lookup_next() -> Value {
    json!({"tag":"lookup","session":SESSION,"operation":"next"})
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn overlap_missing_operation_is_never_accepted() -> Result<()> {
    let s = Scene::new().await?;
    let (status, reply) = post(&s.lab.service, lookup_next()).await?;
    assert_eq!(status, 409);
    assert!(
        matches!(&reply,Response::Problem(p) if p.rule=="never accepted"),
        "{reply:?}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn overlap_prompt_and_question_keep_one_copy() -> Result<()> {
    question_and_prompt(true).await?;
    question_and_prompt(false).await
}

async fn question_and_prompt(prompt_first: bool) -> Result<()> {
    let s = Scene::new().await?;
    let svc = &s.lab.service;
    s.feed(&event(2,json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"}]})));
    // Race both orders. The worker can enter the durable inbox
    // before the command prepares its snapshot in the session lane.
    let request = post(svc, prompt());
    let follow = svc.follow(SESSION, "w", 7);
    let (reply, question) = if prompt_first {
        tokio::join!(biased; request, follow)
    } else {
        let (q, p) = tokio::join!(biased; follow, request);
        (p, q)
    };
    question?;
    let (status, body) = reply?;
    let lookup = post(svc, lookup_next()).await?;
    match body {
        Response::Accepted(_) => {
            assert_eq!(status, 200);
            assert_eq!(lookup.0, 200);
            let Response::LookupResult(found) = lookup.1 else {
                panic!("missing prompt receipt");
            };
            assert_eq!(found.record.items.len(), 1);
            assert_eq!(found.record.items[0].text, "next");
        }
        Response::Problem(p) => {
            assert_eq!(status, 409, "{p:?}, lookup {lookup:?}");
            assert!(
                p.rule.starts_with("not accepted: ")
                    && p.rule.contains("retry with the same operation ID"),
                "{p:?}"
            );
            assert_eq!(lookup.0, 409);
            assert!(matches!(lookup.1,Response::Problem(e) if e.rule=="never accepted"));
            assert!(s.lab.db.item(ACTOR, "command:next")?.is_none());
        }
        other => panic!("{other:?}"),
    }
    concurrent_posts(svc).await?;
    let page = call(svc, lookup_next()).await?;
    let items = page["record"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["text"], "next");
    assert_eq!(
        history(svc).await?["items"][0]["state"]["approval"]["request"],
        "rq"
    );
    s.feed(&event(
        3,
        json!({"event":"permission_resolved","request_id":"rq","option_id":null}),
    ));
    s.feed(&ended(4, &s.turn));
    svc.recover(9).await?;
    let next = svc.reserve(SESSION)?.unwrap();
    assert!(next.request().action == Action::Prompt("next".into()));
    let attempt = next.request().attempt.attempt_id.clone();
    unknown(next.send(&s.link).await?);
    call(svc, prompt()).await?;
    svc.recover(10).await?;
    let record = call(svc, lookup_next()).await?;
    let item = &record["record"]["items"][0];
    assert_eq!(item["text"], "next");
    assert_eq!(item["state"]["tag"], "unknown");
    assert_eq!(item["state"]["attempt_id"], attempt);
    assert!(svc.reserve(SESSION)?.is_none());
    assert_eq!(
        s.peer
            .commands()
            .iter()
            .filter(|c| c["command"] == "prompt" && c["content"][0]["text"] == "next")
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn overlap_two_http_requests_for_one_operation_share_the_receipt() -> Result<()> {
    let s = Scene::new().await?;
    let svc = &s.lab.service;
    concurrent_posts(svc).await?;
    let mut changed = prompt();
    changed["text"] = json!("different");
    let (status, body) = post(svc, changed).await?;
    assert_eq!(status, 409);
    assert!(matches!(body,Response::Problem(e) if e.rule=="operation conflict"));
    assert_eq!(history(svc).await?["items"].as_array().unwrap().len(), 2);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn closed_turn_releases_controls_even_on_reopen() -> Result<()> {
    for kind in ["stop", "answer_permission"] {
        for reopen in [false, true] {
            let mut s = Scene::new().await?;
            let id = s.queue(kind).await?;
            let n = if kind == "stop" { 2 } else { 3 };
            s.reconnect(n);
            s.feed(&ended(n, &s.turn));
            if reopen {
                drop(s.link);
                s.lab = s.lab.reopen();
                s.link = s.lab.line();
                s.c = open(&s.link, &s.peer, "reopen", vec![worker(n)]);
            }
            let svc = &s.lab.service;
            svc.recover(10).await?;
            s.retired(&id);
            let op = if kind == "stop" { "halt" } else { "ok" };
            let receipt = call(
                svc,
                json!({"tag":"lookup","session":SESSION,"operation":op}),
            )
            .await?;
            assert_eq!(receipt["not_written"], "turn-ended");
            call(svc, prompt()).await?;
            s.drive("prompt").await?;
            assert_eq!(s.peer.commands().len(), 3);
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn stop_precedes_open_answer_and_resolution_proves_closure() -> Result<()> {
    let mut s = Scene::new().await?;
    let id = s.queue("answer_permission").await?;
    s.reconnect(2);
    let svc = &s.lab.service;
    svc.recover(9).await?;
    assert!(s.lab.db.attempt(&id)?.is_none());
    call(svc, stop()).await?;
    let first = svc.reserve(SESSION)?.unwrap();
    assert!(first.request().action == Action::Cancel);
    unknown(first.send(&s.link).await?);
    assert!(s.lab.db.attempt(&id)?.is_none());
    s.feed(&event(
        3,
        json!({"event":"permission_resolved","request_id":"rq","option_id":null}),
    ));
    svc.recover(10).await?;
    s.retired(&id);
    let receipt = call(
        svc,
        json!({"tag":"lookup","session":SESSION,"operation":"ok"}),
    )
    .await?;
    assert_eq!(receipt["not_written"], "question-closed");
    assert!(history(svc).await?["items"][0]["state"]["approval"].is_null());
    assert_eq!(s.peer.commands().len(), 3);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn confirmed_exit_retires_old_effect_and_allows_cold_resume() -> Result<()> {
    for kind in ["write_prompt", "answer_permission", "stop"] {
        let mut s = Scene::new().await?;
        let id = s.queue(kind).await?;
        let n = if kind == "stop" { 2 } else { 3 };
        s.reconnect(n);
        s.feed(&event(
            n,
            json!({"event":"status","state":"exited","detail":null}),
        ));
        let svc = &s.lab.service;
        svc.recover(10).await?;
        s.retired(&id);
        if kind == "write_prompt" {
            let page = history(svc).await?;
            assert_eq!(page["items"][1]["state"]["tag"], "waiting");
            assert_eq!(page["items"][1]["text"], "next");
        } else {
            call(svc, prompt()).await?;
        }
        call(svc, resume()).await?;
        s.link.bind(next_epoch()).unwrap();
        assert!(svc.reserve(SESSION)?.unwrap().request().action == Action::Start);
        assert_eq!(s.peer.commands().len(), 2);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bad_session_cannot_end_account_dispatch() -> Result<()> {
    let mut s = Scene::new().await?;
    let id = s.queue("write_prompt").await?;
    s.reconnect(2);
    // Missing metadata is not exit evidence. Refuse this candidate only.
    s.lab.db.write_with(|tx| {
        tx.execute("DELETE FROM service_runs WHERE session=?", [SESSION])?;
        Ok(())
    })?;
    s.link.bind(session("n-b", None)).unwrap();
    call(&s.lab.service,json!({"tag":"create","provider":"fixture","session":"n-b","operation":"other","first":"hello"})).await?;
    s.drive("ensure_session").await?;
    assert!(s.lab.db.attempt(&id)?.is_none());
    assert!(history(&s.lab.service).await?["summary"]["issue"]["reason"].is_string());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn reopen_completes_only_the_claim_with_retirement_proof() -> Result<()> {
    let mut s = Scene::new().await?;
    let id = s.queue("stop").await?;
    s.reconnect(2);
    s.feed(&ended(2, &s.turn));
    s.lab.service.follow(SESSION, "w", 10).await?;
    let pending = s.lab.db.unclaimed(0, 1)?.pop().unwrap();
    // Reopen in the window between storing the proof and settling the claim.
    let reference = a::AttemptRef {
        session: SESSION.into(),
        attempt_id: id.clone(),
        epoch: 1,
    };
    s.lab.db.claim_with(
        "fixture",
        ACTOR,
        Some(&pending.item),
        &reference,
        |tx, _| {
            tx.execute(
                "INSERT INTO service_retired VALUES(?,?,?,'turn-ended',1)",
                (&id, SESSION, &pending.item),
            )?;
            Ok(())
        },
    )?;
    drop(s.link);
    let lab = s.lab.reopen();
    unknown(lab.receipt(&id).unwrap());
    for now in [12, 13] {
        lab.service.recover(now).await?;
        assert!(matches!(lab.receipt(&id), Some(Outcome::NotWritten(_))));
    }
    let results = lab
        .db
        .items(ACTOR, 0, 32)?
        .into_iter()
        .filter(|row| {
            matches!(&row.item.input,
        a::Input::EffectResult(r) if r.attempt_id==id && matches!(r.outcome,Outcome::NotWritten(_)))
        })
        .count();
    assert_eq!(results, 1);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn worker_exit_retires_unsent_person_end() -> Result<()> {
    let mut s = Scene::new().await?;
    let svc = &s.lab.service;
    call(svc, stop()).await?;
    unknown(svc.reserve(SESSION)?.unwrap().send(&s.link).await?);
    s.link.disconnect(s.c).unwrap();
    s.reconnect(1);
    let svc = &s.lab.service;
    svc.recover(8).await?;
    call(
        svc,
        json!({"tag":"end_worker","operation":"end","session":SESSION,"attempt_id":s.turn}),
    )
    .await?;
    let id = svc
        .reserve(SESSION)?
        .unwrap()
        .request()
        .attempt
        .attempt_id
        .clone();
    svc.recover(9).await?;
    assert!(s.lab.db.attempt(&id)?.is_none());
    s.feed(&event(
        2,
        json!({"event":"status","state":"exited","detail":null}),
    ));
    svc.recover(10).await?;
    s.retired(&id);
    let receipt = call(
        svc,
        json!({"tag":"lookup","session":SESSION,"operation":"end"}),
    )
    .await?;
    assert_eq!(receipt["not_written"], "worker-exited");
    assert_eq!(s.peer.commands().len(), 3);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn next_question_after_worker_resolution() -> Result<()> {
    answer_next_question(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn next_question_after_offline_approval_retired() -> Result<()> {
    answer_next_question(true).await
}

async fn answer_next_question(offline: bool) -> Result<()> {
    let mut s = Scene::new().await?;
    let ask = |n, id: &str| {
        event(
            n,
            json!({
                "event":"permission_request","request_id":id,
                "tool_call":{"title":id},"options":[{"optionId":"yes"}]
            }),
        )
    };
    let approve = |id: &str, sequence| {
        json!({
            "tag":"approve","session":SESSION,"operation":format!("approve-{id}"),
            "request":id,"option":"yes","epoch":1,"sequence":sequence
        })
    };
    s.feed(&ask(2, "q1"));
    s.lab.service.recover(7).await?;
    if offline {
        s.link.disconnect(s.c).unwrap();
        call(&s.lab.service, approve("q1", 1)).await?;
        s.reconnect(2);
    }
    let service = &s.lab.service;
    s.feed(&event(
        3,
        json!({"event":"permission_resolved","request_id":"q1","option_id":null}),
    ));
    service.recover(8).await?;
    if offline {
        let receipt = call(
            service,
            json!({"tag":"lookup","session":SESSION,"operation":"approve-q1"}),
        )
        .await?;
        assert_eq!(receipt["not_written"], "question-closed");
    }
    s.feed(&ask(4, "q2"));
    service.recover(9).await?;
    let h = history(service).await?;
    let card = &h["items"][0]["state"]["approval"];
    assert_eq!(card["request"], "q2");
    assert_eq!(card["sequence"], 2);
    call(service, approve("q2", 2)).await?;
    let answer = service.reserve(SESSION)?.expect("second answer");
    assert!(
        matches!(&answer.request().action,Action::Permission{request,option,..} if request=="q2" && option=="yes")
    );
    answer.send(&s.link).await?;
    assert_eq!(s.peer.commands().len(), 3);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn long_open_question_allows_a_durable_queued_prompt() -> Result<()> {
    const LATER: u64 = 3 * 60 * 60 * 1000;
    let mut s = Scene::new().await?;
    s.feed(&event(2,json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"}]})));
    s.lab.service.recover(7).await?;
    s.lab.service = s.lab.service.clone().with_clock(|| LATER);
    s.lab.service.recover(LATER).await?;
    let receipt = call(&s.lab.service, prompt()).await?;
    assert_eq!(receipt["tag"], "accepted");
    assert!(s.lab.service.reserve(SESSION)?.is_none());

    drop(s.link);
    s.lab = s.lab.reopen();
    s.lab.service = s.lab.service.clone().with_clock(|| LATER + 1);
    s.link = s.lab.line();
    s.c = open(&s.link, &s.peer, "reopen", vec![worker(2)]);
    let svc = &s.lab.service;
    svc.recover(LATER + 1).await?;
    let page = history(svc).await?;
    assert_eq!(page["items"][0]["state"]["approval"]["request"], "rq");
    assert_eq!(page["items"][1]["text"], "next");
    assert_eq!(page["items"][1]["state"]["reason"]["tag"], "queued");
    call(svc,json!({"tag":"approve","session":SESSION,"operation":"ok","request":"rq","option":"yes","epoch":1,"sequence":1})).await?;
    let answer = svc.reserve(SESSION)?.unwrap();
    assert!(matches!(answer.request().action, Action::Permission { .. }));
    unknown(answer.send(&s.link).await?);
    s.feed(&event(
        3,
        json!({"event":"permission_resolved","request_id":"rq","option_id":"yes"}),
    ));
    svc.recover(LATER + 2).await?;
    assert!(svc.reserve(SESSION)?.is_none());
    s.feed(&ended(4, &s.turn));
    svc.recover(LATER + 3).await?;
    let next = svc.reserve(SESSION)?.unwrap();
    assert!(next.request().action == Action::Prompt("next".into()));
    unknown(next.send(&s.link).await?);
    assert_eq!(call(svc, prompt()).await?, receipt);
    svc.recover(LATER + 4).await?;
    assert!(svc.reserve(SESSION)?.is_none());
    assert_eq!(
        s.peer
            .commands()
            .iter()
            .filter(|c| c["command"] == "prompt" && c["content"][0]["text"] == "next")
            .count(),
        1
    );
    Ok(())
}

async fn concurrent_posts(svc: &Joined) -> Result<()> {
    let (a, b) = tokio::join!(post(svc, prompt()), post(svc, prompt()));
    let receipt = call(svc, prompt()).await?;
    let mut accepted = 0;
    for (status, reply) in [a?, b?] {
        if status == 200 {
            assert_eq!(serde_json::to_value(reply)?, receipt);
            accepted += 1;
        } else {
            assert_eq!(status, 409);
            assert!(matches!(reply,Response::Problem(e) if e.rule=="still in progress"));
        }
    }
    assert!(accepted >= 1);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn after_stop_the_person_decides_the_exact_queue_once() -> Result<()> {
    for action in ["empty", "send_all", "drop"] {
        let mut s = Scene::new().await?;
        if action != "empty" {
            call(&s.lab.service, prompt()).await?;
        }
        s.queue("stop").await?;
        s.reconnect(2);
        s.feed(&ended(2, &s.turn));
        let svc = &s.lab.service;
        svc.recover(10).await?;
        assert!(svc.reserve(SESSION)?.is_none());
        let mut fresh =
            json!({"tag":"prompt","session":SESSION,"operation":"fresh","text":"fresh"});
        if action != "empty" {
            assert_eq!(
                history(svc).await?["stopped_queue"]["prompts"],
                json!(["next"])
            );
            fresh["after_stop"] = json!({"action":action,"prompts":["next"]});
        }
        call(svc, fresh.clone()).await?;
        call(svc, fresh).await?;
        let r = svc
            .reserve(SESSION)?
            .expect("new person prompt releases Stop");
        let expected = if action == "send_all" {
            "next"
        } else {
            "fresh"
        };
        assert!(matches!(&r.request().action, Action::Prompt(t) if t==expected));
        if action == "send_all" {
            // The new prompt follows when the waiting one is done.
            let id = r.request().attempt.attempt_id.clone();
            unknown(r.send(&s.link).await?);
            s.feed(&ack(&id, true));
            s.feed(&event(
                3,
                json!({"event":"turn_started","turn_id":id,"command_id":id}),
            ));
            s.feed(&ended(4, &id));
            svc.recover(11).await?;
            let r = svc.reserve(SESSION)?.expect("new prompt");
            assert!(matches!(&r.request().action, Action::Prompt(t) if *t==*"fresh"));
            continue;
        }
        if action == "drop" {
            drop(r);
            drop(s.link);
            let reopened = s.lab.reopen();
            let h = history(&reopened.service).await?;
            assert_eq!(h["items"][1]["state"]["tag"], "kept");
            assert_eq!(h["items"][1]["text"], "next");
            assert!(
                matches!(&reopened.service.reserve(SESSION)?.unwrap().request().action,Action::Prompt(t) if t=="fresh")
            );
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn stopped_question_without_resolution_releases_next_prompt() -> Result<()> {
    stopped_question(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn stopped_question_in_old_inventory_after_restart() -> Result<()> {
    stopped_question(true).await
}

async fn stopped_question(restart: bool) -> Result<()> {
    let mut s = Scene::new().await?;
    s.feed(&event(2,json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"}]})));
    s.lab.service.recover(8).await?;
    call(&s.lab.service, stop()).await?;
    let cancel = s.lab.service.reserve(SESSION)?.unwrap();
    let id = cancel.request().attempt.attempt_id.clone();
    unknown(cancel.send(&s.link).await?);
    s.feed(&ack(&id, true));
    s.lab.service.recover(9).await?;
    call(&s.lab.service, stop()).await?;
    assert!(s.lab.service.reserve(SESSION)?.is_none());
    assert_eq!(
        s.peer
            .commands()
            .iter()
            .filter(|c| c["command"] == "cancel_turn")
            .count(),
        1
    );
    s.feed(&ended(3, &s.turn));
    s.lab.service.recover(10).await?;
    call(&s.lab.service, prompt()).await?;
    if restart {
        drop(s.link);
        s.lab = s.lab.reopen();
        s.link = s.lab.line();
        let mut w = worker(3);
        w["pending_permissions"] = json!(["rq"]);
        s.c = open(&s.link, &s.peer, "again", vec![w]);
        s.lab.service.recover(11).await?;
    }
    s.drive("prompt").await?;
    assert_eq!(
        s.peer
            .commands()
            .iter()
            .filter(|c| c["command"] == "prompt" && c["content"][0]["text"] == "next")
            .count(),
        1
    );
    assert!(s.lab.service.reserve(SESSION)?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn stopped_question_crosses_answer_and_retires_it_without_a_write() -> Result<()> {
    let mut s = Scene::new().await?;
    let answer = s.queue("answer_permission").await?;
    let mut w = worker(2);
    w["pending_permissions"] = json!(["rq"]);
    w["current_turn_id"] = json!(s.turn);
    w["state"] = json!("busy");
    s.c = open(&s.link, &s.peer, "again", vec![w]);
    let svc = &s.lab.service;
    call(svc, stop()).await?;
    let stop = svc.reserve(SESSION)?.unwrap();
    assert!(stop.request().action == Action::Cancel);
    unknown(stop.send(&s.link).await?);
    s.feed(&ended(3, &s.turn));
    svc.recover(10).await?;
    s.retired(&answer);
    call(svc, prompt()).await?;
    s.drive("prompt").await?;
    assert_eq!(s.peer.commands().len(), 4);
    assert!(svc.reserve(SESSION)?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn stopped_command_needs_turn_end_and_never_clears_an_unrelated_question() -> Result<()> {
    let s = Scene::new().await?;
    let svc = &s.lab.service;
    call(svc, stop()).await?;
    let stop = svc.reserve(SESSION)?.unwrap();
    let id = stop.request().attempt.attempt_id.clone();
    unknown(stop.send(&s.link).await?);
    s.feed(&ack(&id, true));
    svc.recover(9).await?;
    assert_eq!(history(svc).await?["items"][0]["state"]["tag"], "running");
    // A new prompt may be accepted after the cancel acknowledgement,
    // but even a successful cancel write is not proof the turn ended.
    call(svc, prompt()).await?;
    svc.recover(10).await?;
    assert!(svc.reserve(SESSION)?.is_none());
    assert_eq!(s.peer.commands().len(), 3);
    s.feed(&ended(2, &s.turn));
    svc.recover(11).await?;
    let mut w = worker(2);
    w["pending_permissions"] = json!(["unrelated"]);
    s.feed(&frame(json!({"type":"snapshot","worker":w})));
    let next = svc.reserve(SESSION)?.unwrap();
    let attempt = next.request().attempt.attempt_id.clone();
    let out = next.send(&s.link).await?;
    assert!(matches!(&out,Outcome::NotWritten(n) if n.proof=="waiting-worker"));
    assert!(s.lab.db.attempt(&attempt)?.is_none());
    s.feed(&snap("w", 3, "running"));
    s.drive("prompt").await?;
    assert_eq!(s.peer.commands().len(), 4);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn unanswered_turn_releases_its_place_even_with_an_old_worker() -> Result<()> {
    for restart in [false, true] {
        let mut s = Scene::new().await?;
        s.feed(&event(2,json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"}]})));
        s.lab.service.recover(7).await?;
        s.feed(&ended(3, &s.turn));
        s.lab.service.recover(8).await?;
        if restart {
            drop(s.link);
            s.lab = s.lab.reopen();
            s.link = s.lab.line();
            let mut w = worker(3);
            w["pending_permissions"] = json!(["rq"]);
            s.c = open(&s.link, &s.peer, "again", vec![w]);
            s.lab.service.recover(9).await?;
        }
        assert_eq!(s.link.idle_workers().len(), 1);
        let svc = &s.lab.service;
        let late=post(svc,json!({"tag":"approve","session":SESSION,"operation":"late","request":"rq","option":"yes","epoch":1,"sequence":1})).await?;
        assert_eq!(late.0, 409);
        call(
            svc,
            json!({"tag":"end_worker","operation":"end","session":SESSION,"attempt_id":s.turn}),
        )
        .await?;
        svc.reserve(SESSION)?.unwrap().send(&s.link).await?;
        let cmd = s.peer.commands().pop().unwrap();
        assert_eq!(cmd["command"], "hibernate_session");
        if restart {
            assert_eq!(cmd["ended_questions"], json!([4, ["rq"]]));
        }
    }
    Ok(())
}

/// The service saw that the worker may go to sleep, and it was awake again
/// before the prompt took its turn. Nothing is stored: the same operation may
/// come again, and the page does that by itself for this answer.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_prompt_that_meets_a_waking_worker_may_come_again() -> Result<()> {
    let s = Scene::new().await?;
    let svc = &s.lab.service;
    let marker = |sql: &str| {
        s.lab.db.write_with(|tx| {
            assert_eq!(tx.execute(sql, [SESSION])?, 1);
            Ok(())
        })
    };
    marker(
        "INSERT INTO service_idle_queue SELECT session,epoch FROM service_runs WHERE session=?",
    )?;
    let (status, reply) = post(svc, prompt()).await?;
    assert_eq!(status, 409);
    assert!(
        matches!(&reply, Response::Problem(e) if e.rule
            == "not accepted: session busy, retry with the same operation ID"),
        "{reply:?}"
    );
    marker("DELETE FROM service_idle_queue WHERE session=?")?;
    call(svc, prompt()).await?;
    assert_eq!(history(svc).await?["items"][1]["text"], "next");
    Ok(())
}

#[path = "between.rs"]
mod between;
