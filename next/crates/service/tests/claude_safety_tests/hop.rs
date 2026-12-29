use super::*;
use service::join::ProviderKind;

#[tokio::test]
async fn page_retry_and_late_copies_reach_the_endpoint_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let provider = "claude-code";
    let plugins = catalog_for(provider).await?;
    let digest = plugins.pin(provider)?.digest().to_owned();
    let service = fixture_service(db.clone(), plugins, "fixture".into())
        .with_provider_kinds([(digest, ProviderKind::Claude)]);
    call(
        &service,
        json!({"tag":"create","provider":provider,"session":"n-a","operation":"create"}),
    )
    .await?;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let app = router(service.clone()).layer(axum::Extension(Caller::Person {
        subject: "reader".into(),
    }));
    let http = tokio::spawn(async move { axum::serve(listener, app).await });
    let status = tokio::process::Command::new("bun")
        .arg("../../gui/fixture/claudeHop.ts")
        .arg(format!("http://{address}"))
        .status()
        .await?;
    http.abort();
    assert!(status.success());
    let count = db.read_with(|tx| {
        Ok(tx.query_row(
        "SELECT count(*) FROM deliveries WHERE recipient='session:n-a' AND input_id='command:one'",
        [], |row|row.get::<_,u64>(0))?)
    })?;
    assert_eq!(count, 1);
    assert_eq!(
        history(&service).await?["items"].as_array().unwrap().len(),
        1
    );
    let binding = |worker| {
        let mut s = session("n-a", worker);
        s.launch.provider = provider.into();
        s
    };

    let store = Store::default();
    store.route(&binding(None).launch);
    let account = account::adapter(db.clone(), service.clone(), store.clone());
    let link = machine_link::Link::new("node".into(), account, store.clone());
    let peer = Machine::new(&store, None);
    peer.allow_anthropic();
    link.enroll(enrollment()).unwrap();
    let c = link.connect(peer.clone(), challenge("first"), 0).unwrap();
    let feed = |text: String| link.receive(c, &text, 1).unwrap();
    feed(hello("first").to_string());
    feed(inventory(vec![]));
    link.bind(binding(None)).unwrap();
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
    link.bind(binding(Some("w"))).unwrap();
    let mut snapshot = worker(0);
    snapshot["launch"]["provider"] = json!(provider);
    feed(frame(json!({"type":"snapshot","worker":snapshot})));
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
    let prompt = send().await?;
    feed(started(1, &prompt.attempt_id));
    let proof = link.lookup(&prompt.attempt_id).await;
    assert!(matches!(proof, Outcome::Written(_)));
    service.record_result(&prompt, &proof)?;
    service.step("n-a", 2).await?;
    service.step("n-a", 2).await?;
    assert!(service.reserve("n-a")?.is_none());
    let commands = peer.commands();
    assert_eq!(
        commands.iter().filter(|c| c["command"] == "prompt").count(),
        1
    );
    assert!(
        commands
            .last()
            .unwrap()
            .to_string()
            .contains("ordinary message")
    );
    Ok(())
}
