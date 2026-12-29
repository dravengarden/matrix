use super::*;

#[tokio::test]
#[ignore = "staged Pack and Bun"]
async fn page_refusals_do_not_stall_the_session() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    until_running(&l.host).await?;
    install_next(&l)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["automatic_updates"] = json!(true);
    cfg["folders"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 3)];
    again(&mut l, true, alive).await?;
    let mut driver = tokio::process::Command::new("bun");
    driver
        .env("END_TURN", l.root().join("end-turn"))
        .arg("../../gui/fixture/refusals.ts")
        .arg(l.host.addr.to_string())
        .arg(NAME);
    let mut child = driver.kill_on_drop(true).spawn()?;
    let mut beat = tokio::time::interval(Duration::from_secs(1));
    let status = loop {
        tokio::select! {
            s = child.wait() => break s?,
            _ = beat.tick() => {
                if fs::metadata(l.root().join("end-turn")).is_ok() {
                    fs::remove_file(l.root().join("end-turn"))?;
                    finish(&mut l).await?;
                }
                l.ws.send(Message::Text(json!({"type":"heartbeat","sent_at_ms":Time.now().day_ms}).to_string().into())).await?;
            }
        }
    };
    assert!(status.success());
    l.host.stop().await
}
