// What a session does with another one as a whole.
use super::*;

fn act(name: &str, session: &str) -> Value {
    json!({"name":format!("sessions.{name}"),"input":{"session_id":session}})
}
fn trash(sessions: &[&str]) -> Value {
    json!({"name":"sessions.trash","input":{"session_ids":sessions}})
}

pub(super) async fn arrange(host: &Process, operation: &str, change: Value) -> Result<()> {
    let body = json!({"operation":operation,"change":change}).to_string();
    let head = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, now) = host.request("/v1/folders", Some(&body), &head).await?;
    ensure!(status == 200, "{operation} {status} {now}");
    Ok(())
}

impl Rig {
    async fn trashed(&mut self, session: &str) -> Result<bool> {
        Ok(self.hist(session).await?["summary"]["trashed_ms"].is_u64())
    }
}

/// Without its setting nothing of this is there.
#[tasks::test]
#[ignore = "staged service"]
async fn acting_on_sessions_is_closed_without_its_setting() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| v["trash"] = json!(true)).await?;
    for name in ["cancel", "hibernate", "wake"] {
        let no = r.apply(name, act(name, TARGET)).await?;
        assert_eq!(no["error"]["code"], "capability_disabled", "{no}");
    }
    let no = r.apply("trash", trash(&[TARGET])).await?;
    assert_eq!(no["error"]["code"], "capability_disabled", "{no}");
    let list = json!({"domain":"sessions"});
    let list = r.ask("n-a", "", "control.list", list).await?;
    let all = list["value"]["operations"].as_array().context("no list")?;
    // Only reads.
    ensure!(
        !all.is_empty() && all.iter().all(|op| op["write"] == false),
        "{list}"
    );
    ensure!(r.other.is_empty() && !r.trashed(TARGET).await?);
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_cancel_ends_the_turn_once_and_the_queue_goes_on() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| v["agent_sessions"] = json!(true)).await?;
    r.pump(500).await?;
    let own = r.apply("own", act("cancel", "n-a")).await?;
    assert_eq!(own["value"]["error"], "would_interrupt_caller", "{own}");
    let more = json!({"name":"sessions.cancel","input":{"session_id":TARGET,"why":"x"}});
    let more = r.apply("more", more).await?;
    assert_eq!(more["value"]["status"], "rejected", "{more}");
    ensure!(r.other.is_empty(), "{:?}", r.other);
    r.apply("later", submit(TARGET, "later", json!({}))).await?;
    let sent = r.apply("cut", act("cancel", TARGET)).await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    assert_eq!(sent["value"]["completion"], "observe domain state");
    r.until("no cancel", |r| r.other.len() == 1).await?;
    ensure!(r.other[0].contains("cancel"), "{:?}", r.other);
    let again = r.apply("again", act("cancel", TARGET)).await?;
    assert_eq!(again["value"]["status"], "accepted", "{again}");
    r.finish(TARGET, "Cancelled").await?;
    r.until("the queue did not go on", |r| r.texts(TARGET).len() == 2)
        .await?;
    r.restart("").await?;
    // The answer was lost. The next turn is not the one it meant.
    assert_eq!(r.apply("cut", act("cancel", TARGET)).await?, sent);
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let idle = r.apply("idle", act("cancel", TARGET)).await?;
    assert_eq!(idle["value"]["status"], "accepted", "{idle}");
    r.pump(500).await?;
    ensure!(r.other.len() == 1, "{:?}", r.other);
    // One of the four found a turn. The others left nothing here.
    let acts = r.acts(TARGET)?;
    ensure!(acts == ["stop"], "{acts:?}");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_session_is_sent_to_sleep_and_woken_without_a_prompt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v["hibernate"] = json!(true);
        v["agent_sessions"] = json!(true);
        v["queue_control"] = json!(true);
    })
    .await?;
    r.pump(500).await?;
    let busy = r.apply("busy", act("hibernate", TARGET)).await?;
    assert_eq!(busy["value"]["http_status"], 409, "{busy}");
    assert_eq!(
        busy["value"]["result"],
        "wait for the current turn to finish before hibernating"
    );
    let own = r.apply("own", act("hibernate", "n-a")).await?;
    assert_eq!(own["value"]["error"], "would_interrupt_caller", "{own}");
    let awake = r.apply("awake", act("wake", TARGET)).await?;
    assert_eq!(awake["value"]["status"], "accepted", "{awake}");
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let sent = r.apply("rest", act("hibernate", TARGET)).await?;
    assert_eq!(sent["value"]["http_status"], 202, "{sent}");
    assert_eq!(sent["value"]["result"], "hibernating");
    r.until("it does not sleep", |r| r.slept == [TARGET])
        .await?;
    r.pump(1000).await?;
    let twice = r.apply("twice", act("hibernate", TARGET)).await?;
    assert_eq!(twice["value"]["result"], "session is already hibernated");
    let wake = r.apply("wake", act("wake", TARGET)).await?;
    assert_eq!(wake["value"]["status"], "accepted", "{wake}");
    r.until("it was not woken", |r| r.starts.len() == 3).await?;
    r.pump(1500).await?;
    r.restart("").await?;
    assert_eq!(r.apply("wake", act("wake", TARGET)).await?, wake);
    assert_eq!(r.apply("rest", act("hibernate", TARGET)).await?, sent);
    r.pump(1000).await?;
    ensure!(r.starts.len() == 3 && r.slept.len() == 1);
    ensure!(r.texts(TARGET) == ["keep"], "{:?}", r.prompts);
    // It takes a message as before.
    r.apply("go", submit(TARGET, "go", json!({}))).await?;
    r.until("the message did not arrive", |r| r.texts(TARGET).len() == 2)
        .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    r.apply("rest2", act("hibernate", TARGET)).await?;
    r.until("it does not sleep", |r| r.slept.len() == 2).await?;
    r.pump(1000).await?;
    // A pause of a person stays, and nothing starts.
    r.person(json!({"tag":"pause","session":TARGET,"operation":"hold","paused":true}))
        .await?;
    let held = r.apply("held", act("wake", TARGET)).await?;
    assert_eq!(held["value"]["status"], "rejected", "{held}");
    r.pump(1000).await?;
    ensure!(r.starts.len() == 3 && r.options(TARGET).await?["paused"] == true);
    let acts = r.acts(TARGET)?;
    ensure!(acts == ["hibernate", "hibernate", "resume"], "{acts:?}");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_wake_keeps_to_the_places_of_a_full_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["hibernate"] = json!(true);
        v["agent_sessions"] = json!(true);
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    })
    .await?;
    r.person(create(TARGET)).await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the target did not start", |r| !r.texts(TARGET).is_empty())
        .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    // The caller takes the only place again and keeps it.
    r.person(json!({"tag":"prompt","session":"n-a","operation":"on","text":"go on"}))
        .await?;
    r.until("the caller did not start", |r| r.texts("n-a").len() == 2)
        .await?;
    ensure!(r.launched() == ["n-a", TARGET, "n-a"]);
    r.pump(500).await?;
    let wake = r.apply("wake", act("wake", TARGET)).await?;
    r.pump(2000).await?;
    ensure!(r.starts.len() == 3, "started without a place");
    ensure!(r.texts("n-a").len() == 2);
    assert_eq!(wake["value"]["status"], "accepted", "{wake}");
    r.finish("n-a", "EndTurn").await?;
    r.until("it was not woken", |r| r.starts.len() == 4).await?;
    r.pump(1000).await?;
    ensure!(r.launched()[3] == TARGET && r.texts(TARGET) == ["keep"]);
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn all_named_sessions_go_to_the_trash_or_none() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in [
            "agent_sessions",
            "trash",
            "trash_children",
            "folders",
            "folder_trash",
        ] {
            v[flag] = json!(true);
        }
        v["agent_reach"] = json!(["fixture"]);
    })
    .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.person(create("n-c")).await?;
    r.until("the third session did not start", |r| {
        !r.texts("n-c").is_empty()
    })
    .await?;
    r.pump(500).await?;
    let own = r.apply("own", trash(&[TARGET, "n-a"])).await?;
    assert_eq!(own["value"]["error"], "would_interrupt_caller", "{own}");
    let busy = r.apply("busy", trash(&[TARGET, "n-c"])).await?;
    assert_eq!(busy["value"]["status"], "rejected", "{busy}");
    assert_eq!(busy["value"]["message"], "a turn is running, stop it first");
    let none = r.apply("none", trash(&[TARGET, "n-x"])).await?;
    assert_eq!(none["error"]["code"], "not_found", "{none}");
    ensure!(!r.trashed(TARGET).await? && !r.trashed("n-c").await?);
    r.finish("n-c", "EndTurn").await?;
    r.pump(1000).await?;
    let sent = r.apply("away", trash(&[TARGET, "n-c"])).await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    ensure!(r.trashed(TARGET).await? && r.trashed("n-c").await?);
    r.until("the workers did not end", |r| r.slept.len() == 2)
        .await?;
    r.person(json!({"tag":"restore_shown","session":"n-c","operation":"back"}))
        .await?;
    ensure!(!r.trashed("n-c").await?);
    for session in [TARGET, "n-c"] {
        let acts = r.acts(session)?;
        ensure!(acts == ["trash"], "{session} {acts:?}");
    }
    r.restart("").await?;
    // The answer was lost. What a person took back stays.
    assert_eq!(r.apply("away", trash(&[TARGET, "n-c"])).await?, sent);
    ensure!(r.trashed(TARGET).await? && !r.trashed("n-c").await?);
    let gone = r.apply("gone", submit(TARGET, "x", json!({}))).await?;
    assert_eq!(gone["error"]["code"], "not_found", "{gone}");
    let folder = json!({"name":"sessions.trash","input":{"folder_ids":["f-none"]}});
    let folder = r.apply("folder", folder).await?;
    assert_eq!(folder["value"]["status"], "rejected", "{folder}");
    // A folder takes what is filed in it, but never the caller.
    for (n, change) in [
        json!({"tag":"create","id":"f-a","name":"One"}),
        json!({"tag":"file","sessions":["n-a","n-c"],"folder":"f-a"}),
    ]
    .into_iter()
    .enumerate()
    {
        arrange(&r.host, &format!("file{n}"), change).await?;
    }
    let folder = json!({"name":"sessions.trash","input":{"folder_ids":["f-a"]}});
    let own = r.apply("with-own", folder.clone()).await?;
    assert_eq!(own["value"]["status"], "rejected", "{own}");
    ensure!(!r.trashed("n-c").await? && !r.trashed("n-a").await?);
    let file = json!({"tag":"file","sessions":["n-a"]});
    arrange(&r.host, "out", file).await?;
    let sent = r.apply("folder-now", folder).await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    ensure!(r.trashed("n-c").await? && !r.trashed("n-a").await?);
    r.host.stop().await
}

