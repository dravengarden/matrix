use super::*;
use idle_recovery::*;
use pausing::{begins, ends, running};
use trash::{change, soon};

const COOKIE: &str = "Cookie: __Host-session=synthetic\r\n";
fn person() -> String {
    format!("Origin: https://{NAME}\r\n{COOKIE}")
}
async fn raw(host: &Process, path: &str, q: &Value, headers: &str) -> Result<(u16, String)> {
    host.request(path, Some(&q.to_string()), headers).await
}
fn close(session: &str, op: &str) -> Value {
    json!({"tag":"close","session":session,"operation":op})
}
async fn summary(host: &Process) -> Result<Value> {
    Ok(history(host, "n-a").await?["summary"].clone())
}
async fn settled(host: &Process, want: impl Fn(&Value) -> bool) -> Result<Value> {
    let mut last = Value::Null;
    for _ in 0..250 {
        last = summary(host).await?;
        if want(&last) {
            return Ok(last);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    anyhow::bail!("not settled {last}")
}
async fn sent() -> Result<Lab> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    soon(&l.host, &more("second")).await?;
    Ok(l)
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_healthy() -> Result<()> {
    let mut l = sent().await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    for _ in 0..10 {
        let row = summary(&l.host).await?;
        assert!(row["issue"].is_null(), "{row}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    begins(&mut l.ws, "w", 5, &p).await?;
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_reload() -> Result<()> {
    let mut l = sent().await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    let id = p["command_id"].as_str().unwrap();
    soon(&l.host, &more("third")).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    let row = settled(&l.host, |s| s["issue"].is_object()).await?;
    assert_eq!(row["issue"]["input_id"], format!("worker:delivery:{id}"));
    assert!(row["issue"]["reason"].as_str().unwrap().contains("Reload"));
    assert_eq!(row["worker"]["attempt_id"], id);
    quiet(&mut l.ws).await?;
    let end = json!({"tag":"end_worker","session":"n-a","operation":"out","attempt_id":id});
    let result = api(&l.host, &end).await?;
    assert_eq!(api(&l.host, &end).await?, result);
    workers::next(&mut l.ws, "hibernate_session").await?;
    quiet(&mut l.ws).await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    let row = settled(&l.host, |s| {
        s["worker"]["state"] == "ended" && s["again"] == "offered"
    })
    .await?;
    assert!(row["issue"].is_null(), "{row}");
    soon(&l.host, &change("resume", "re")).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    let p = workers::ready(&mut l.ws, &start, "w2").await?;
    assert_eq!(p["content"][0]["text"], "third");
    begins(&mut l.ws, "w2", 2, &p).await?;
    running(&l, "third").await?;
    ends(&mut l.ws, "w2", 3, &p).await?;
    assert_eq!(api(&l.host, &more("second")).await?["tag"], "accepted");
    assert_eq!(
        history(&l.host, "n-a").await?["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["prompt"] == "second")
            .unwrap()["state"]["tag"],
        "unknown"
    );
    quiet(&mut l.ws).await?;
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_timer() -> Result<()> {
    let l = lab_with(600_000, false, true).await?;
    let timer = |op: &str| json!({"session":"n-a","operation":op,"text":"timed","schedule":{"delivery":"back","fire_at_ms":Time.now().day_ms+60000}});
    let q = timer("timed");
    assert_eq!(raw(&l.host, "/v1/drafts/time", &q, &person()).await?.0, 200);
    assert_eq!(
        api(&l.host, &close("n-a", "timed")).await?["tag"],
        "accepted"
    );
    assert_eq!(api(&l.host, &close("n-a", "late")).await?["tag"], "closed");
    assert_eq!(
        raw(&l.host, "/v1/drafts/time", &timer("late"), &person())
            .await?
            .0,
        409
    );
    l.host.stop().await
}
async fn movement(first: bool) -> Result<()> {
    let l = lab_with(600_000, false, true).await?;
    api(&l.host, &create("n-b")).await?;
    api(
        &l.host,
        &json!({"tag":"save_draft","session":"n-a","operation":"mine","text":"parked"}),
    )
    .await?;
    let q = json!({"session":"n-a","to_session":"n-b","operation":"mv","draft":{"id":"mine","revision":1}});
    if first {
        assert_eq!(api(&l.host, &close("n-a", "mv")).await?["tag"], "closed");
    }
    assert_eq!(
        raw(&l.host, "/v1/drafts/move", &q, &person()).await?.0,
        if first { 409 } else { 200 }
    );
    assert_eq!(
        api(&l.host, &close("n-a", "mv")).await?["tag"],
        if first { "closed" } else { "accepted" }
    );
    let drafts = api(
        &l.host,
        &json!({"tag":"drafts","session":if first{"n-a"}else{"n-b"}}),
    )
    .await?;
    assert!(drafts.to_string().contains("parked"));
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_move_first() -> Result<()> {
    movement(false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn delivery_close_first() -> Result<()> {
    movement(true).await
}
