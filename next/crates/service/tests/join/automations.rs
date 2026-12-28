use super::*;

const PATH: &str = "/v1/automations";

#[tokio::test]
#[ignore = "staged Pack"]
async fn held_automation_never_creates_a_session() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let list = json!({"action":"list"}).to_string();
    let host = Process::start(&cfg).await?;
    assert_eq!(host.request(PATH, Some(&list), &headers).await?.0, 404);
    host.stop().await?;

    let mut config: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    config["access_modes"] = json!(true);
    config["settings_automations"] = json!(true);
    fs::write(&cfg, config.to_string())?;
    let host = Process::start(&cfg).await?;
    let token = admin(&cfg, "issue", "host", "fixture").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(host.request(PATH, Some(&list), &bearer).await?.0, 403);
    let stage = json!({"action":"stage","id":"morning","operation":"stage","expected":0,
        "plan":{"account":"fixture","machine":"fixture","title":"Daily",
            "project":"demo","text":"report","every_ms":3600000,"window_ms":0}});
    let mut wrong = stage.clone();
    wrong["plan"]["account"] = json!("missing");
    assert_eq!(
        host.request(PATH, Some(&wrong.to_string()), &headers)
            .await?
            .0,
        409
    );
    for _ in 0..2 {
        let (status, reply) = host
            .request(PATH, Some(&stage.to_string()), &headers)
            .await?;
        assert_eq!(status, 200, "{reply}");
        assert_eq!(
            serde_json::from_str::<Value>(&reply)?["rows"][0]["revision"],
            1
        );
    }
    let challenge =
        json!({"action":"challenge","id":"morning","operation":"activate","expected":1});
    assert_eq!(
        host.request(PATH, Some(&challenge.to_string()), &headers)
            .await?
            .0,
        428
    );
    host.stop().await?;

    // An approved fixture due during downtime. This browser has no issuer
    // approval, so it cannot create that state via the public endpoint.
    let journal = || Journal::open(&root.path().join("ledger"), &root.path().join("witness"));
    journal()?.write_with(|tx| {
        assert_eq!(
            tx.execute(
                "UPDATE automations SET state='active',revision=2,due=? WHERE id='morning'",
                [Time.now().day_ms]
            )?,
            1
        );
        Ok(())
    })?;
    config["account"]["admitted"] = json!(false);
    fs::write(&cfg, config.to_string())?;
    let host = Process::start(&cfg).await?;
    let show = json!({"action":"show","id":"morning"}).to_string();
    timeout(Duration::from_secs(6), async {
        loop {
            let (status, body) = host.request(PATH, Some(&show), &headers).await?;
            assert_eq!(status, 200);
            let data: Value = serde_json::from_str(&body)?;
            if data["runs"][0]["state"] == "blocked" {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;
    host.stop().await?;
    journal()?.read_with(|tx| {
        assert_eq!(
            tx.query_row("SELECT count(*) FROM service_sessions", [], |r| r
                .get::<_, usize>(0))?,
            0
        );
        Ok(())
    })
}
