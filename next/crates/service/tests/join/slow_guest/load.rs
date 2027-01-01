//! What a person waits for a send, an approval and a stop while long work runs.
//! SLOW_WITH names that work, or "all" or "none". Not a gate test.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

type Took = Vec<(&'static str, f64)>;

fn person() -> String {
    format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n")
}
async fn api(host: &Process, path: &str, body: Option<Value>) -> Result<Value> {
    let body = body.map(|b| b.to_string());
    let (code, text) = host.request(path, body.as_deref(), &person()).await?;
    ensure!(code == 200, "{path} {code} {text}");
    Ok(serde_json::from_str(&text)?)
}
async fn summary(host: &Process, s: &str) -> Result<Value> {
    api(
        host,
        service::PATH,
        Some(json!({"tag":"history","session":s})),
    )
    .await
}
async fn timed(host: &Process, took: &mut Took, name: &'static str, ask: &Value) -> Result<()> {
    let begun = Instant::now();
    super::ask(host, ask).await?;
    took.push((name, begun.elapsed().as_secs_f64() * 1000.0));
    Ok(())
}
/// Look again until the page has what `of` finds.
async fn until<T>(host: &Process, s: &str, of: impl Fn(&Value) -> Option<T>) -> Result<T> {
    let end = Instant::now() + Duration::from_secs(120);
    loop {
        if let Ok(page) = summary(host, s).await
            && let Some(found) = of(&page)
        {
            return Ok(found);
        }
        ensure!(
            Instant::now() < end,
            "the session does not go on: {:?}",
            summary(host, s).await
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
fn idle(page: &Value) -> Option<()> {
    (page["summary"]["activity"] == "idle").then_some(())
}
fn approval(page: &Value) -> Option<Value> {
    page["items"]
        .as_array()?
        .iter()
        .map(|i| i["state"]["approval"].clone())
        .find(Value::is_object)
}

async fn commands(host: &Process, s: &str, rounds: usize) -> Result<Took> {
    let mut took = vec![];
    for n in 0..rounds {
        let name = |what: &str| format!("{what}-{}-{n}", millis());
        until(host, s, idle).await?;
        let prompt =
            json!({"tag":"prompt","session":s,"operation":name("m"),"text":"may I run it"});
        timed(host, &mut took, "send", &prompt).await?;
        let ask = until(host, s, approval).await?;
        let approve = json!({"tag":"approve","session":s,"operation":name("a"),"request":ask["request"],
            "epoch":ask["epoch"],"sequence":ask["sequence"],"option":"allow"});
        timed(host, &mut took, "approve", &approve).await?;
        until(host, s, idle).await?;
        let id = name("l");
        let prompt = json!({"tag":"prompt","session":s,"operation":id,"text":"talk long"});
        timed(host, &mut took, "send", &prompt).await?;
        // Until the worker said that it began.
        let begun = Instant::now();
        until(host, s, |p| {
            p["items"]
                .as_array()?
                .iter()
                .any(|i| i["prompt"] == id && i["state"]["tag"] == "running")
                .then_some(())
        })
        .await?;
        took.push(("begin", begun.elapsed().as_secs_f64() * 1000.0));
        let stop = json!({"tag":"stop","session":s,"operation":name("s"),"prompt":id});
        timed(host, &mut took, "stop", &stop).await?;
        // A prompt that comes while it still ends is a supplement to it.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(took)
}

/// One kind of long work after the other until the person is done.
async fn work(host: &Process, kind: &str, lane: u64, count: &AtomicU64) -> Result<()> {
    let big = |n: u64| format!("n-t{:07}", (n * 5 + 4) % 60);
    let mut n = lane;
    loop {
        n += 1;
        let asked = match kind {
            "list" => {
                let _ = api(host, service::PATH, Some(json!({"tag":"list"}))).await;
                summary(host, &big(n)).await.map(drop)
            }
            "read" => {
                let ask = json!({"session":big(n)});
                api(host, "/v1/transcript", Some(ask)).await.map(drop)
            }
            "search" => {
                let ask = json!({"session":big(n),"text":"not to be found"});
                let path = "/v1/transcript/search";
                api(host, path, Some(ask)).await.map(drop)
            }
            "usage" => api(host, "/v1/settings/usage", None).await.map(drop),
            "backup" => {
                let id = host.child.id().unwrap().to_string();
                ensure!(
                    Command::new("kill")
                        .args(["-USR1", &id])
                        .status()?
                        .success()
                );
                tokio::time::sleep(Duration::from_millis(1500)).await;
                Ok(())
            }
            // Only these are neither big nor used by the other work.
            "erase" if n > 19 => std::future::pending().await,
            "erase" => {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let s = format!("n-t{:07}", 60 + n);
                let trash = json!({"tag":"trash","session":s,"operation":format!("bin-{n}")});
                let done = super::ask(host, &trash).await;
                let ask = json!({"tag":"history","session":s});
                let row = super::api_reading(host, &ask, "trash_kept").await?;
                let row = &row["summary"];
                let erase = json!({"tag":"erase","operation":format!("erase-{n}"),"sessions":[
                    {"session":s,"version":row["trash_version"],"content":row["trash_content"]}]});
                let gone = api(host, "/v1/trash", Some(erase)).await;
                match (done, gone) {
                    (Ok(_), Ok(v)) if v["gone"][0]["session"] == json!(s) => Ok(()),
                    (done, gone) => Err(anyhow::anyhow!("{done:?} {gone:?}")),
                }
            }
            other => anyhow::bail!("unknown work {other}"),
        };
        match asked {
            Ok(()) => count.fetch_add(1, Relaxed),
            Err(e) => {
                let text = e.to_string();
                println!("WORK {kind} {}", text.chars().take(600).collect::<String>());
                tokio::time::sleep(Duration::from_millis(200)).await;
                0
            }
        };
    }
}

/// As a release tool looks at the ledger from outside, for a second at most.
fn outside(ledger: PathBuf, stop: Arc<AtomicBool>, count: Arc<AtomicU64>) {
    std::thread::spawn(move || {
        while !stop.load(Relaxed) {
            let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
            let read = || -> rusqlite::Result<()> {
                let db = rusqlite::Connection::open_with_flags(&ledger, flags)?;
                let until = Instant::now() + Duration::from_secs(1);
                let mut rows = db.prepare("SELECT * FROM transcript_events")?;
                let mut rows = rows.query([])?;
                while Instant::now() < until && rows.next()?.is_some() {}
                Ok(())
            };
            if read().is_ok() {
                count.fetch_add(1, Relaxed);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "slow line stand"]
async fn load() -> Result<()> {
    let Ok(root) = root() else { return Ok(()) };
    let Ok(with) = std::env::var("SLOW_WITH") else {
        return Ok(());
    };
    let rounds: usize = std::env::var("SLOW_ROUNDS").map_or(Ok(20), |n| n.parse())?;
    sign_in(&root)?;
    let machine: Value = serde_json::from_slice(&fs::read(root.join("machine"))?)?;
    let key = PathBuf::from(machine["key"].as_str().unwrap());
    let enc = machine["encryption"].as_str().unwrap().to_owned();
    let host = Process::start_with(&root.join("settings.json"), &binary()).await?;
    let mut peer = Peer::default();
    let mut ws = peer.dial(&host, &key, &enc).await?;
    let all = [
        "list", "read", "search", "usage", "backup", "erase", "outside",
    ];
    let kinds: Vec<_> = match with.as_str() {
        "none" => vec![],
        "all" => all.to_vec(),
        one => vec![all.into_iter().find(|k| *k == one).context("SLOW_WITH")?],
    };
    let counts: Vec<_> = kinds.iter().map(|_| Arc::new(AtomicU64::new(0))).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let long = async {
        let mut all = vec![];
        for (kind, count) in kinds.iter().zip(&counts) {
            if *kind == "outside" {
                outside(host.ledger.clone(), stop.clone(), count.clone());
                continue;
            }
            let lanes = if matches!(*kind, "backup" | "erase" | "usage") {
                1
            } else {
                3
            };
            all.extend((0..lanes).map(|lane| work(&host, kind, lane * 7, count)));
        }
        futures_util::future::try_join_all(all).await?;
        std::future::pending::<Result<()>>().await
    };
    // One page of a session shows some five rounds.
    let person = async {
        let mut took = vec![];
        for _ in 0..rounds.div_ceil(5) {
            let s = format!("n-m{}", millis());
            let create = json!({"tag":"create","session":s,"operation":format!("c-{s}"),"provider":"codex","first":"begin"});
            super::ask(&host, &create).await?;
            until(&host, &s, idle).await?;
            took.extend(commands(&host, &s, 5).await?);
        }
        anyhow::Ok(took)
    };
    let took = tokio::select! {
        took = person => took?,
        ended = long => { ended?; anyhow::bail!("the work ended") }
        ended = peer.run(&mut ws, Duration::from_secs(3000), |_| false) => {
            anyhow::bail!("the Machine left: {ended:?}")
        }
    };
    stop.store(true, Relaxed);
    let (_, health) = host.request("/healthz", None, "").await?;
    let did: Vec<_> = kinds
        .iter()
        .zip(&counts)
        .map(|(k, n)| format!("{k} {}", n.load(Relaxed)))
        .collect();
    println!(
        "LOAD {}",
        json!({"with":with,"did":did,"took":took,"health":health})
    );
    host.stop().await
}
