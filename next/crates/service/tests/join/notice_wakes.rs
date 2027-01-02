// A caller that gave its place away still hears of the end of its call.
use super::*;

/// Its worker gives the place to the child as soon as its turn is over.
async fn asleep(root: &Path, tweak: impl Fn(&mut Value)) -> Result<(Rig, String)> {
    let mut r = ready(root, |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
        tweak(v);
    })
    .await?;
    let child = r.child("one", "child work").await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the child did not start", |r| !r.texts(&child).is_empty())
        .await?;
    ensure!(r.slept == ["n-a"], "{:?}", r.slept);
    Ok((r, child))
}

impl Rig {
    async fn child(&mut self, op: &str, text: &str) -> Result<String> {
        let a = self.ask("n-a", op, "calls.start", job(text)).await?;
        ensure!(a["state"] == "ok", "{a}");
        Ok(a["value"]["child"].as_str().context("no child")?.to_owned())
    }
    pub(super) async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) -> Result<()> {
        for () in asking() {
            if done(self) {
                return Ok(());
            }
            self.pump(50).await?;
        }
        let list = api(&self.host, &json!({"tag":"list"})).await;
        anyhow::bail!(
            "{what}: started {:?}, slept {:?}, told {:?}, {list:?}",
            self.launched(),
            self.slept,
            self.prompts
        )
    }
    fn notices(&self) -> usize {
        self.texts("n-a")
            .iter()
            .filter(|t| t.starts_with("Call "))
            .count()
    }
    // The Machine counts the refusal before sending its ACK. If the person
    // presses now, that result can enter the inbox between the empty read
    // and lane entry. Wait for the host to record it before the one press.
    async fn refused_wake(&mut self) -> Result<()> {
        self.until("no notice attempt", |r| r.refused.len() == 1)
            .await?;
        for () in asking() {
            if self.hist("n-a").await?["summary"]["start"]["tag"] == "refused" {
                return Ok(());
            }
            self.pump(20).await?;
        }
        anyhow::bail!("notice wake refusal did not reach history")
    }
    /// Like the page: a busy session is asked again with the same operation.
    pub(super) async fn say(&mut self, s: &str, op: &str) -> Result<()> {
        let prompt = json!({"tag":"prompt","session":s,"operation":op,"text":op});
        for () in asking() {
            match api_once(&self.host, &prompt).await {
                Err(e) if later(&e) => self.pump(50).await?,
                reply => return reply.map(drop),
            }
        }
        anyhow::bail!("{s} stayed busy for {op}")
    }
    async fn person_first(&mut self) -> Result<()> {
        self.until("no first turn", |r| r.texts("n-a").len() >= 2)
            .await?;
        ensure!(
            self.texts("n-a")[1] == "person" && self.notices() == 0,
            "the notice went before the person: {:?}",
            self.prompts
        );
        self.finish("n-a", "EndTurn").await
    }

    /// The call has ended, its child works on for the person.
    async fn busy_child(&mut self, child: &str) -> Result<()> {
        self.say(child, "stay").await?;
        self.finish(child, "EndTurn").await?;
        self.until("the child did not go on", |r| r.texts(child).len() == 2)
            .await
    }
    /// Nobody was started or put to sleep for a notice.
    async fn still(&mut self, child: &str) -> Result<()> {
        let started = ["n-a", child];
        self.pump(2500).await?;
        ensure!(
            self.launched() == started && self.slept == ["n-a"] && self.notices() == 0,
            "started {:?}, slept {:?}, told {:?}",
            self.launched(),
            self.slept,
            self.prompts
        );
        Ok(())
    }
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_sleeping_caller_and_its_children_take_turns_once_each() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut r, one) = asleep(root.path(), |_| {}).await?;
    r.finish(&one, "EndTurn").await?;
    r.until("the caller was not told", |r| r.notices() == 1)
        .await?;
    // The caller goes on with another call from the turn of the notice.
    let two = r.child("two", "more work").await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the second child did not start", |r| {
        !r.texts(&two).is_empty()
    })
    .await?;
    r.finish(&two, "EndTurn").await?;
    r.until("the caller was not told again", |r| r.notices() == 2)
        .await?;
    r.finish("n-a", "EndTurn").await?;
    // With nothing left to say nobody takes a place from anybody.
    r.pump(3000).await?;
    ensure!(
        r.launched() == ["n-a", &one, "n-a", &two, "n-a"]
            && r.slept == ["n-a", &one, "n-a", &two]
            && r.notices() == 2,
        "started {:?}, slept {:?}, told {:?}",
        r.launched(),
        r.slept,
        r.prompts
    );
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_notice_waits_for_who_is_at_work_also_across_a_restart() -> Result<()> {
    for kill in [false, true] {
        let root = tempfile::tempdir()?;
        let (mut r, child) = asleep(root.path(), |_| {}).await?;
        r.busy_child(&child).await?;
        r.still(&child).await?;
        if kill {
            r.host.child.kill().await?;
            r.host = Process::start(&r.cfg).await?;
            let alive = r.worker(&child)?;
            r.ws = workers::inventory(&r.host, &r.line.0, &r.line.1, alive).await?;
            r.still(&child).await?;
        }
        r.finish(&child, "EndTurn").await?;
        r.until("the caller was not told", |r| r.notices() == 1)
            .await?;
        r.pump(1500).await?;
        ensure!(r.notices() == 1 && r.launched() == ["n-a", &child, "n-a"]);
        r.host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_message_that_waits_with_the_caller_goes_before_the_notice() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut r, child) = asleep(root.path(), |_| {}).await?;
    r.busy_child(&child).await?;
    r.say("n-a", "first").await?;
    r.finish(&child, "EndTurn").await?;
    r.until("the message did not arrive", |r| r.texts("n-a").len() == 2)
        .await?;
    ensure!(r.texts("n-a")[1] == "first" && r.notices() == 0);
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.notices() == 1)
        .await?;
    ensure!(r.launched() == ["n-a", &child, "n-a"]);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_held_caller_takes_no_place_for_its_notice() -> Result<()> {
    let pause =
        |on: bool| json!({"tag":"pause","session":"n-a","operation":format!("p-{on}"),"paused":on});
    let trash = |tag: &str| json!({"tag":tag,"session":"n-a","operation":tag});
    for (hold, release) in [
        (pause(true), pause(false)),
        (trash("trash"), trash("restore_shown")),
    ] {
        let root = tempfile::tempdir()?;
        let (mut r, child) = asleep(root.path(), |v| {
            for offer in ["queue_control", "trash"] {
                v[offer] = json!(true);
            }
        })
        .await?;
        r.busy_child(&child).await?;
        r.person(hold).await?;
        r.finish(&child, "EndTurn").await?;
        r.still(&child).await?;
        r.person(release).await?;
        r.until("the caller was not told", |r| r.notices() == 1)
            .await?;
        r.host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_notice_takes_no_place_it_may_not_start_in() -> Result<()> {
    let root = tempfile::tempdir()?;
    // The caller and its child used two starts, and five are kept for people.
    let (mut r, child) = asleep(root.path(), |v| {
        v["account"]["policy"]["limits"]["starts_per_hour"] = json!(7);
    })
    .await?;
    r.busy_child(&child).await?;
    r.finish(&child, "EndTurn").await?;
    r.still(&child).await?;
    let list = json!({"tag":"list"});
    let why = |list: &Value| {
        let rows = list["sessions"].as_array().cloned().unwrap_or_default();
        let row = rows
            .into_iter()
            .find(|row| row["session"] == child.as_str());
        row.map(|row| row["call"]["notice_reason"].clone())
    };
    let shown = api_reading(&r.host, &list, "calls,call_notes").await?;
    let text = "It waits for room in the hourly starts, of which the last 5 are kept for people.";
    ensure!(why(&shown) == Some(json!(text)), "{shown}");
    // A page from before is not told what it cannot read.
    let older = api_reading(&r.host, &list, "calls").await?;
    ensure!(why(&older) == Some(Value::Null), "{older}");
    // A person starts the caller at once. The notice follows without a start.
    r.say("n-a", "go-on").await?;
    r.until("the person waited", |r| r.texts("n-a").len() == 2)
        .await?;
    ensure!(r.texts("n-a")[1] == "go-on");
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.notices() == 1)
        .await?;
    ensure!(r.launched() == ["n-a", &child, "n-a"]);
    r.host.stop().await
}

async fn two_idle(root: &Path, places: u64) -> Result<Rig> {
    let mut r = Rig::new(root, tasks(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(places);
    })
    .await?;
    for s in ["n-b", "n-a"] {
        r.person(create(s)).await?;
        r.until("no first turn", |r| r.texts(s).len() == 1).await?;
        r.finish(s, "EndTurn").await?;
        r.pump(300).await?;
    }
    Ok(r)
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_child_takes_the_place_of_the_longest_idle() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = two_idle(root.path(), 2).await?;
    let child = r.child("one", "child work").await?;
    r.until("the child did not start", |r| !r.texts(&child).is_empty())
        .await?;
    // The caller comes first by name, but it was at work a moment ago.
    ensure!(r.slept == ["n-b"], "{:?}", r.slept);
    r.finish(&child, "EndTurn").await?;
    r.until("the caller was not told", |r| r.notices() == 1)
        .await?;
    // The child ends with its call, maybe before its caller is told.
    ensure!(
        r.slept[0] == "n-b"
            && r.slept[1..].iter().all(|s| *s == child)
            && r.launched() == ["n-b", "n-a", &child],
        "{:?} {:?}",
        r.slept,
        r.launched()
    );
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_caller_that_waits_for_its_child_sleeps_last() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = two_idle(root.path(), 3).await?;
    let child = r.child("one", "child work").await?;
    r.until("the child did not start", |r| !r.texts(&child).is_empty())
        .await?;
    r.say("n-b", "again").await?;
    r.until("no second turn", |r| r.texts("n-b").len() == 2)
        .await?;
    r.finish("n-b", "EndTurn").await?;
    // A session still at work cannot give its place, and the caller would.
    r.idle("n-b").await?;
    r.person(create("n-c")).await?;
    r.until("the new session did not start", |r| {
        !r.texts("n-c").is_empty()
    })
    .await?;
    ensure!(r.slept == ["n-b"], "{:?}", r.slept);
    r.host.stop().await
}

/// The Machine says that this prompt was handed to nobody.
const NOT_SENT: &str = "unhanded: Machine is busy; retry shortly";

/// The caller is awake and idle when its child ends.
async fn awake(root: &Path) -> Result<(Rig, String)> {
    let mut r = ready(root, |v| {
        for offer in ["queue_control", "trash"] {
            v[offer] = json!(true);
        }
        v["account"]["policy"]["alone"]["unasked_in_row"] = json!(10);
    })
    .await?;
    let child = r.child("one", "child work").await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the child did not start", |r| !r.texts(&child).is_empty())
        .await?;
    Ok((r, child))
}

impl Rig {
    // The fake Machine has answered, but only a committed refusal survives a crash.
    async fn stored_refusals(&mut self, root: &Path, child: &str, expected: usize) -> Result<()> {
        let db = rusqlite::Connection::open_with_flags(
            root.join("ledger/ledger.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        for _ in 0..200 {
            let count: usize = db.query_row(
                "SELECT count(*) FROM agent_calls c
                 JOIN service_retired r ON r.session=c.caller AND r.item='command:notice:'||c.call
                 JOIN agent_call_wait w ON w.attempt=r.effect
                 WHERE c.child=? AND c.notice='owed'",
                [child],
                |row| row.get(0),
            )?;
            if count == expected {
                return Ok(());
            }
            self.pump(50).await?;
        }
        anyhow::bail!("notice refusal {expected} was not stored for {child}")
    }

    fn gaps(&self) -> Vec<u64> {
        let at = self.refused.iter().map(|(at, _)| *at);
        let pairs = at.clone().zip(at.skip(1));
        pairs.map(|(a, b)| (b - a).as_secs()).collect()
    }
    async fn reason(&self, child: &str) -> Result<Value> {
        Ok(self.call_of(child).await?["notice_reason"].clone())
    }
    async fn call_of(&self, child: &str) -> Result<Value> {
        let ask = json!({"tag":"list"});
        let list = api_reading(&self.host, &ask, "calls,call_notes").await?;
        let rows = list["sessions"].as_array().context("no list")?;
        let row = rows.iter().find(|row| row["session"] == child);
        Ok(row.context("no child")?["call"].clone())
    }
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_notice_that_surely_was_not_sent_is_sent_again() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut r, child) = awake(root.path()).await?;
    r.refuse = vec![NOT_SENT; 3];
    r.finish(&child, "EndTurn").await?;
    r.until("no first try", |r| r.refused.len() == 1).await?;
    r.stored_refusals(root.path(), &child, 1).await?;
    let why = json!("It could not be sent and is tried again by itself.");
    // The dispatcher publishes its explanation on a later pass.
    let mut shown = r.reason(&child).await?;
    for () in asking() {
        if shown == why {
            break;
        }
        r.pump(100).await?;
        shown = r.reason(&child).await?;
    }
    ensure!(shown == why, "expected {why}, got {shown}");
    // Nobody waits for the next try, and no person has to release the caller.
    r.say("n-a", "person").await?;
    r.until("the person waited", |r| r.texts("n-a").len() == 2)
        .await?;
    ensure!(r.refused.len() == 1);
    r.finish("n-a", "EndTurn").await?;
    r.until("no second try", |r| r.refused.len() == 2).await?;
    r.stored_refusals(root.path(), &child, 2).await?;
    // The pause outlives the service.
    r.host.child.kill().await?;
    r.host = Process::start(&r.cfg).await?;
    let alive = r.worker("n-a")?;
    r.ws = workers::inventory(&r.host, &r.line.0, &r.line.1, alive).await?;
    r.pump(5000).await?;
    r.until("no third try", |r| r.refused.len() == 3).await?;
    let gaps = r.gaps();
    ensure!(gaps[0] >= 4 && gaps[1] >= 9, "{gaps:?}");
    for _ in 0..3 {
        r.pump(8000).await?;
    }
    ensure!(r.notices() == 1, "{:?}", r.prompts);
    r.finish("n-a", "EndTurn").await?;
    r.pump(1500).await?;
    let history = r.hist("n-a").await?;
    let items = history["items"].as_array().context("no items")?;
    let notices = items.iter().filter(|item| {
        let id = item["prompt"].as_str().unwrap_or_default();
        id.starts_with("notice")
    });
    ensure!(notices.count() == 1 && r.notices() == 1, "{history}");
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_notice_with_an_uncertain_end_is_not_sent_again() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut r, child) = awake(root.path()).await?;
    r.refuse = vec!["provider package missing"];
    r.finish(&child, "EndTurn").await?;
    r.until("no first try", |r| r.refused.len() == 1).await?;
    r.pump(9000).await?;
    ensure!(r.refused.len() == 1 && r.notices() == 0);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_held_caller_is_not_tried_again() -> Result<()> {
    let trash = |tag: &str| json!({"tag":tag,"session":"n-a","operation":tag});
    let pause =
        |on: bool| json!({"tag":"pause","session":"n-a","operation":format!("p-{on}"),"paused":on});
    for (hold, release) in [
        (pause(true), Some(pause(false))),
        (trash("trash"), Some(trash("restore_shown"))),
        // Its worker is gone. Only a person starts it again.
        (Value::Null, None),
    ] {
        let root = tempfile::tempdir()?;
        let (mut r, child) = awake(root.path()).await?;
        r.refuse = vec![NOT_SENT];
        r.finish(&child, "EndTurn").await?;
        r.until("no first try", |r| r.refused.len() == 1).await?;
        r.pump(500).await?;
        if hold.is_null() {
            r.ev("n-a", json!({"event":"status","state":"exited"}))
                .await?;
            let mut gone = r.worker("n-a")?;
            gone["state"] = json!("exited");
            send(&mut r.ws, json!({"type":"snapshot","worker":gone})).await?;
        } else {
            r.person(hold).await?;
        }
        r.pump(7500).await?;
        ensure!(
            r.notices() == 0 && r.launched() == ["n-a", &child],
            "{:?} {:?} {}",
            release,
            r.launched(),
            r.notices()
        );
        // It is not even queued for a caller that may not have it.
        let call = r.call_of(&child).await?;
        ensure!(call["notice"] == "owed", "{call}");
        if let Some(release) = release {
            r.person(release).await?;
            r.until("not sent again", |r| r.notices() == 1).await?;
        }
        r.host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_start_that_surely_did_not_happen_is_tried_again() -> Result<()> {
    for person in [false, true] {
        let root = tempfile::tempdir()?;
        let (mut r, child) = asleep(root.path(), |_| {}).await?;
        r.refuse_start = 2;
        r.finish(&child, "EndTurn").await?;
        r.until("no first try", |r| r.refused.len() == 1).await?;
        r.pump(1500).await?;
        let why = json!("It could not be sent and is tried again by itself.");
        let shown = r.reason(&child).await?;
        ensure!(shown == why, "{shown} {}", r.hist("n-a").await?);
        ensure!(r.refused.len() == 1, "{:?}", r.gaps());
        if person {
            // Then the start is his, and nobody waits for the pause. It is
            // 10 s after the second try, long enough to tell them apart.
            r.until("no second try", |r| r.refused.len() == 2).await?;
            r.pump(1500).await?;
            r.refuse_start = 0;
            r.say("n-a", "person").await?;
            r.until("the person waited", |r| r.launched().len() == 3)
                .await?;
            ensure!(r.refused[1].0.elapsed() < Duration::from_secs(10));
            r.person_first().await?;
        } else {
            r.until("no second try", |r| r.refused.len() == 2).await?;
            ensure!(r.gaps()[0] >= 4, "{:?}", r.gaps());
            r.pump(8000).await?;
        }
        r.until("the caller was not told", |r| r.notices() == 1)
            .await?;
        r.finish("n-a", "EndTurn").await?;
        r.pump(1500).await?;
        ensure!(r.notices() == 1 && r.launched() == ["n-a", &child, "n-a"]);
        ensure!(r.texts("n-a").len() == 2 + usize::from(person));
        r.host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_start_tried_again_leaves_the_last_five_for_people() -> Result<()> {
    let root = tempfile::tempdir()?;
    // The caller, its child and the first try use the three for everyone.
    let (mut r, child) = asleep(root.path(), |v| {
        v["account"]["policy"]["limits"]["starts_per_hour"] = json!(8);
    })
    .await?;
    r.refuse_start = 9;
    r.finish(&child, "EndTurn").await?;
    r.until("no first try", |r| r.refused.len() == 1).await?;
    r.pump(8000).await?;
    ensure!(r.refused.len() == 1, "{:?}", r.gaps());
    let shown = r.reason(&child).await?;
    ensure!(
        shown
            .as_str()
            .is_some_and(|t| t.contains("last 5 are kept")),
        "{shown}"
    );
    r.refuse_start = 0;
    r.say("n-a", "person").await?;
    r.person_first().await?;
    r.until("the caller was not told", |r| r.notices() == 1)
        .await?;
    // Leave the notice turn running. It cannot delay the person or
    // require a further start, however long it runs.
    r.pump(1500).await?;
    ensure!(r.texts("n-a").len() == 3 && r.notices() == 1);
    ensure!(r.launched() == ["n-a", &child, "n-a"]);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_held_caller_is_not_started_again() -> Result<()> {
    let trash = |tag: &str| json!({"tag":tag,"session":"n-a","operation":tag});
    let pause =
        |on: bool| json!({"tag":"pause","session":"n-a","operation":format!("p-{on}"),"paused":on});
    for (hold, release) in [
        (pause(true), pause(false)),
        (trash("trash"), trash("restore_shown")),
    ] {
        let root = tempfile::tempdir()?;
        let (mut r, child) = asleep(root.path(), |v| {
            for offer in ["queue_control", "trash"] {
                v[offer] = json!(true);
            }
        })
        .await?;
        r.refuse_start = 1;
        r.finish(&child, "EndTurn").await?;
        r.until("no first try", |r| r.refused.len() == 1).await?;
        r.pump(500).await?;
        r.person(hold).await?;
        r.pump(7500).await?;
        ensure!(
            r.notices() == 0 && r.launched() == ["n-a", &child],
            "{release} {:?} {}",
            r.launched(),
            r.notices()
        );
        r.person(release).await?;
        r.until("not started again", |r| r.notices() == 1).await?;
        r.host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_refused_person_wake_does_not_spend_the_rest_of_the_reserve() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut r, child) = asleep(root.path(), |v| {
        v["account"]["policy"]["limits"]["starts_per_hour"] = json!(8);
    })
    .await?;
    r.refuse_start = 20;
    r.finish(&child, "EndTurn").await?;
    r.refused_wake().await?;
    r.say("n-a", "person").await?;
    r.until("no person attempt", |r| r.refused.len() >= 2)
        .await?;
    // Even after the second refusal's ten-second pause, the waiting
    // text is not another instruction to use a reserved start.
    r.pump(12_000).await?;
    ensure!(r.refused.len() == 2, "repeated starts: {:?}", r.gaps());
    ensure!(r.notices() == 0 && r.texts("n-a").len() == 1);
    let why = r.reason(&child).await?;
    ensure!(
        why.as_str().is_some_and(|t| t.contains("last 5 are kept")),
        "{why}"
    );
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_refused_person_wake_retries_with_spacing_when_there_is_room() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut r, child) = asleep(root.path(), |_| {}).await?;
    r.refuse_start = 2;
    r.finish(&child, "EndTurn").await?;
    r.refused_wake().await?;
    r.say("n-a", "person").await?;
    r.until("no person attempt", |r| r.refused.len() == 2)
        .await?;
    r.pump(7000).await?;
    ensure!(
        r.launched() == ["n-a", &child],
        "the queued text bypassed the pause"
    );
    r.person_first().await?;
    r.until("the notice was lost", |r| r.notices() == 1).await?;
    ensure!(r.launched() == ["n-a", &child, "n-a"]);
    ensure!(r.texts("n-a").len() == 3);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn agent_child_cannot_spend_a_persons_last_five_starts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["starts_per_hour"] = json!(6);
    })
    .await?;
    let child = r.child("one", "child work").await?;
    awaited(async {
        loop {
            r.pump(50).await?;
            ensure!(r.launched() == ["n-a"], "child spent a reserved start");
            let page = r.hist(&child).await?;
            if page["summary"]["start"]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("last 5 are kept for people"))
            {
                return Ok(());
            }
        }
    })
    .await
    .context("missing hourly wait")?;
    r.host.stop().await
}

/// The report of work that ended wakes its caller after a long rest in a
/// fresh conversation, as in the previous Matrix.
#[tokio::test]
#[ignore = "staged service"]
async fn a_report_after_a_long_rest_begins_anew() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
        v["cache_renewal"] = json!(true);
    })
    .await?;
    let child = r.child("one", "child work").await?;
    r.ev(
        "n-a",
        json!({"event":"context_usage","used":90_000,"size":200_000,"raw":{},"observed_at_ms":1}),
    )
    .await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the child did not start", |r| !r.texts(&child).is_empty())
        .await?;
    r.host.child.kill().await?;
    rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?.execute_batch(
        "UPDATE service_frames SET changed=changed-9*3600000;
         DELETE FROM service_cache_facts; DELETE FROM service_cache_turns;",
    )?;
    r.host = Process::start(&r.cfg).await?;
    let alive = r.worker(&child)?;
    r.ws = workers::inventory(&r.host, &r.line.0, &r.line.1, alive).await?;
    r.finish(&child, "EndTurn").await?;
    r.until("the caller was not told", |r| r.texts("n-a").len() == 2)
        .await?;
    let start = r.starts.last().context("no start")?;
    ensure!(
        start["session"]["session_id"] == "n-a" && start["session"]["agent_session_id"].is_null(),
        "{start}"
    );
    let told = r.texts("n-a")[1];
    ensure!(
        told.contains("Context renewed") && told.contains("</system-reminder>\n\nCall "),
        "{told}"
    );
    r.pump(1500).await?;
    ensure!(r.texts("n-a").len() == 2 && r.launched() == ["n-a", &child, "n-a"]);
    r.host.stop().await
}

