use super::*;

#[tokio::test]
async fn rv_a_sign_in_approved_before_the_end_finishes_after_it() {
    let w = World::new();
    let other = w.start().await;
    let back = w.approve(
        &other,
        Token {
            approved: -20,
            ..Token::default()
        },
    );
    let current = w.sign_in().await;
    let ask = Ask::default().session(&current).origin(ORIGIN);
    let r = call(
        w.signin.all_browsers(|| true),
        Method::POST,
        "/auth/sign-out-all",
        ask,
    )
    .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(w.sessions(), 0);
    w.pass(15);
    let r = w.come_back(&back, &other.cookie).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(w.token_requests(), 1);
    assert_eq!(w.sessions(), 0);
}

#[tokio::test]
async fn rv_one_unreadable_record() {
    let w = World::new();
    let old = w.sign_in().await;
    let current = w.sign_in().await;
    let dir = w.dir.path().join("state/persons");
    let unreadable = dir.join(store::digest("broken"));
    fs::write(&unreadable, [0xff]).unwrap();
    let foreign = dir.join(store::digest("other"));
    fs::write(
        &foreign,
        serde_json::json!({"issuer":ISSUER,"subject":"other","expires":w.issuer.now()+DAY})
            .to_string(),
    )
    .unwrap();
    let cleared = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = cleared.clone();
    let ask = Ask::default().session(&current).origin(ORIGIN);
    let r = call(
        w.signin.all_browsers(move || {
            observed.store(true, Ordering::SeqCst);
            true
        }),
        Method::POST,
        "/auth/sign-out-all",
        ask,
    )
    .await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    for session in [old, current] {
        assert_eq!(
            w.who(Ask::default().session(&session)),
            Err(Refusal::BadCredential)
        );
    }
    assert!(cleared.load(Ordering::SeqCst));
    assert_eq!(fs::read(unreadable).unwrap(), [0xff]);
    assert!(foreign.is_file());
    assert_eq!(w.sessions(), 2);
    assert_eq!(r.headers()["x-matrix-unresolved"], "1");
    assert_eq!(r.headers()["x-matrix-revoked"], "2");
    assert!(r.headers().contains_key(header::SET_COOKIE));
}

#[tokio::test]
async fn rv_proof_edges() {
    let mut w = World::new();
    let end = |w: &World, t: &str, o: &str| {
        let ask = Ask::default().session(t).origin(o);
        call(
            w.signin.all_browsers(|| true),
            Method::POST,
            "/auth/sign-out-all",
            ask,
        )
    };
    let a = w.sign_in().await;
    w.pass(299);
    let other = w.sign_in().await; // a second browser with a fresh proof lends nothing to a
    assert_eq!(end(&w, &a, "https://evil.test").await.status(), 403);
    w.pass(1);
    assert_eq!(end(&w, &a, ORIGIN).await.status(), 428);
    w.reopen(|_| {});
    assert_eq!(end(&w, &other, ORIGIN).await.status(), 428);
    // Duplicate credentials are refused.
    let two = Ask::default().session(&a).session(&other).origin(ORIGIN);
    let r = call(
        w.signin.all_browsers(|| true),
        Method::POST,
        "/auth/sign-out-all",
        two,
    )
    .await;
    assert_eq!(r.status(), 403);
    assert_eq!(w.sessions(), 2);
}

#[tokio::test]
async fn rv_another_process_and_reopened_store_enforce_the_approval_cutoff() {
    let mut w = World::new();
    let current = w.sign_in().await;
    let first = w.signin.clone();
    w.reopen(|_| {});
    let pending = w.start().await;
    let back = w.approve(&pending, Token::default());
    let ask = Ask::default().session(&current).origin(ORIGIN);
    let r = call(
        first.all_browsers(|| true),
        Method::POST,
        "/auth/sign-out-all",
        ask,
    )
    .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // This other process did not see the pending list cleared.
    assert_eq!(w.come_back(&back, &pending.cookie).await.status(), 401);
    w.reopen(|_| {});
    w.pass(1);
    let later = w.start().await;
    let back = w.approve(
        &later,
        Token {
            approved: -1,
            ..Token::default()
        },
    );
    assert_eq!(w.come_back(&back, &later.cookie).await.status(), 401);
    assert_eq!(w.sessions(), 0);
    w.sign_in().await;
}

#[tokio::test]
async fn rv_end_while_the_issuer_answer_is_in_flight() {
    let mut w = World::new();
    let current = w.sign_in().await;
    let first = w.signin.clone();
    let (network, clock) = (w.issuer.clone(), w.issuer.clone());
    let sent = Arc::new(tokio::sync::Notify::new());
    let resume = Arc::new(tokio::sync::Notify::new());
    let gates = (sent.clone(), resume.clone());
    let fetch: issuer::Fetch = Box::new(move |request| {
        let pause = request.uri().path().ends_with("/token");
        let answer = network.answer(&request);
        let (sent, resume) = gates.clone();
        Box::pin(async move {
            if pause {
                sent.notify_one();
                resume.notified().await;
            }
            answer
        })
    });
    w.signin = SignIn::with(config(&w.dir), fetch, Arc::new(move || clock.now())).unwrap();
    let pending = w.start().await;
    let back = w.approve(&pending, Token::default());
    let callback = w.come_back(&back, &pending.cookie);
    tokio::pin!(callback);
    tokio::select! {
        () = sent.notified() => {},
        _ = &mut callback => panic!("token exchange was not suspended"),
    }
    let ask = Ask::default().session(&current).origin(ORIGIN);
    let r = call(
        first.all_browsers(|| true),
        Method::POST,
        "/auth/sign-out-all",
        ask,
    )
    .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    resume.notify_one();
    assert_eq!(callback.await.status(), 401);
    assert_eq!(w.sessions(), 0);
}

