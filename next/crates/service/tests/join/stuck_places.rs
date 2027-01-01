// 1 January 2027: one of two places belonged to a start the Machine had lost,
// with an End it had answered "no live worker", the other to a review that was
// done. The next review waited until the idle time of the first had passed.
use super::*;

const LOST: &str = "n-lost";

fn two(v: &mut Value) {
    let limits = &mut v["account"]["policy"]["limits"];
    limits["sessions_at_once"] = json!(2);
    limits["starts_per_hour"] = json!(30);
    v["idle_hibernate_ms"] = json!(3_600_000);
    v["hibernate"] = json!(true);
}

/// The service ends without a word. The Machine then lists only these workers.
async fn again(r: &mut Rig, binary: &Path, alive: &[&str]) -> Result<()> {
    r.host.child.kill().await?;
    r.host = Process::start_with(&r.cfg, binary).await?;
    let alive = alive
        .iter()
        .map(|s| r.worker(s))
        .collect::<Result<Vec<_>>>()?;
    r.ws = workers::inventory_of(&r.host, &r.line.0, &r.line.1, alive).await?;
    Ok(())
}

/// A lost start with its answered End, and a session that is done and idle.
async fn stuck(root: &Path, binary: &Path) -> Result<Rig> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["account"]["policy"]["write_ms"] = json!(15_000);
    v["account"]["policy"]["lease_ms"] = json!(10_000);
    two(&mut v);
    fs::write(&cfg, v.to_string())?;
    let mut r = Rig::launch(root, cfg, binary).await?;
    r.lost = Some(LOST);
    r.person(create(LOST)).await?;
    r.until("the start did not leave", |r| r.launched() == [LOST])
        .await?;
    again(&mut r, binary, &[]).await?;
    let id = r.hist(LOST).await?["summary"]["start"]["attempt_id"].clone();
    r.person(json!({"tag":"end_worker","session":LOST,"operation":"end","attempt_id":id}))
        .await?;
    for n in 0.. {
        let page = r.hist(LOST).await?;
        if page["summary"]["issue"]["input_id"]
            .as_str()
            .is_some_and(|i| i.starts_with("worker:force:"))
        {
            break;
        }
        ensure!(n < 200, "the End was not answered: {page}");
        r.pump(25).await?;
    }
    r.person(create("n-done")).await?;
    r.until("the second place stayed empty", |r| {
        r.texts("n-done") == ["keep"]
    })
    .await?;
    r.finish("n-done", "EndTurn").await?;
    r.idle("n-done").await?;
    Ok(r)
}

/// The new session runs within seconds, and nothing else was told anything.
async fn starts(r: &mut Rig) -> Result<()> {
    let since = tokio::time::Instant::now();
    r.until("the new session did not start", |r| {
        r.texts("n-new") == ["keep"] || since.elapsed() > Duration::from_secs(8)
    })
    .await?;
    let page = r.hist("n-new").await?;
    ensure!(
        r.slept == ["n-done"] && r.texts("n-new") == ["keep"] && r.prompts.len() == 2,
        "slept {:?}, told {:?}, {}",
        r.slept,
        r.prompts,
        page["summary"]
    );
    let lost = r.hist(LOST).await?;
    ensure!(lost["summary"]["queued"] == 1, "{lost}");
    Ok(())
}

#[tokio::test]
#[ignore = "staged service"]
async fn done_session_yields_beside_a_lost_start_with_an_answered_end() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = stuck(root.path(), Path::new(BIN)).await?;
    r.person(create("n-new")).await?;
    starts(&mut r).await?;
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn done_session_yields_after_a_restart_too() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = stuck(root.path(), Path::new(BIN)).await?;
    // Accepted while nobody can end the idle worker.
    r.ws.close(None).await?;
    r.person(create("n-new")).await?;
    again(&mut r, Path::new(BIN), &["n-done"]).await?;
    starts(&mut r).await?;
    r.host.stop().await
}

/// As in the old system: with the result stored, the worker of a call ends at
/// once, also when nobody needs its place. The result stays and a later
/// message resumes the same conversation.
#[tokio::test]
#[ignore = "staged service"]
async fn a_finished_call_gives_its_place_back_at_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(4);
        v["idle_hibernate_ms"] = json!(3_600_000);
    })
    .await?;
    let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
    let child = a["value"]["child"].as_str().context("child")?.to_owned();
    let get = json!({"call":a["value"]["call"]});
    r.until("the child did not start", |r| r.texts(&child) == ["look"])
        .await?;
    r.pump(1000).await?;
    ensure!(r.slept.is_empty(), "a working child slept");
    r.finish(&child, "EndTurn").await?;
    let since = tokio::time::Instant::now();
    r.until("the child kept its place", |r| {
        !r.slept.is_empty() || since.elapsed() > Duration::from_secs(8)
    })
    .await?;
    ensure!(r.slept == [child.clone()], "{:?}", r.slept);
    let state = r.ask("n-a", "read", "calls.get", get).await?;
    ensure!(state["value"]["state"] == "finished", "{state}");
    r.say(&child, "more").await?;
    r.until("the child did not resume", |r| {
        r.texts(&child) == ["look", "more"]
    })
    .await?;
    // A person goes on with it, so the usual idle time counts again.
    r.finish(&child, "EndTurn").await?;
    r.idle(&child).await?;
    r.pump(1500).await?;
    ensure!(r.slept == [child], "{:?}", r.slept);
    r.host.stop().await
}