/// What a person adds while the agent reads such a report is their last
/// request. The report itself is not.
#[tokio::test]
#[ignore = "staged service"]
async fn the_digest_quotes_what_was_added_to_a_report() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
        for flag in ["cache_renewal", "steer", "delivery_steer"] {
            v[flag] = json!(true);
        }
    })
    .await?;
    let child = r.child("one", "child work").await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the child did not start", |r| !r.texts(&child).is_empty())
        .await?;
    r.finish(&child, "EndTurn").await?;
    r.until("the caller was not told", |r| r.texts("n-a").len() == 2)
        .await?;
    r.pump(500).await?;
    let db = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
    let report: String = db.query_row(
        "SELECT id FROM service_ops WHERE session='n-a' AND id GLOB 'command:notice:*' AND attempt IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    let prompt = report.strip_prefix("command:").context("no command")?;
    r.person(json!({"tag":"steer","operation":"add","session":"n-a","prompt":prompt,"text":"only the small one"}))
        .await?;
    r.until("no addition", |r| !r.other.is_empty()).await?;
    let steer: Value =
        serde_json::from_str(r.other[0].strip_prefix("steer ").context("no steer")?)?;
    for event in [
        json!({"event":"update","update":{"sessionUpdate":"cowboy_steering_result","cmid":steer["cmid"],"outcome":"injected"}}),
        json!({"event":"context_usage","used":90_000,"size":200_000,"raw":{},"observed_at_ms":1}),
    ] {
        r.ev("n-a", event).await?;
    }
    r.finish("n-a", "EndTurn").await?;
    r.idle("n-a").await?;
    r.host.child.kill().await?;
    db.execute_batch(
        "UPDATE service_frames SET changed=changed-9*3600000;
         DELETE FROM service_cache_facts; DELETE FROM service_cache_turns;",
    )?;
    r.host = Process::start(&r.cfg).await?;
    let alive = r.worker("n-a")?;
    r.ws = workers::inventory(&r.host, &r.line.0, &r.line.1, alive).await?;
    let slept = r.slept.len();
    r.until("the worker did not end", |r| r.slept.len() > slept)
        .await?;
    r.say("n-a", "next").await?;
    r.until("the prompt did not go out", |r| r.texts("n-a").len() == 3)
        .await?;
    let sent = r.texts("n-a")[2];
    ensure!(
        sent.contains("<recent_request>\nonly the small one\n")
            && sent.ends_with("\n\nnext")
            && !sent.contains("_request>\nCall "),
        "{sent}"
    );
    r.host.stop().await
}
