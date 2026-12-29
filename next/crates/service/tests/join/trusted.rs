use super::*;
const ROOTS: &str = "session workspace is outside this Machine's trusted roots: ";
fn create() -> Value {
    json!({"tag":"create","provider":"codex","session":"n-a","operation":"one","first":"keep me"})
}
fn configure(root: &Path) -> Result<PathBuf> {
    let path = prepare(root)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["account"]["cwd"] = json!("/code/session");
    fs::write(&path, cfg.to_string())?;
    Ok(path)
}
pub(super) async fn connect(
    host: &Process,
    key: &Path,
    enc: &str,
    build: &str,
    roots: &[&str],
) -> Result<Socket> {
    let mut ws = prove_roots(host, key, enc, false, "fixture", build, roots).await?;
    let hello = read(&mut ws).await?;
    read(&mut ws).await?;
    let mut inv = frame("runtime");
    inv["frame"]["controller_epoch"] = hello["controller_epoch"].clone();
    ws.send(Message::Text(inv.to_string().into())).await?;
    Ok(ws)
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn workspace_gate_follows_authenticated_inventory() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = configure(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = connect(&host, &key, &enc, "0.1.0", &[]).await?;
    api(&host, &create()).await?;
    let check = || async {
        let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
        assert_eq!(page["summary"]["start"]["tag"], "held", "{page}");
        assert_eq!(
            page["summary"]["start"]["reason"],
            format!("{ROOTS}/code/session")
        );
        assert_eq!(page["items"][0]["text"], "keep me");
        let status = account_request(&host, json!({"tag":"status"})).await?;
        assert_eq!(
            status["holds"][0]["reason"],
            format!("{ROOTS}/code/session")
        );
        assert_eq!(status["holds"][0]["releasable"], false);
        Ok::<_, anyhow::Error>(())
    };
    check().await?;
    assert!(
        timeout(Duration::from_millis(200), read(&mut ws))
            .await
            .is_err()
    );
    drop(ws);
    let mut ws = connect(&host, &key, &enc, "0.1.0", &["/cod"]).await?;
    check().await?;
    let inventory = json!({"type":"event","event":{"event":"inventory","components":[],"observed_at_ms":100,
        "workspaces":[{"id":"demo","display_name":"demo","canonical_path":"/code"}]}});
    ws.send(Message::Text(inventory.to_string().into())).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(start["session"]["cwd"], "/code/session");
    assert_eq!(
        workers::ready(&mut ws, &start, "w").await?["content"][0]["text"],
        "keep me"
    );
    host.stop().await
}

async fn refusal(build: &str, path: &str, known: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = configure(root.path())?;
    let host = Process::start(&cfg).await?;
    let token = admin(&cfg, "issue", "host", "cli").await?;
    let headers = format!("Authorization: Bearer {token}\r\n");
    let cli = async |body: Value| {
        let (code, reply) = host
            .request(service::PATH, Some(&body.to_string()), &headers)
            .await?;
        ensure!(code == 200, "{code} {reply}");
        Ok::<_, anyhow::Error>(serde_json::from_str::<Value>(&reply)?)
    };
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = connect(&host, &key, &enc, build, &["/code"]).await?;
    cli(create()).await?;
    workers::next(&mut ws, "ensure_session").await?;
    let reason = format!("{ROOTS}{path}");
    send(&mut ws,json!({"type":"command_ack","session_id":"n-a","command_id":"ensure:n-a","accepted":false,"reason":reason})).await?;
    let history = json!({"tag":"history","session":"n-a"});
    timeout(Duration::from_secs(4), async {
        while api(&host, &history).await?["summary"]["issue"].is_null() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    for page in [cli(history.clone()).await?, api(&host, &history).await?] {
        assert_eq!(
            page["summary"]["start"]["tag"],
            if known { "refused" } else { "unknown" },
            "{page}"
        );
        assert!(
            page["summary"]["issue"]["reason"]
                .as_str()
                .unwrap()
                .contains(&reason),
            "{page}"
        );
        assert!(
            page["items"][0]["state"]["reason"]
                .as_str()
                .unwrap()
                .contains(&reason),
            "{page}"
        );
        assert_eq!(page["items"][0]["text"], "keep me");
        assert_eq!(page["summary"]["start"]["reason"], reason);
    }
    assert_eq!(cli(create()).await?["start"]["reason"], reason);
    if known {
        let resume = json!({"tag":"resume","operation":"fix","session":"n-a"});
        timeout(Duration::from_secs(4), async {
            loop {
                match api(&host, &resume).await {
                    Ok(_) => break,
                    Err(e) if e.to_string().contains("session busy") => {
                        tokio::time::sleep(Duration::from_millis(10)).await
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        let next = workers::next(&mut ws, "ensure_session").await?;
        let prompt = workers::ready(&mut ws, &next, "fresh").await;
        assert_eq!(prompt?["content"][0]["text"], "keep me");
    }
    host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn exact_workspace_refusal() -> Result<()> {
    refusal("0.1.0", "/code/session", true).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn other_directory_or_build_is_unknown_with_reason() -> Result<()> {
    refusal("0.1.0", "/code/session extra", false).await?;
    refusal("untested", "/code/session", false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn project_requires_its_advertised_source_before_preparation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = configure(root.path())?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/code/demo"}]);
    fs::write(&cfg, settings.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = connect(&host, &key, &enc, "0.1.0", &["/code"]).await?;
    let mut q = create();
    q["project"] = json!("demo");
    api(&host, &q).await?;
    let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
    assert_eq!(
        page["summary"]["start"]["reason"],
        format!("{ROOTS}/code/demo")
    );
    assert!(
        timeout(Duration::from_millis(200), read(&mut ws))
            .await
            .is_err()
    );
    drop(ws);
    let mut ws = connect(&host, &key, &enc, "0.1.0", &["/code/demo"]).await?;
    let request = read(&mut ws).await?;
    assert_eq!(request["command"]["payload"]["root"], "/code/demo");
    host.stop().await
}
