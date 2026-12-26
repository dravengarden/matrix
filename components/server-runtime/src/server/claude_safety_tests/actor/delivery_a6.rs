//! The Machine counts actual frames, including any repeat after a reopen.
use super::{
    evidence::{listen, over, settle, shown, text},
    notices::{NOTICE, tell},
    *,
};
use crate::matrix_session_rules::session::Kind as ItemKind;

async fn begin(path: &Path, machine: &Machine, create: bool) -> Actors {
    let (mut actors, reports) = shown(path, machine).await;
    if create {
        actors.add_session("s").await;
        actors
            .hub
            .hub()
            .mark_session("s", crate::core::SessionMark::Moved);
    }
    maintain(&actors);
    listen(&mut actors, reports);
    actors
}

fn recovered(actors: &Actors) -> Vec<(String, Option<String>)> {
    state(&actors.host, "s")
        .drafts
        .iter()
        .filter(|item| item.kind == ItemKind::Recovery && item.schedule.is_none())
        .map(|item| (item.id.clone(), text(actors, &item.id)))
        .collect()
}

async fn after_exit(notice: Option<(&str, String, Command)>) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let machine = Machine::default();
    let actors = begin(path, &machine, true).await;
    let (id, body, command) = if let Some(input) = notice {
        input
    } else {
        ("ordinary", "ordinary".to_owned(), submit("ordinary"))
    };
    give(&actors.host, "s", "first", &command).await;
    give(&actors.host, "s", "first-drain", &drain()).await;
    actors.stage("s", Some(Stage::Delivered)).await;
    let frames = machine.settled().await;
    assert_eq!(frames.len(), 1);
    assert_eq!((&frames[0].text, frames[0].id.as_str()), (&body, id));
    assert_eq!(text(&actors, id).as_ref(), Some(&body));
    machine.lose_worker("s");
    over(&actors).await;
    settle(&actors).await;
    let mut copies = vec![recovered(&actors)];
    actors.end(End::Crash).await;
    for op in ["second-drain", "third-drain"] {
        let actors = begin(path, &machine, false).await;
        settle(&actors).await;
        give(&actors.host, "s", op, &drain()).await;
        copies.push(recovered(&actors));
        actors.end(End::Crash).await;
    }
    // No writers remain. Count the physical frames after both processes exited.
    let frames = machine.settled().await;
    let actual: Vec<_> = frames
        .iter()
        .map(|f| (f.id.as_str(), f.text.as_str()))
        .collect();
    assert_eq!(actual, [(id, body.as_str())], "copies={copies:?}");
    assert_eq!(
        copies,
        vec![vec![(id.to_owned(), Some(body.clone()))]; 3],
        "frames={actual:?}"
    );
}

#[tokio::test]
async fn delivery_a6_notice_ack_without_echo_survives_two_opens() {
    after_exit(Some((NOTICE, format!("text of {NOTICE}"), tell(NOTICE)))).await;
}

#[tokio::test]
async fn delivery_a6_prompt_ack_without_echo_survives_two_opens() {
    after_exit(None).await;
}

#[tokio::test]
async fn delivery_a6_background_ack_without_echo_survives_two_opens() {
    use crate::{
        matrix_session_rules::work::{Command as Work, NoticeSource},
        store::background_commands::completion_id_for_bg_command,
    };
    let id = completion_id_for_bg_command("command");
    let body = "Finished\nsecond line".to_owned();
    let command = Command::Work {
        command: Work::Tell {
            notice: id.clone(),
            text: body.clone(),
            source: NoticeSource::BackgroundCommand,
            clear_generation: Some(0),
            ends: None,
        },
        open: true,
        unread: false,
        context: Context::Open,
    };
    after_exit(Some((&id, body, command))).await;
}

// No effect lane or Machine exists in this compatibility fixture. In
// particular the previous rules never get a chance to overwrite Sent.
const ORIGINAL: &str = "Keep this line exactly.\n第二行  ";

fn read_unshown(host: &Host) {
    let current = state(host, "s");
    let sent = current
        .sent
        .expect("a turn end alone cannot retire the text");
    assert!(sent.over);
    assert_eq!(sent.stage, Stage::Delivered);
    assert_eq!(sent.item.cmid.as_deref(), Some("message"));
    assert_eq!(sent.item.id, "item");
    let db_text = host
        .ledger()
        .read(|db| crate::session_rows::item(db, host.cas(), "s", &sent.item.id))
        .unwrap()
        .unwrap();
    let body: Text = serde_json::from_str(&db_text).unwrap();
    assert_eq!(body.text, ORIGINAL);
    assert_eq!(current.queue.len(), 1);
    assert_eq!(current.queue[0].id, "successor");
}

async fn written(path: &Path) {
    let host = home(path).await;
    super::begin(&host, "s").await;
    let mut prompt = submit("message");
    let Command::Decide {
        rule: Rule::Submit { new, .. },
        text: Some(body),
        ..
    } = &mut prompt
    else {
        unreachable!()
    };
    new.id = "item".to_owned();
    body.text = ORIGINAL.into();
    give(&host, "s", "first", &prompt).await;
    give(&host, "s", "drain", &drain()).await;
    let epoch = state(&host, "s").sent.unwrap().epoch;
    give(&host, "s", "second", &submit("successor")).await;
    give(
        &host,
        "s",
        "ack",
        &decide(
            Rule::Delivered {
                epoch,
                from_seq: Some(1),
            },
            None,
        ),
    )
    .await;
    give(
        &host,
        "s",
        "end",
        &decide(Rule::Over { epoch: Some(epoch) }, None),
    )
    .await;
    read_unshown(&host);
}