/// A folder can hold a child whose root is of nobody, or of someone else.
#[tasks::test]
#[ignore = "staged service"]
async fn a_folder_with_a_session_of_someone_else_stays() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in ["agent_sessions", "trash", "folders", "folder_trash"] {
            v[flag] = json!(true);
        }
        v["agent_reach"] = json!(["fixture"]);
    })
    .await?;
    r.finish(TARGET, "EndTurn").await?;
    for (operation, change) in [
        ("make", json!({"tag":"create","id":"f-a","name":"One"})),
        (
            "file",
            json!({"tag":"file","sessions":[TARGET],"folder":"f-a"}),
        ),
    ] {
        arrange(&r.host, operation, change).await?;
    }
    r.pump(1000).await?;
    r.restart(
        "UPDATE service_sessions SET registration=CAST(json_set(CAST(registration AS TEXT),
           '$.owner',json('{\"Agent\":\"n-gone\"}')) AS BLOB) WHERE session='n-b';",
    )
    .await?;
    let folder = json!({"name":"sessions.trash","input":{"folder_ids":["f-a"]}});
    let no = r.apply("folder", folder).await?;
    assert_eq!(no["value"]["status"], "rejected", "{no}");
    assert_eq!(no["value"]["message"], "not the owner", "{no}");
    ensure!(!r.trashed(TARGET).await?);
    r.host.stop().await
}