#[test]
fn rv_end_has_priority_before_the_blocking_task_runs() {
    tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let w = World::new();
            let browser = w.sign_in().await;
            let (release, hold) = std::sync::mpsc::channel::<()>();
            let busy = tokio::task::spawn_blocking(move || hold.recv());
            let ask = Ask::default().session(&browser).origin(ORIGIN);
            let end = call(
                w.signin.all_browsers(|| true),
                Method::POST,
                "/auth/sign-out-all",
                ask,
            );
            tokio::pin!(end);
            tokio::select! {
                biased;
                _ = &mut end => panic!("sign-out did not queue"),
                () = tokio::task::yield_now() => {}
            }
            assert!(
                w.signin.browser_registration().is_err(),
                "a registration passed a waiting sign-out"
            );
            assert!(matches!(
                w.signin
                    .reserve_push(&Ask::default().session(&browser).headers()),
                Err(StatusCode::CONFLICT)
            ));
            release.send(()).unwrap();
            busy.await.unwrap().unwrap();
            assert_eq!(end.await.status(), 204);
            assert!(w.signin.browser_registration().is_ok());
        });
}

#[test]
fn rv_push_slots_are_bounded_and_released() {
    let w = World::new();
    let reserve = |n: usize| {
        w.signin
            .reserve_push(&Ask::default().session(&format!("browser-{n}")).headers())
    };
    let mut slots = (0..8).map(|n| reserve(n).unwrap()).collect::<Vec<_>>();
    assert!(matches!(reserve(8), Err(StatusCode::TOO_MANY_REQUESTS)));
    drop(slots.pop());
    assert!(reserve(7).is_ok());
    assert!(reserve(8).is_ok());
}

#[tokio::test]
async fn release_waits_for_a_browser_challenge_only_until_it_expires() {
    let w = World::new();
    assert!(!w.signin.pending_signin());
    let _challenge = w.start().await;
    assert!(w.signin.pending_signin());
    w.pass(301);
    assert!(!w.signin.pending_signin());
}

#[tokio::test]
async fn rv_sign_out_all_survives_switching_back_to_either_protocol() {
    use cardea_core::{installation::STANDARD_ISSUER, kernel_v4::machine};

    for original in [ISSUER, STANDARD_ISSUER] {
        let mut w = World::new();
        let seed = [17; 32];
        let path = w.dir.path().join("v1");
        fs::write(&path, URL_SAFE_NO_PAD.encode(seed)).unwrap();
        mode(&path, 0o600);
        let switch = |w: &mut World, issuer: &str| {
            w.reopen(|cfg| {
                if issuer == STANDARD_ISSUER {
                    cfg.issuer = issuer.into();
                    cfg.registration = Registration::V1 {
                        kid: machine::SigningKey::from_seed(&seed).public_key().key_id(),
                        callback_uri: format!("{ORIGIN}{CALLBACK}"),
                    };
                    cfg.client_secret_file = path.clone();
                }
            });
        };
        let persons = store::Persons::open(&w.dir.path().join("state")).unwrap();
        let now = w.issuer.now();
        let grant = |issuer: &str, owner: &str| {
            persons
                .create(
                    "",
                    &store::Person {
                        issuer: issuer.into(),
                        subject: owner.into(),
                        expires: now + DAY,
                    },
                )
                .unwrap()
        };
        let foreign = "https://other.test/oauth2/v4";
        let elsewhere = grant(foreign, OWNER);
        let other_owner = grant(original, "other");
        let ask = |t: &Secret| Ask::default().session(t.expose()).origin(ORIGIN);
        switch(&mut w, original);
        let old = grant(original, OWNER);
        assert_eq!(w.who(ask(&old)), owner());
        let active = if original == ISSUER {
            STANDARD_ISSUER
        } else {
            ISSUER
        };
        switch(&mut w, active);
        assert_eq!(w.who(ask(&old)), Err(Refusal::BadCredential));
        let current = grant(active, OWNER);
        w.signin.0.record_test_approval(current.expose());
        let response = call(
            w.signin.all_browsers(|| true),
            Method::POST,
            "/auth/sign-out-all",
            ask(&current),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(w.who(ask(&current)), Err(Refusal::BadCredential));
        switch(&mut w, original);
        assert_eq!(w.who(ask(&old)), Err(Refusal::BadCredential));
        for issuer in [original, active] {
            assert_eq!(persons.cutoff(issuer, OWNER).unwrap(), Some(now));
        }
        assert_eq!(persons.cutoff(foreign, OWNER).unwrap(), None);
        assert_eq!(persons.cutoff(original, "other").unwrap(), None);
        for saved in [elsewhere, other_owner] {
            persons.read_person(&store::digest(saved.expose())).unwrap();
        }
    }
}

#[tokio::test]
async fn rv_both_cutoffs_must_be_durable_before_removing_sessions() {
    let w = World::new();
    let old = w.sign_in().await;
    let current = w.sign_in().await;
    let dir = w.dir.path().join("state/persons");
    // A directory makes the second cutoff inaccessible.
    fs::create_dir(dir.join(format!(
        ".ended-{}-{}",
        store::digest(cardea_core::installation::STANDARD_ISSUER),
        store::digest(OWNER)
    )))
    .unwrap();
    let response = call(
        w.signin.all_browsers(|| true),
        Method::POST,
        "/auth/sign-out-all",
        Ask::default().session(&current).origin(ORIGIN),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    for token in [old, current] {
        assert_eq!(w.who(Ask::default().session(&token)), owner());
    }
}
