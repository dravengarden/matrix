//! The host is lost, its copy comes back in an empty place, and a person
//! opens the account again. Only then can anything be sent at all.
use super::*;
use idle_recovery::*;
use trash::soon;

/// Takes everything away that a new host does not have, except the copy.
async fn lose(l: &mut Lab) -> Result<()> {
    l.host.child.kill().await?;
    let root = l.root().to_owned();
    let copies = root.join("last");
    fs::create_dir(&copies)?;
    let copy = Journal::open(&root.join("ledger"), &root.join("witness"))?.backup(&copies)?;
    let lost = root.join("lost");
    fs::create_dir(&lost)?;
    for name in [
        "ledger",
        "witness",
        "witness.lock",
        "witness.machines",
        "witness.spent",
        "auth",
        "key",
    ] {
        fs::rename(root.join(name), lost.join(name)).context(name)?;
    }
    fs::create_dir(root.join("ledger"))?;
    fs::copy(copy, root.join("ledger/ledger.sqlite"))?;
    Ok(())
}

fn command(l: &Lab, mode: &str) -> Result<()> {
    let out = Command::new(BIN).arg(mode).arg(&l.cfg).output()?;
    ensure!(
        out.status.success(),
        "{mode} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// The steps of `install/README.md` for one account, with a new sign-in.
fn open_account(root: &Path) -> Result<u64> {
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    let auth = Authority::new(db.clone(), Time);
    auth.open("fixture", policy(), &[], db.older("fixture")?)
        .unwrap();
    let state = auth.state("fixture").unwrap();
    let hold = state
        .holds
        .iter()
        .find(|h| h.reason == "older_copy")
        .context("hold")?
        .id;
    let number = hold + 1;
    for step in [
        json!({"step":"disabled","proof":"host lost"}),
        json!({"step":"turns_ended","proof":"host lost"}),
        json!({"step":"uncertain","items":[]}),
        json!({"step":"recorded","carried":{"holds":[],"usage_limits":[],"verification_open":false,"admitted":true,
            "stops_open":false,"logins":[],"starts_last_hour":0,"asides_last_hour":0,"aside_unclear":false}}),
        json!({"step":"enabled"}),
    ] {
        auth.handover("fixture", number, serde_json::from_value(step)?)
            .unwrap();
    }
    db.write_with(|tx| {
        tx.execute(
            "INSERT INTO native_logins SELECT scope,'again',?,binding,who,created,state,identity_hash
             FROM native_logins WHERE request='login'",
            [number + 1],
        )?;
        // Codex ties a conversation to its sign-in and would hold it back as
        // well. Antigravity does not, so here only the closing is left.
        tx.execute(
            "UPDATE link_views SET body=CAST(json_set(CAST(body AS TEXT),
             '$.binding.launch.provider_auth_generation',?) AS BLOB)",
            [number + 1],
        )?;
        Ok(())
    })?;
    auth.logged_in(
        "fixture",
        Login {
            machine: "fixture".into(),
            generation: number + 1,
        },
    )
    .unwrap();
    auth.release("fixture", hold, account_authority::By::Person)
        .unwrap();
    auth.close().unwrap();
    Ok(number + 1)
}

/// One prompt waits for a worker that hibernated, and one draft for its time
/// in the same conversation.
async fn comes_back(closed: bool) -> Result<()> {
    let mut l = configured_lab(100, false, true, false).await?;
    finish(&mut l).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    // It waits for the answer, so the ledger has no attempt of it to hold.
    api(&l.host, &more("later")).await?;
    // Later than the time after a start in which no worker starts by itself.
    let due = Time.now().day_ms + 16_000;
    let timed = json!({"session":"n-a","operation":"timed","text":"timed","schedule":{"fire_at_ms":due,"delivery":"back"}});
    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let set = l
        .host
        .request("/v1/drafts/time", Some(&timed.to_string()), &person)
        .await?;
    assert_eq!(set.0, 200, "{}", set.1);

    lose(&mut l).await?;
    command(&l, "--restore")?;
    if closed {
        command(&l, "--release-restored")?;
    } else {
        Journal::open(&l.root().join("ledger"), &l.root().join("witness"))?
            .release("person", 1_000_000)?;
    }
    let login = open_account(l.root())?;
    let cookie = format!("{:x}", Sha256::digest(b"synthetic"));
    fs::copy(
        l.root().join("lost/auth/persons").join(&cookie),
        l.root().join("auth/persons").join(&cookie),
    )?;
    l.host = Process::start(&l.cfg).await?;
    (l.key, l.enc) = enroll(&l.host, l.root()).await?;
    let mut worker = slept(&l.start, 4);
    worker["launch"]["provider_auth_generation"] = json!(login);
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker]).await?;
    let rest = due.saturating_sub(Time.now().day_ms) + 2000;
    let sent = frames(&mut l.ws, rest).await?;
    if !closed {
        // What the ledger alone holds back is not enough.
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["command"], "ensure_session");
        assert_eq!(sent[0]["session"]["agent_session_id"], "thread");
        let page = history(&l.host, "n-a").await?;
        assert_eq!(page["items"][2]["text"], "timed", "{page}");
        return l.host.stop().await;
    }
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(pausing::queue(&l).await?, json!(["later"]));
    let page = history(&l.host, "n-a").await?;
    assert_eq!(page["summary"]["paused"], true, "{page}");
    assert_eq!(page["items"].as_array().map(Vec::len), Some(2), "{page}");
    // By hand it goes on, in the same conversation.
    soon(&l.host, &pausing::pause("on", false)).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(start["session"]["agent_session_id"], "thread");
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    assert_eq!(prompt["content"][0]["text"], "later");
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_restored_queue_and_timer_wait_for_a_person() -> Result<()> {
    comes_back(true).await
}

/// The test above would see a prompt that starts by itself.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_release_of_the_ledger_alone_would_send_again() -> Result<()> {
    comes_back(false).await
}