/// Also the worker of a call that its caller stopped.
#[tokio::test]
#[ignore = "staged service"]
async fn a_stopped_call_gives_its_place_back_at_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(4);
        v["idle_hibernate_ms"] = json!(3_600_000);
    })
    .await?;
    let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
    let child = a["value"]["child"].as_str().context("child")?.to_owned();
    r.until("the child did not start", |r| r.texts(&child) == ["look"])
        .await?;
    let stop = json!({"call":a["value"]["call"]});
    let stopped = r.ask("n-a", "stop", "calls.cancel", stop).await?;
    ensure!(stopped["state"] == "ok", "{stopped}");
    r.pump(500).await?;
    r.finish(&child, "Cancelled").await?;
    let since = tokio::time::Instant::now();
    r.until("the child kept its place", |r| {
        !r.slept.is_empty() || since.elapsed() > Duration::from_secs(8)
    })
    .await?;
    ensure!(r.slept == [child], "{:?} {:?}", r.slept, r.other);
    r.host.stop().await
}

/// The caller reads that its call only waits, for whom and since when.
#[tokio::test]
#[ignore = "staged service"]
async fn a_call_without_a_place_says_so() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    })
    .await?;
    let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
    let get = json!({"call":a["value"]["call"]});
    let mut last = Value::Null;
    for _ in 0..40 {
        last = r.ask("n-a", "read", "calls.get", get.clone()).await?;
        if last["value"]["reason"].is_string() {
            break;
        }
        r.pump(50).await?;
    }
    ensure!(
        last["value"]["state"] == "open"
            && last["value"]["reason"] == "Waiting for a free start place. Occupied by n-a",
        "{last}"
    );
    r.host.stop().await
}

/// As in the old system: after ten minutes without a start the call fails, its
/// caller is told, and nothing of it runs later.
#[tokio::test]
#[ignore = "staged service"]
async fn a_call_that_cannot_start_fails_after_ten_minutes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    })
    .await?;
    let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
    let child = a["value"]["child"].as_str().context("child")?.to_owned();
    let call = a["value"]["call"].as_str().context("call")?.to_owned();
    r.pump(2500).await?;
    ensure!(r.texts(&child).is_empty() && r.texts("n-a") == ["keep"]);
    let ledger = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
    ledger.busy_timeout(Duration::from_secs(5))?;
    ledger.execute(
        "UPDATE agent_calls SET created_ms=created_ms-600000 WHERE call=?",
        [&call],
    )?;
    drop(ledger);
    let mut row = Value::Null;
    for _ in 0..200 {
        row = r.hist(&child).await?["summary"]["call"].clone();
        if row["state"] != "open" {
            break;
        }
        r.pump(50).await?;
    }
    ensure!(row["state"] == "failed", "{row}");
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.texts("n-a").len() == 2)
        .await?;
    let told = &r.texts("n-a")[1];
    ensure!(
        told.contains(&call) && told.contains("could not start within 10 minutes"),
        "{told}"
    );
    r.finish("n-a", "EndTurn").await?;
    r.pump(3000).await?;
    ensure!(
        r.texts(&child).is_empty() && !r.launched().contains(&child.as_str()),
        "a failed call ran"
    );
    r.host.stop().await
}

/// Its caller can take back a call that only waits. Before, this was refused
/// with "not running", so nothing but the start could end it.
#[tokio::test]
#[ignore = "staged service"]
async fn a_call_without_a_place_can_be_stopped() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    })
    .await?;
    let a = r.ask("n-a", "one", "calls.start", job("look")).await?;
    let child = a["value"]["child"].as_str().context("child")?.to_owned();
    let get = json!({"call":a["value"]["call"]});
    r.pump(2000).await?;
    let stopped = r.ask("n-a", "stop", "calls.cancel", get.clone()).await?;
    ensure!(stopped["state"] == "ok", "{stopped}");
    let again = r.ask("n-a", "stop", "calls.cancel", get.clone()).await?;
    ensure!(again["state"] == "ok", "{again}");
    let mut last = Value::Null;
    for _ in 0..40 {
        last = r.ask("n-a", "read", "calls.get", get.clone()).await?;
        if last["value"]["state"] != "open" {
            break;
        }
        r.pump(50).await?;
    }
    ensure!(last["value"]["state"] == "stopped", "{last}");
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.texts("n-a").len() == 2)
        .await?;
    r.finish("n-a", "EndTurn").await?;
    r.pump(3000).await?;
    ensure!(
        r.texts(&child).is_empty() && !r.launched().contains(&child.as_str()),
        "a stopped call ran: {:?} {:?}",
        r.launched(),
        r.prompts
    );
    // It asks nobody for a place, and a person can still go on with it.
    ensure!(r.slept.is_empty(), "{:?}", r.slept);
    r.say(&child, "more").await?;
    r.until("the child did not start", |r| r.texts(&child) == ["more"])
        .await?;
    r.host.stop().await
}
