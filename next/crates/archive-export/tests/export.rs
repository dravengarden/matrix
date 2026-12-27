mod common;
use anyhow::Result;
use archive::{Archive, Part, Reason, Record};
use archive_export::{Credential, Old, Options, Outcome, compare, export};
use common::{Fake, picture, session, text_event};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const PAUSE: Duration = Duration::from_millis(4);

struct Place {
    _folder: tempfile::TempDir,
    login: PathBuf,
    archive: PathBuf,
}

fn place(fake: &Fake) -> Place {
    let folder = tempfile::tempdir().unwrap();
    Place {
        login: fake.login(folder.path(), 600_000),
        archive: folder.path().join("archive"),
        _folder: folder,
    }
}

fn take_log(fake: &Fake) -> Vec<String> {
    std::mem::take(&mut fake.inner.lock().unwrap().log)
}

fn old(fake: &Fake, place: &Place) -> Old {
    let login = Credential::read(&place.login).unwrap();
    Old::new(fake.address, login, PAUSE, Duration::from_secs(5)).unwrap()
}

fn options(archive: &Path) -> Options {
    Options {
        archive: archive.to_owned(),
        keep_free: 0,
        fresh: false,
        accept_removed: false,
        allow_unreadable: BTreeSet::new(),
        try_gap: Duration::ZERO,
    }
}

async fn run(fake: &Fake, place: &Place) -> Result<Outcome> {
    export(&mut old(fake, place), &options(&place.archive)).await
}

fn stopped(result: Result<Outcome>, words: &str) {
    let error = result.unwrap_err();
    assert!(
        archive_export::resumable(&error) && error.to_string().contains(words),
        "{error:#}"
    );
}

/// Every event through the pages that the service serves.
fn walk(archive: &Archive, id: &str, part: Part<'_>) -> Vec<Value> {
    let mut all = Vec::new();
    let mut before = None;
    loop {
        let page = archive.page(id, part, before).unwrap().unwrap();
        let events: Vec<Value> = page
            .events
            .iter()
            .map(|e| serde_json::from_str(e.get()).unwrap())
            .collect();
        let Some(first) = events.first().map(|e| e["seq"].as_u64().unwrap()) else {
            break;
        };
        assert!(events.len() <= 200);
        all.splice(0..0, events);
        assert_eq!(all.last().unwrap()["seq"], page.last);
        if first == page.first {
            break;
        }
        before = Some(first);
    }
    all
}

fn record(archive: &Archive, id: &str) -> Record {
    archive.record(id).unwrap().unwrap()
}

/// All kinds of things in one server.
async fn rich() -> (Fake, String, String) {
    let (used, bytes) = picture(b"used");
    let (lost, _) = picture(b"lost");
    let (sealed, sealed_bytes) = picture(b"sealed");
    let mut talk = session("sess-talk", 200);
    let link = format!("see ![x](/api/artifacts/{used}) and /api/artifacts/{lost}.");
    talk.events
        .push(text_event("sess-talk", 900, "agent_message_chunk", &link));
    talk.events
        .push(json!({"session_id":"sess-talk","seq":901,"kind":"update",
        "update":{"sessionUpdate":"cowboy_subagent","sessionId":"help/er 1","state":"idle"}}));
    talk.helpers.insert(
        "help/er 1".into(),
        (1..=450)
            .map(|n| json!({"seq":n,"ts_ms":n,"update":{"sessionUpdate":"tool_call","n":n}}))
            .collect(),
    );
    talk.waiting = vec![json!({"id":"q1","text":"not sent yet","content":[]})];
    let mut next = session("sess-next", 3);
    next.row["continued_from"] = json!("sess-talk");
    next.row["parent_session_id"] = json!("sess-erased");
    let hop = |id: &str, before: u64, state: &str, segment: Option<&str>| {
        json!({"depth":1,"session_id":id,"child_session_id":"sess-next","kind":"replace",
        "before_seq":before,"title":"t","provider":"p","parent_state":"live",
        "history_state":state,"edge_version":4,"segment_id":segment})
    };
    next.hops = vec![
        hop("sess-talk", 100, "live", None),
        hop("sess-trash", 50, "live", None),
        hop("sess-cleared", 200, "archived", Some("seg-1")),
        hop("sess-erased", 9, "unavailable", None),
    ];
    let trashed = (0..5).map(|n| text_event("sess-trash", n, "user_message_chunk", "old"));
    next.sealed.insert("sess-trash".into(), trashed.collect());
    let cleared = (0..130).map(|n| {
        let text = format!("/api/artifacts/{sealed}");
        text_event("sess-cleared", n, "user_message_chunk", &text)
    });
    next.sealed.insert("sess-cleared".into(), cleared.collect());
    let mut trash = session("sess-trash", 5);
    trash.row["trashed_at_ms"] = json!(1);
    let mut broken = session("sess-broken", 5);
    broken.row["history_unavailable"] = json!("cannot be read");
    let fake = Fake::start(vec![
        talk,
        next,
        trash,
        broken,
        session("sess-cleared", 2),
        session("sess-empty", 0),
    ])
    .await;
    {
        let mut inner = fake.inner.lock().unwrap();
        inner.attachments.insert(used.clone(), bytes);
        inner.attachments.insert(sealed, sealed_bytes);
        inner.unlisted = 7;
    }
    (fake, used, lost)
}