#[tokio::test]
async fn delivery_a6_unshown_survives_a_cold_ledger_open() {
    let dir = tempfile::tempdir().unwrap();
    written(dir.path()).await;
    let host = home(dir.path()).await;
    read_unshown(&host);
}

// Run only in the separately built prior test executable. A receipt is
// required because libtest succeeds when an exact filter selects zero tests.
#[tokio::test]
#[ignore = "child of the two-build compatibility run"]
async fn delivery_a6_previous_reader() {
    let path = std::path::PathBuf::from(std::env::var_os("MATRIX_TEST_A6_HOME").unwrap());
    assert!(path.join("actors/home.sqlite3").is_file());
    let host = home(&path).await;
    read_unshown(&host);
    std::fs::write(path.join("read"), ORIGINAL).unwrap();
}

#[tokio::test]
#[ignore = "requires the separately built test executable from 19f4b37c7d"]
async fn delivery_a6_previous_rules_read_current_ledger() {
    let reader = std::env::var_os("MATRIX_TEST_A6_PREVIOUS").unwrap();
    assert_ne!(
        std::fs::canonicalize(&reader).unwrap(),
        std::env::current_exe().unwrap()
    );
    let dir = tempfile::tempdir().unwrap();
    written(dir.path()).await;
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(reader)
        .args([
            "--ignored",
            "--exact",
            &format!("{module}::delivery_a6_previous_reader"),
        ])
        .env("MATRIX_TEST_A6_HOME", dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        std::fs::read(dir.path().join("read")).unwrap(),
        ORIGINAL.as_bytes()
    );
    let host = home(dir.path()).await;
    read_unshown(&host);
}

// The sequenced return is committed first. Exercise the same real drain
// both with and without a subsequent contradictory transcript event.
async fn after_return(echo: bool) {
    use crate::store::{parse_persisted_in_flight_state, persisted_in_flight_key};
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = begin(directory.path(), &machine, true).await;
    give(&actors.host, "s", "first", &submit("original")).await;
    assert!(machine.wait_for(1).await);
    actors.stage("s", Some(Stage::Delivered)).await;
    let records = || {
        let stored = actors.hub.hub().setting(&persisted_in_flight_key("s"));
        parse_persisted_in_flight_state(stored.as_ref()).prompts
    };
    evidence::until("original events acknowledged", || machine.unread("s") == 0).await;
    let rows = records();
    assert_eq!(rows.len(), 1);
    let command = rows.into_iter().next().unwrap().command_id;
    machine.return_prompt("s", &command, "original", "original");
    evidence::until("return committed and acknowledged", || {
        records().is_empty()
            && machine.unread("s") == 0
            && state(&actors.host, "s").queue.len() == 1
    })
    .await;
    assert_eq!(machine.delivered().len(), 1);
    if echo {
        machine.echo("s", "original", "original");
        machine.settled().await;
        evidence::until("late echo acknowledged", || machine.unread("s") == 0).await;
    }
    machine.finish("s");
    machine.settled().await;
    for n in 0..20 {
        give(&actors.host, "s", &format!("drain-{n}"), &drain()).await;
        if machine.delivered().len() > 1 {
            break;
        }
        // The socket reader and the SQLite writer run outside the test clock.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if !echo {
        assert!(
            machine.wait_for(2).await,
            "positive control did not dispatch"
        );
    }
    let frames = machine.settled().await;
    let bodies: Vec<_> = frames.iter().map(|p| p.text.as_str()).collect();
    actors.end(End::Release).await;
    if echo {
        assert_eq!(bodies, ["original"], "write after a contradictory echo");
    } else {
        assert_eq!(bodies, ["original", "original"]);
    }
}

#[tokio::test]
async fn delivery_a6_proved_return_without_echo_allows_one_successor() {
    after_return(false).await;
}

#[tokio::test]
async fn delivery_a6_late_echo_cancels_a_proved_retry() {
    after_return(true).await;
}

// Hold the lane so even a producer which bypasses intake can be observed
// before its first dispatch. Inspect both the actor and durable notice rows.
#[tokio::test]
async fn delivery_a6_non_command_notices_get_no_authority() {
    use crate::{
        matrix_session_rules::work::{Command as Work, NoticeSource},
        session_rows as rows,
    };
    let dir = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut actors = Actors::start(dir.path(), &machine).await;
    actors.stop_effects().await;
    actors.add_session("s").await;
    let mut accepted = Vec::new();
    for source in [
        NoticeSource::ManagedCall,
        NoticeSource::Subagent,
        NoticeSource::Swarm,
        NoticeSource::Workflow,
        NoticeSource::SessionNotice,
        NoticeSource::ApprovalNotice,
        // A forged command source lacks the committed terminal command and lease.
        NoticeSource::BackgroundCommand,
    ] {
        let id = format!("bg-command-notice:{}", source.name());
        let command = Command::Work {
            command: Work::Tell {
                notice: id.clone(),
                text: format!("result {}", source.name()),
                source,
                clear_generation: Some(0),
                ends: None,
            },
            open: true,
            unread: false,
            context: Context::Open,
        };
        give(&actors.host, "s", &id, &command).await;
        let row = actors
            .host
            .ledger()
            .read(|db| rows::notice(db, "s", &id))
            .unwrap();
        let view = state(&actors.host, "s");
        if row.is_some()
            || text(&actors, &id).is_some()
            || view.queue.iter().any(|item| item.id == id)
            || view.sent.is_some()
        {
            accepted.push(id);
        }
    }
    actors.end(End::Release).await;
    assert!(accepted.is_empty(), "unexpected authority for {accepted:?}");
}
