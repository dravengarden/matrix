use super::*;

#[tokio::test]
#[ignore = "staged Pack"]
async fn replacement_does_not_interrupt_running_worker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let s = Joined::new(db.clone(), cat.clone(), "fixture".into());
    let id = running(&db, &s, person()).await?;
    receive(
        &db,
        2,
        &event(
            1,
            json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"option_id":"yes"}]}),
        ),
    )?;
    s.follow("n-a", "w", 4).await?;
    let old = cat.pin("fixture")?.digest().to_owned();
    let tmp = tempfile::tempdir()?;
    fs::write(tmp.path().join("manifest.json"),json!({"id":"fixture","version":"2","actors":[],"requested_rights":[],"settings_schema":"{}","machine_program":"fake","contract_version":"1"}).to_string())?;
    let d = Directory::read(tmp.path())?;
    let hash = d.digest().to_owned();
    cat.install(
        d,
        &hash,
        Some(&old),
        Runtime::pinned().await?,
        Limits::default(),
        &[],
    )
    .await?;
    call(&s,json!({"tag":"approve","session":"n-a","operation":"ap","request":"rq","epoch":1,"sequence":1,"option":"yes"})).await?;
    call(
        &s,
        json!({"tag":"prompt","session":"n-a","operation":"two","text":"other"}),
    )
    .await?;
    call(
        &s,
        json!({"tag":"stop","session":"n-a","operation":"st","prompt":"one"}),
    )
    .await?;
    receive(
        &db,
        3,
        &event(
            2,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
        ),
    )?;
    s.follow("n-a", "w", 5).await?;
    assert_eq!(history(&s).await?["items"][0]["state"]["tag"], "ended");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_receipt_is_unknown_and_same_id_recovers() -> Result<()> {
    use tower::ServiceExt;
    struct Lost(Joined);
    impl Backend for Lost {
        async fn execute(&self, c: Caller, r: Request) -> Result<Response, Problem> {
            self.0.execute(c, r).await?;
            Err(service::problem("operation", "outcome unknown", ""))
        }
    }
    let (_dir, db, s) = setup().await?;
    let app = router(Lost(s.clone())).layer(axum::Extension(person()));
    let request = axum::http::Request::post(service::PATH)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(create().to_string()))?;
    let response = app.oneshot(request).await?;
    assert_eq!(response.status(), 500);
    let reply: Value =
        serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 4096).await?)?;
    assert!(reply["rule"].as_str().unwrap().contains("unknown"));
    assert_eq!(call(&s, create()).await?["operation"], "one");
    assert_eq!(db.unclaimed(0, 10)?.len(), 1);
    Ok(())
}