#[tokio::test]
async fn copies_everything_that_the_gui_shows() -> Result<()> {
    let (fake, used, lost) = rich().await;
    let place = place(&fake);
    let outcome = run(&fake, &place).await?;
    assert_eq!((outcome.listed, outcome.counted), (6, 13));
    assert_eq!(outcome.totals.sessions, 4);
    assert_eq!(outcome.totals.events, 207);
    assert_eq!(
        (outcome.read, outcome.unsettled, outcome.other_count),
        (4, 0, 0)
    );
    assert_eq!((outcome.missing_attachments, outcome.with_notes), (1, 2));
    let archive = Archive::open(&place.archive)?;
    archive.verify()?;
    let left: Vec<_> = archive
        .manifest
        .left_out
        .iter()
        .map(|l| (l.id.as_str(), l.reason))
        .collect();
    assert_eq!(
        left,
        [
            ("sess-trash", Reason::Trashed),
            ("sess-broken", Reason::Unreadable),
            ("sess-erased", Reason::Deleted),
        ]
    );
    assert_eq!(archive.attachment(&used)?.as_deref(), Some(&b"used"[..]));
    assert!(archive.manifest.missing_attachments.contains(&lost));
    assert_eq!(archive.manifest.attachments.len(), 2);
    let state = archive.state.get();
    assert!(state.contains("folders") && !state.contains("private"));

    let events = fake
        .inner
        .lock()
        .unwrap()
        .session("sess-talk")
        .events
        .clone();
    assert_eq!(walk(&archive, "sess-talk", Part::Main), events);
    let helper = walk(&archive, "sess-talk", Part::Child("help/er 1"));
    assert_eq!(helper.len(), 450);
    let talk = record(&archive, "sess-talk");
    assert!(talk.messages.is_empty());
    assert_eq!(talk.notes, ["not copied: 1 waiting and 0 unsent texts"]);
    // The same events as the earlier session, up to the border.
    let hop = walk(&archive, "sess-next", Part::Hop("sess-talk"));
    assert_eq!(hop, events[..49]);
    assert_eq!(
        walk(&archive, "sess-next", Part::Hop("sess-trash")).len(),
        5
    );
    assert_eq!(
        walk(&archive, "sess-next", Part::Hop("sess-cleared")).len(),
        130
    );
    assert!(record(&archive, "sess-next").notes[0].contains("sess-erased"));
    assert!(walk(&archive, "sess-empty", Part::Main).is_empty());
    assert!(archive.page("sess-trash", Part::Main, None)?.is_none());

    // Only reads, one at a time, with the pause between them.
    let inner = fake.inner.lock().unwrap();
    assert!(!inner.crowded && inner.least_gap.unwrap() >= PAUSE);
    // Opening a session writes to the server's database.
    let opened: Vec<_> = inner
        .log
        .iter()
        .filter(|p| p.contains("bootstrap"))
        .collect();
    assert_eq!(opened, ["/ws?bootstrap=lazy"]);
    assert!(!inner.log.iter().any(|p| p.contains("sess-broken")));
    Ok(())
}

fn each(path: &Path, look: &mut impl FnMut(&Path, u32)) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        let info = fs::symlink_metadata(&path).unwrap();
        look(&path, info.permissions().mode() & 0o777);
        if info.is_dir() {
            each(&path, look);
        }
    }
}

