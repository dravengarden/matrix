use super::*;

async fn denied(
    host: &Process,
    origin: Option<&str>,
    cookie: bool,
    token: Option<&str>,
) -> Result<u16> {
    let mut req = format!("ws://{}/v1/terminal/n-a", host.addr).into_client_request()?;
    let h = req.headers_mut();
    h.insert("host", NAME.parse()?);
    if let Some(value) = origin {
        h.insert("origin", value.parse()?);
    }
    if cookie {
        h.insert("cookie", "__Host-session=synthetic".parse()?);
    }
    if let Some(value) = token {
        h.insert("authorization", format!("Bearer {value}").parse()?);
    }
    match connect_async(req).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            Ok(response.status().as_u16())
        }
        _ => anyhow::bail!("expected a refused upgrade"),
    }
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn terminal_requires_an_offer_and_recent_owner_browser() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let cookie = "Cookie: __Host-session=synthetic\r\n";
    let origin = format!("https://{NAME}");
    let host = Process::start(&cfg).await?;
    assert_eq!(host.request("/v1/terminal", None, cookie).await?.0, 404);
    assert_eq!(denied(&host, Some(&origin), true, None).await?, 404);
    host.stop().await?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["terminal"] = json!(["elsewhere"]);
    fs::write(&cfg, data.to_string())?;
    assert!(Config::read(&cfg).is_err());
    data["terminal"] = json!(["fixture"]);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    assert_eq!(host.request("/v1/terminal", None, cookie).await?.0, 200);
    assert_eq!(denied(&host, Some(&origin), true, None).await?, 428);
    for other in [None, Some("https://other.invalid")] {
        assert!(matches!(denied(&host, other, true, None).await?, 401 | 403));
    }
    for kind in ["session", "host"] {
        let token = admin(&cfg, "issue", kind, "n-a").await?;
        assert!(matches!(
            denied(&host, Some(&origin), false, Some(&token)).await?,
            401 | 403
        ));
        assert!(matches!(
            denied(&host, Some(&origin), true, Some(&token)).await?,
            401 | 403
        ));
    }
    host.stop().await
}
