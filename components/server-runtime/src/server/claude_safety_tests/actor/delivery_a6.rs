//! The Machine counts actual frames, including any repeat after a reopen.
use super::{
    evidence::{listen, settle, shown, text},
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

async fn after_exit(notice: bool) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let machine = Machine::default();
    let actors = begin(path, &machine, true).await;
    let (id, body, command) = if notice {
        (NOTICE, format!("text of {NOTICE}"), tell(NOTICE))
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
    after_exit(true).await;
}

#[tokio::test]
async fn delivery_a6_prompt_ack_without_echo_survives_two_opens() {
    after_exit(false).await;
}