#[tokio::test]
async fn files_are_private_and_hold_no_login() -> Result<()> {
    let (fake, ..) = rich().await;
    let place = place(&fake);
    run(&fake, &place).await?;
    each(&place.archive, &mut |path, mode| {
        assert_eq!(mode, if path.is_dir() { 0o700 } else { 0o600 }, "{path:?}");
        if path.is_file() {
            let text = String::from_utf8_lossy(&fs::read(path).unwrap()).into_owned();
            assert!(!text.contains("cow_access") && !text.contains("cow_refresh"));
        }
    });
    assert_eq!(fs::read_dir(place.archive.join("tmp"))?.count(), 0);
    Ok(())
}

#[tokio::test]
async fn a_repeat_reads_changed_sessions_only() -> Result<()> {
    let (fake, ..) = rich().await;
    let place = place(&fake);
    let first = run(&fake, &place).await?;
    take_log(&fake);
    let again = run(&fake, &place).await?;
    assert_eq!((again.read, again.unchanged), (0, 4));
    assert_eq!(first.totals, again.totals);
    let log = take_log(&fake);
    assert!(!log.iter().any(|p| p.contains("history")), "{log:?}");
    let artifacts = log.iter().filter(|p| p.contains("artifacts")).count();
    assert_eq!(artifacts, 1, "only the missing one is asked for again");
    {
        let mut inner = fake.inner.lock().unwrap();
        // A new title only, and a new event.
        inner.session("sess-empty").row["title"] = json!("renamed");
        let next = inner.session("sess-next");
        next.events
            .push(text_event("sess-next", 77, "agent_message_chunk", "new"));
    }
    let changed = run(&fake, &place).await?;
    assert_eq!((changed.read, changed.unchanged), (2, 2));
    assert_eq!(changed.totals.events, first.totals.events + 1);
    let log = take_log(&fake);
    let read: Vec<_> = log.iter().filter(|p| p.contains("/api/history")).collect();
    assert_eq!(read.len(), 1);
    let archive = Archive::open(&place.archive)?;
    archive.verify()?;
    let info = record(&archive, "sess-empty").info;
    assert!(info.get().contains("renamed"));
    assert_eq!(walk(&archive, "sess-next", Part::Main).len(), 4);
    Ok(())
}

