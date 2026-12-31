// Eight places on one account, and the way back to four with all of them taken.
use super::*;

fn places(v: &mut Value, n: u64) {
    let limits = &mut v["account"]["policy"]["limits"];
    limits["sessions_at_once"] = json!(n);
    limits["turns_at_once"] = json!(n);
    limits["starts_per_hour"] = json!(30);
}

/// Eight workers in a turn at the same time, then n-5 and later n-2 end theirs.
async fn eight(root: &Path) -> Result<Rig> {
    let mut r = Rig::new(root, tasks(), |v| places(v, 8)).await?;
    for n in 1..=8 {
        let s = format!("n-{n}");
        r.person(create(&s)).await?;
        r.until("a place stayed empty", |r| r.texts(&s) == ["keep"])
            .await?;
    }
    ensure!(r.slept.is_empty(), "{:?}", r.slept);
    for s in ["n-5", "n-2"] {
        r.finish(s, "EndTurn").await?;
        r.idle(s).await?;
    }
    Ok(r)
}

impl Rig {
    async fn idle(&mut self, s: &str) -> Result<()> {
        for _ in 0..200 {
            if self.hist(s).await?["summary"]["activity"] == "idle" {
                return Ok(());
            }
            self.pump(25).await?;
        }
        anyhow::bail!("{s} did not come to rest")
    }
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_ninth_session_takes_the_longest_idle_place_and_never_a_working_one() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = eight(root.path()).await?;
    for (new, gives) in [("n-9", vec!["n-5"]), ("n-a", vec!["n-5", "n-2"])] {
        r.person(create(new)).await?;
        r.until("the new session did not start", |r| {
            r.texts(new) == ["keep"]
        })
        .await?;
        ensure!(r.slept == gives, "{:?}", r.slept);
    }
    // All eight work now. The next one waits until one of them is done.
    r.person(create("n-b")).await?;
    r.pump(3000).await?;
    ensure!(
        r.slept.len() == 2 && r.texts("n-b").is_empty(),
        "{:?}",
        r.slept
    );
    r.finish("n-7", "EndTurn").await?;
    r.until("the waiting session did not start", |r| {
        r.texts("n-b") == ["keep"]
    })
    .await?;
    ensure!(r.slept == ["n-5", "n-2", "n-7"], "{:?}", r.slept);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn going_back_to_four_places_keeps_all_work_and_messages() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = eight(root.path()).await?;
    r.person(json!({"tag":"prompt","session":"n-1","operation":"before","text":"before"}))
        .await?;
    r.host.child.kill().await?;
    let mut v: Value = serde_json::from_slice(&fs::read(&r.cfg)?)?;
    places(&mut v, 4);
    fs::write(&r.cfg, v.to_string())?;
    r.host = Process::start(&r.cfg).await?;
    let alive = (1..=8)
        .map(|n| r.worker(&format!("n-{n}")))
        .collect::<Result<Vec<_>>>()?;
    r.ws = workers::inventory_of(&r.host, &r.line.0, &r.line.1, alive).await?;

    // Six of eight still work: more than four turns and more than four places.
    r.person(json!({"tag":"prompt","session":"n-2","operation":"after","text":"after"}))
        .await?;
    r.person(create("n-9")).await?;
    r.pump(3000).await?;
    ensure!(
        r.prompts.len() == 8 && r.slept.iter().all(|s| s == "n-5"),
        "slept {:?}, told {:?}",
        r.slept,
        r.prompts
    );
    let mut working = vec!["n-1", "n-3", "n-4", "n-6", "n-7", "n-8"];
    while let Some(s) = working.pop() {
        r.finish(s, "EndTurn").await?;
        r.pump(700).await?;
        ensure!(
            working.iter().all(|w| !r.slept.iter().any(|s| s == w)),
            "{working:?} worked, slept {:?}",
            r.slept
        );
    }
    r.until("a message was lost", |r| {
        r.texts("n-1").len() == 2 && r.texts("n-2").len() == 2 && r.texts("n-9").len() == 1
    })
    .await?;
    r.pump(1500).await?;
    ensure!(
        r.texts("n-1") == ["keep", "before"]
            && r.texts("n-2") == ["keep", "after"]
            && r.texts("n-9") == ["keep"]
            && r.prompts.len() == 11,
        "{:?}",
        r.prompts
    );
    // Nobody was started a second time, and four places are in use at most.
    ensure!(r.launched().len() == 9, "{:?}", r.launched());
    ensure!(r.slept.len() == 5, "{:?}", r.slept);
    for n in 1..=8 {
        let h = r.hist(&format!("n-{n}")).await?;
        ensure!(h["summary"]["activity"] != "failed", "{}", h["summary"]);
    }
    r.host.stop().await
}
