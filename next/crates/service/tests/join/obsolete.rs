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
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let cat = catalog().await?;
        let service = fixture_service(db.clone(), cat.clone(), "fixture".into());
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
            "answer_permission"=>self.feed(&event(2,json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"option_id":"yes"}]}))),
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
            if kind == "stop" {
                call(svc, resume()).await?;
            }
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
            json!({"event":"status","state":"crashed","detail":null}),
        ));
        let svc = &s.lab.service;
        svc.recover(10).await?;
        s.retired(&id);
        if kind == "write_prompt" {
            let page = history(svc).await?;
            assert_eq!(page["items"][1]["state"]["tag"], "kept");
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
        json!({"event":"status","state":"crashed","detail":null}),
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
                "tool_call":{"title":id},"options":[{"option_id":"yes"}]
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