#[tokio::test]
async fn clearing_an_earlier_session_keeps_the_later_view() -> Result<()> {
    let (fake, ..) = rich().await;
    let place = place(&fake);
    run(&fake, &place).await?;
    let before = Archive::open(&place.archive)?;
    let shown = walk(&before, "sess-next", Part::Hop("sess-talk"));
    {
        let mut inner = fake.inner.lock().unwrap();
        let talk = inner.session("sess-talk");
        talk.events = vec![text_event("sess-talk", 1000, "agent_message_chunk", "new")];
        let next = inner.session("sess-next");
        next.hops[0]["history_state"] = json!("archived");
        next.hops[0]["segment_id"] = json!("seg-2");
        next.sealed.insert("sess-talk".into(), shown.clone());
    }
    assert_eq!(run(&fake, &place).await?.read, 2);
    let after = Archive::open(&place.archive)?;
    assert_eq!(walk(&after, "sess-next", Part::Hop("sess-talk")), shown);
    assert_eq!(walk(&after, "sess-talk", Part::Main).len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_stop_at_any_request_loses_nothing() -> Result<()> {
    let (fake, ..) = rich().await;
    let whole = place(&fake);
    run(&fake, &whole).await?;
    let requests = take_log(&fake).len();
    let expected = Archive::open(&whole.archive)?.manifest;
    for (at, status) in (0..requests).zip([503, 429, 403, 500, 502].into_iter().cycle()) {
        let place = place(&fake);
        take_log(&fake);
        fake.inner.lock().unwrap().refuse = Some((at, status));
        stopped(run(&fake, &place).await, &status.to_string());
        // The first refusal is the last request.
        assert_eq!(take_log(&fake).len(), at + 1);
        let error = Archive::open(&place.archive).err().unwrap();
        assert!(error.to_string().contains("incomplete"), "{error}");
        fake.inner.lock().unwrap().refuse = None;
        let rest = run(&fake, &place).await?;
        assert!(rest.requests <= requests as u64);
        let manifest = Archive::open(&place.archive)?.manifest;
        assert_eq!(manifest.sessions, expected.sessions);
        assert_eq!(manifest.attachments, expected.attachments);
    }
    Ok(())
}

#[tokio::test]
async fn an_interrupted_repeat_leaves_the_earlier_archive() -> Result<()> {
    let (fake, ..) = rich().await;
    let place = place(&fake);
    run(&fake, &place).await?;
    let before = Archive::open(&place.archive)?;
    take_log(&fake);
    {
        let mut inner = fake.inner.lock().unwrap();
        let more = text_event("sess-talk", 950, "agent_message_chunk", "new");
        inner.session("sess-talk").events.push(more);
        inner.refuse = Some((9, 503));
    }
    stopped(run(&fake, &place).await, "503");
    let after = Archive::open(&place.archive)?;
    after.verify()?;
    assert_eq!(after.manifest.digest, before.manifest.digest);
    // A reader that has the earlier one open goes on after the next export too.
    fake.inner.lock().unwrap().refuse = None;
    run(&fake, &place).await?;
    before.verify()?;
    assert_eq!(walk(&before, "sess-talk", Part::Main).len(), 202);
    let now = Archive::open(&place.archive)?;
    assert_eq!(walk(&now, "sess-talk", Part::Main).len(), 203);
    Ok(())
}

#[tokio::test]
async fn load_ends_the_run() -> Result<()> {
    let fake = Fake::start(vec![session("sess-a", 300)]).await;
    let place = place(&fake);
    fake.inner.lock().unwrap().delay = Duration::from_millis(30);
    let login = Credential::read(&place.login)?;
    let mut slow = Old::new(fake.address, login, PAUSE, Duration::from_millis(15))?;
    stopped(export(&mut slow, &options(&place.archive)).await, "slow");
    assert_eq!(take_log(&fake).len(), 3);
    {
        let mut inner = fake.inner.lock().unwrap();
        // Never busy for more than half of the time.
        assert!(inner.least_gap.unwrap() >= Duration::from_millis(28));
        inner.delay = Duration::ZERO;
        inner.capacity = Some("waiting");
    }
    stopped(run(&fake, &place).await, "no free place");
    let full = Options {
        keep_free: u64::MAX,
        ..options(&place.archive)
    };
    fake.inner.lock().unwrap().capacity = None;
    stopped(export(&mut old(&fake, &place), &full).await, "free space");
    Ok(())
}

#[tokio::test]
async fn a_changing_session_is_read_again() -> Result<()> {
    let fake = Fake::start(vec![session("sess-a", 70), session("sess-b", 1)]).await;
    let place = place(&fake);
    {
        let mut inner = fake.inner.lock().unwrap();
        inner.grows = Some("sess-a".into());
        inner.session("sess-b").status = "busy".into();
    }
    assert_eq!(run(&fake, &place).await?.unsettled, 2);
    {
        let mut inner = fake.inner.lock().unwrap();
        inner.grows = None;
        inner.session("sess-b").status = "exited".into();
    }
    let next = run(&fake, &place).await?;
    assert_eq!((next.read, next.unsettled, next.other_count), (2, 0, 0));
    // Events that the server counts but cannot show stay visible as a number,
    // and are not looked for forever.
    fake.inner.lock().unwrap().session("sess-b").hidden = 2;
    let odd = run(&fake, &place).await?;
    assert_eq!((odd.other_count, odd.unsettled), (1, 1));
    assert_eq!(run(&fake, &place).await?.unsettled, 0);
    assert_eq!(run(&fake, &place).await?.read, 0);
    let report = compare(&place.archive, None, None, 0).await?;
    assert!(report.differences[0].contains("counted 3 events and showed 1"));
    Ok(())
}

#[tokio::test]
async fn removed_sessions_are_named() -> Result<()> {
    let ids: Vec<_> = (0..30).map(|n| format!("sess-{n}")).collect();
    let fake = Fake::start(ids.iter().map(|id| session(id, 1)).collect()).await;
    let place = place(&fake);
    run(&fake, &place).await?;
    let removed = fake.inner.lock().unwrap().sessions.pop().unwrap();
    let next = run(&fake, &place).await?;
    assert_eq!(next.left_out[&Reason::Deleted], 1);
    assert_eq!(next.totals.sessions, 29);
    // A short list is more likely a fault than a wish.
    let mut rest = fake.inner.lock().unwrap().sessions.split_off(10);
    stopped(run(&fake, &place).await, "are gone");
    assert_eq!(Archive::open(&place.archive)?.manifest.sessions.len(), 29);
    let accept = Options {
        accept_removed: true,
        ..options(&place.archive)
    };
    let few = export(&mut old(&fake, &place), &accept).await?;
    assert_eq!(
        (few.totals.sessions, few.left_out[&Reason::Deleted]),
        (10, 20)
    );
    rest.push(removed);
    fake.inner.lock().unwrap().sessions.append(&mut rest);
    let back = run(&fake, &place).await?;
    assert_eq!((back.totals.sessions, back.read), (30, 0));
    Ok(())
}

#[tokio::test]
async fn the_login_is_renewed_as_the_old_client_does() -> Result<()> {
    let fake = Fake::start(vec![session("sess-a", 5)]).await;
    let mut place = place(&fake);
    let folder = place.login.parent().unwrap().to_owned();
    // Ends soon: renewed before use, once, and stored for the other client.
    place.login = fake.login(&folder, 1000);
    run(&fake, &place).await?;
    let log = take_log(&fake);
    assert_eq!(
        log.iter().filter(|p| p.contains("refresh")).count(),
        1,
        "{log:?}"
    );
    let text = fs::read_to_string(&place.login)?;
    let stored: Value = serde_json::from_str(&text)?;
    assert_eq!(stored["access_token"], fake.inner.lock().unwrap().token);
    assert_eq!(stored["origin"], "https://old.invalid/");
    assert_eq!(
        fs::metadata(&place.login)?.permissions().mode() & 0o777,
        0o600
    );
    // The other client renewed it: the newer token is taken from the file.
    let mut open = old(&fake, &place);
    fake.inner.lock().unwrap().token = "cow_access_other".into();
    fake.login(&folder, 600_000);
    take_log(&fake);
    export(&mut open, &options(&place.archive)).await?;
    assert!(!take_log(&fake).iter().any(|p| p.contains("refresh")));
    // A login that has really ended is never replaced by a new one.
    let mut ended: Value = serde_json::from_str(&fs::read_to_string(&place.login)?)?;
    ended["access_expires_at_ms"] = json!(1);
    ended["refresh_expires_at_ms"] = json!(1);
    fs::write(&place.login, ended.to_string())?;
    stopped(run(&fake, &place).await, "has ended");
    ended["cardea_profile"] = json!("fixture");
    fs::write(&place.login, ended.to_string())?;
    stopped(run(&fake, &place).await, "old command line client");
    assert!(take_log(&fake).is_empty());
    fs::set_permissions(&place.login, fs::Permissions::from_mode(0o644))?;
    let open = Credential::read(&place.login).err().unwrap();
    assert!(format!("{open:#}").contains("private"));
    assert!(
        Old::new(
            "192.0.2.1:80".parse()?,
            Credential::read(&fake.login(&folder, 1))?,
            PAUSE,
            PAUSE
        )
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn damage_is_found_and_repaired() -> Result<()> {
    let (fake, ..) = rich().await;
    let place = place(&fake);
    run(&fake, &place).await?;
    let good = Archive::open(&place.archive)?;
    let stream = record(&good, "sess-talk").events.object.unwrap();
    let path = archive::object(&place.archive, &stream)?;
    let mut bytes = fs::read(&path)?;
    // One changed letter in the newest page keeps the size.
    let at = bytes.iter().position(|b| *b == b'!').unwrap();
    bytes[at] = b'?';
    fs::write(&path, &bytes)?;
    let hurt = Archive::open(&place.archive)?;
    let error = hurt.page("sess-talk", Part::Main, None).unwrap_err();
    assert!(error.to_string().contains("damaged"));
    assert!(hurt.verify().is_err());
    assert!(compare(&place.archive, None, None, 0).await.is_err());
    // Unchanged sessions are not read again, so the damage must stop the run.
    let error = run(&fake, &place).await.unwrap_err();
    assert!(error.to_string().contains("was not published"), "{error:#}");
    let fresh = Options {
        fresh: true,
        ..options(&place.archive)
    };
    export(&mut old(&fake, &place), &fresh).await?;
    Archive::open(&place.archive)?.verify()?;
    fs::write(&path, b"short")?;
    let error = Archive::open(&place.archive).err().unwrap();
    assert!(error.to_string().contains("wrong size"));
    fs::remove_file(&path)?;
    let error = Archive::open(&place.archive).err().unwrap();
    assert!(error.to_string().contains("missing"));
    // A missing file is noticed and read again without being asked to.
    run(&fake, &place).await?;
    let manifest = place.archive.join(archive::MANIFEST);
    let text = fs::read_to_string(&manifest)?;
    fs::write(
        &manifest,
        text.replacen("\"events\":202", "\"events\":201", 1),
    )?;
    let error = Archive::open(&place.archive).err().unwrap();
    assert!(error.to_string().contains("manifest does not match"));
    fs::write(&manifest, &text)?;
    fs::set_permissions(&place.archive, fs::Permissions::from_mode(0o755))?;
    assert!(Archive::open(&place.archive).is_err());
    Ok(())
}

#[tokio::test]
async fn the_program_compares_and_reports_by_exit_code() -> Result<()> {
    let (fake, ..) = rich().await;
    let place = place(&fake);
    let command = |action: &'static str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_archive-export"));
        command
            .arg(action)
            .arg("--archive")
            .arg(&place.archive)
            .arg("--server")
            .arg(fake.address.to_string())
            .arg("--credential-file")
            .arg(&place.login)
            .args(["--pause-ms", "100"]);
        command
    };
    let call = |mut command: Command| async move {
        tokio::task::spawn_blocking(move || command.output())
            .await
            .unwrap()
            .unwrap()
    };
    fake.inner.lock().unwrap().refuse = Some((3, 503));
    let mut first = command("export");
    first.args(["--keep-free-gib", "0"]);
    let output = call(first).await;
    assert_eq!(output.status.code(), Some(75));
    let words = String::from_utf8(output.stderr)?;
    assert!(words.starts_with("the server refused sess-talk (503), try 1 of 3;"));
    fake.inner.lock().unwrap().refuse = None;
    let mut second = command("export");
    second.args(["--keep-free-gib", "0"]);
    let output = call(second).await;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    // One counted, but not listed or archived in both. No other difference.
    let output = call(command("compare")).await;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["server"]["events"], 207);
    assert_eq!(report["server"]["summed"], 4);
    assert_eq!(report["served"], report["export"]);
    {
        let mut inner = fake.inner.lock().unwrap();
        // Same count, other text.
        inner.session("sess-next").events[1]["update"]["content"]["text"] = json!("changed");
        inner.sessions.push(session("sess-new", 1));
    }
    let output = call(command("compare")).await;
    assert_eq!(output.status.code(), Some(2));
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        report["differences"],
        json!([
            "sess-next: the server has other events",
            "sess-new: on the server, not archived"
        ])
    );
    Ok(())
}

/// Bookkeeping of refusals in one run, with sessions that can be read.
fn some(count: usize) -> Vec<common::Session> {
    (0..count)
        .map(|n| session(&format!("sess-{n}"), 3))
        .collect()
}

fn reason(archive: &Archive, id: &str) -> Option<Reason> {
    let mut left = archive.manifest.left_out.iter();
    left.find(|l| l.id == id).map(|l| l.reason)
}

#[tokio::test]
async fn texts_that_were_not_copied_are_named() -> Result<()> {
    let fake = Fake::start(some(3)).await;
    {
        let mut inner = fake.inner.lock().unwrap();
        inner.session("sess-1").waiting = vec![json!({}), json!({})];
        inner.session("sess-1").unsent = 1;
    }
    let place = place(&fake);
    let outcome = run(&fake, &place).await?;
    let texts = archive_export::Texts {
        sessions: 1,
        waiting: 2,
        unsent: 1,
    };
    assert_eq!(outcome.not_copied, texts);
    let archive = Archive::open(&place.archive)?;
    let note = "not copied: 2 waiting and 1 unsent texts";
    assert_eq!(archive.manifest.sessions[1].notes, [note]);
    let rows: Vec<Value> = archive
        .rows
        .iter()
        .map(|r| serde_json::from_str(r.get()).unwrap())
        .collect();
    assert_eq!(rows[1]["archive_notes"], json!([note]));
    assert_eq!(rows[1]["title"], "title sess-1");
    assert!(rows[0].get("archive_notes").is_none());
    assert_eq!(record(&archive, "sess-1").notes, [note]);
    // Still true when nothing was read again, and gone when they are sent.
    let again = run(&fake, &place).await?;
    assert_eq!((again.read, again.not_copied), (0, texts));
    {
        let mut inner = fake.inner.lock().unwrap();
        inner.session("sess-1").waiting.clear();
        inner.session("sess-1").unsent = 0;
    }
    let sent = run(&fake, &place).await?;
    assert_eq!(sent.not_copied, archive_export::Texts::default());
    assert!(
        Archive::open(&place.archive)?.manifest.sessions[1]
            .notes
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_session_that_is_always_refused_is_left_out_after_three_runs() -> Result<()> {
    let mut sessions = some(4);
    sessions[2].row["continued_from"] = json!("sess-1");
    sessions[2].hops = vec![json!({"session_id":"sess-1","before_seq":5,
        "history_state":"live","edge_version":4,"segment_id":null})];
    let fake = Fake::start(sessions).await;
    let place = place(&fake);
    let broken = "/api/history/sess-1".to_owned();
    fake.inner
        .lock()
        .unwrap()
        .broken
        .insert(broken.clone(), 503);
    // Two tries in one moment are one.
    let quick = Options {
        try_gap: Duration::from_secs(600),
        ..options(&place.archive)
    };
    for _ in 0..5 {
        let result = export(&mut old(&fake, &place), &quick).await;
        stopped(result, "sess-1 (503), try 1 of 3");
    }
    stopped(run(&fake, &place).await, "sess-1 (503), try 2 of 3");
    assert!(Archive::open(&place.archive).is_err());
    let outcome = run(&fake, &place).await?;
    assert_eq!(outcome.left_out[&Reason::Refused], 1);
    assert_eq!(outcome.refused, ["sess-1"]);
    assert_eq!(outcome.totals.sessions, 3);
    let archive = Archive::open(&place.archive)?;
    assert_eq!(reason(&archive, "sess-1"), Some(Reason::Refused));
    // Not asked for once more as a part of another one.
    let notes = record(&archive, "sess-2").notes;
    assert!(notes[0].contains("sess-1"), "{notes:?}");
    // Known in the comparison.
    let report = compare(&place.archive, Some(&mut old(&fake, &place)), None, 0).await?;
    assert_eq!(report.left_out[&Reason::Refused], 1);
    assert!(report.differences.is_empty(), "{:?}", report.differences);
    // Tried in every run, and back as soon as it can be read.
    fake.inner.lock().unwrap().broken.clear();
    let back = run(&fake, &place).await?;
    assert_eq!((back.totals.sessions, back.refused.len()), (4, 0));
    let archive = Archive::open(&place.archive)?;
    assert_eq!(walk(&archive, "sess-2", Part::Hop("sess-1")).len(), 1);
    // The count begins again. What an earlier run copied stays, and says so.
    {
        let mut inner = fake.inner.lock().unwrap();
        inner.broken.insert(broken, 503);
        let more = text_event("sess-1", 99, "agent_message_chunk", "new");
        inner.session("sess-1").events.push(more);
    }
    stopped(run(&fake, &place).await, "try 1 of 3");
    stopped(run(&fake, &place).await, "try 2 of 3");
    let kept = run(&fake, &place).await?;
    assert_eq!((kept.totals.sessions, kept.refused.len()), (4, 1));
    let archive = Archive::open(&place.archive)?;
    assert_eq!(walk(&archive, "sess-1", Part::Main).len(), 3);
    assert!(record(&archive, "sess-1").notes[0].contains("earlier run"));
    Ok(())
}

#[tokio::test]
async fn a_general_outage_never_leaves_a_session_out() -> Result<()> {
    let fake = Fake::start(some(6)).await;
    let place = place(&fake);
    fake.inner
        .lock()
        .unwrap()
        .broken
        .insert("/api/history/".into(), 503);
    stopped(run(&fake, &place).await, "try 1 of 3");
    stopped(run(&fake, &place).await, "try 2 of 3");
    for _ in 0..3 {
        take_log(&fake);
        stopped(run(&fake, &place).await, "refuses others too");
        let log = take_log(&fake);
        assert!(log.iter().filter(|p| p.contains("history")).count() <= 4);
    }
    // Not with permission either.
    let allowed = Options {
        allow_unreadable: BTreeSet::from(["sess-0".into()]),
        ..options(&place.archive)
    };
    let result = export(&mut old(&fake, &place), &allowed).await;
    stopped(result, "refuses others too");
    fake.inner.lock().unwrap().broken.clear();
    let outcome = run(&fake, &place).await?;
    assert_eq!((outcome.totals.sessions, outcome.refused.len()), (6, 0));
    Ok(())
}

#[tokio::test]
async fn named_sessions_may_be_refused_at_once() -> Result<()> {
    let fake = Fake::start(some(5)).await;
    let place = place(&fake);
    {
        let mut inner = fake.inner.lock().unwrap();
        for id in ["sess-0", "sess-1"] {
            inner.broken.insert(format!("/api/history/{id}"), 503);
        }
    }
    let mut allowed = Options {
        allow_unreadable: BTreeSet::from(["sess-0".into(), "sess-4".into()]),
        ..options(&place.archive)
    };
    // The other one still counts its tries.
    let result = export(&mut old(&fake, &place), &allowed).await;
    stopped(result, "sess-1 (503), try 1 of 3");
    allowed.allow_unreadable.insert("sess-1".into());
    let outcome = export(&mut old(&fake, &place), &allowed).await?;
    // One that can be read is copied, named or not.
    assert_eq!(outcome.refused, ["sess-0", "sess-1"]);
    assert_eq!(outcome.totals.sessions, 3);
    let wrong = Options {
        allow_unreadable: BTreeSet::from(["sess-x".into()]),
        ..options(&place.archive)
    };
    let error = export(&mut old(&fake, &place), &wrong).await.unwrap_err();
    assert!(error.to_string().contains("sess-x"), "{error}");
    let many = Options {
        allow_unreadable: (0..=archive_export::MOST_REFUSED)
            .map(|n| n.to_string())
            .collect(),
        ..options(&place.archive)
    };
    let error = export(&mut old(&fake, &place), &many).await.unwrap_err();
    assert!(error.to_string().contains("at most 20"), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_refused_part_does_not_cost_the_session() -> Result<()> {
    let (fake, ..) = rich().await;
    let place = place(&fake);
    {
        let mut inner = fake.inner.lock().unwrap();
        let path = "/api/sessions/sess-talk/subagents/";
        inner.broken.insert(path.into(), 503);
    }
    stopped(run(&fake, &place).await, "try 1 of 3");
    stopped(run(&fake, &place).await, "try 2 of 3");
    let outcome = run(&fake, &place).await?;
    assert_eq!(outcome.totals.sessions, 4);
    assert_eq!(
        outcome.refused,
        ["sess-talk: the conversation of helper help/er 1"]
    );
    let archive = Archive::open(&place.archive)?;
    let talk = record(&archive, "sess-talk");
    assert!(talk.children.is_empty());
    assert!(talk.notes.iter().any(|n| n.contains("help/er 1")));
    // A server that calls the name invalid has nothing under it.
    fake.inner.lock().unwrap().broken.clear();
    let path = "/api/sessions/sess-talk/subagents/";
    fake.inner.lock().unwrap().broken.insert(path.into(), 400);
    let outcome = run(&fake, &place).await?;
    assert!(outcome.refused.is_empty());
    let archive = Archive::open(&place.archive)?;
    let notes = record(&archive, "sess-talk").notes;
    assert!(notes.iter().any(|n| n.contains("help/er 1")), "{notes:?}");
    Ok(())
}

#[tokio::test]
async fn runs_of_automations_are_named_and_not_copied() -> Result<()> {
    let mut sessions = some(3);
    // The real list has them for their owner.
    sessions[1].row["execution_binding"] = json!({"phase":"automation_run","schema":1});
    let fake = Fake::start(sessions).await;
    {
        let mut inner = fake.inner.lock().unwrap();
        inner.hidden_rows = vec![session("run-kept", 1)];
        let runs = ["sess-1", "run-kept", "run-gone"].map(|id| Some(id.to_owned()));
        let mut runs = runs.to_vec();
        runs.push(None);
        inner.automations.insert("auto-1".into(), runs);
        inner.automations.insert("auto-2".into(), Vec::new());
        inner.unlisted = 4;
    }
    let place = place(&fake);
    let outcome = run(&fake, &place).await?;
    assert_eq!(outcome.totals.sessions, 2);
    assert_eq!(outcome.left_out[&Reason::Automation], 2);
    // Three listed, one hidden run and four that nothing names.
    assert_eq!((outcome.counted, outcome.unnamed), (8, 4));
    let archive = Archive::open(&place.archive)?;
    assert_eq!(archive.manifest.unnamed, 4);
    for id in ["sess-1", "run-kept"] {
        assert_eq!(reason(&archive, id), Some(Reason::Automation), "{id}");
    }
    assert_eq!(reason(&archive, "run-gone"), None);
    let log = take_log(&fake);
    assert!(!log.iter().any(|p| p.contains("history/sess-1")));
    // The server forgets old runs. The archive does not call them deleted.
    fake.inner.lock().unwrap().automations.clear();
    run(&fake, &place).await?;
    let archive = Archive::open(&place.archive)?;
    assert_eq!(reason(&archive, "run-kept"), Some(Reason::Automation));
    Ok(())
}

#[tokio::test]
async fn an_error_never_quotes_a_conversation() -> Result<()> {
    let fake = Fake::start(some(2)).await;
    let place = place(&fake);
    fake.inner.lock().unwrap().session("sess-0").hops =
        vec![json!({"session_id":"x","history_state":"live","edge_version":"a private text"})];
    let error = run(&fake, &place).await.unwrap_err();
    assert!(!format!("{error:#}").contains("private"), "{error:#}");
    Ok(())
}
