//! Stop only the child test process, at the Store's existing commit boundaries.
use std::os::unix::process::ExitStatusExt as _;

use super::*;
use crate::store::preferences::faults::KILL_AT;

const ROOT: &str = "MATRIX_TEST_PROVIDER_MOVE_DIR";
const PROVIDER: &str = "MATRIX_TEST_PROVIDER_MOVE_NAME";
const CASES: &[Candidate] = &[
    Candidate::Antigravity,
    Candidate::PiOpenAi,
    Candidate::PiGemini,
    Candidate::PiDeepSeek,
    Candidate::DeepSeekHarness,
];

#[tokio::test]
#[ignore = "runs in a child with an injected crash"]
async fn child() {
    let parent = PathBuf::from(std::env::var_os(ROOT).unwrap());
    let name = std::env::var(PROVIDER).unwrap();
    let candidate = *CASES.iter().find(|one| one.name() == name).unwrap();
    let dir = tempfile::tempdir_in(&parent).unwrap();
    let desk = prepare(dir, candidate).await;
    let copy = desk.directory().join("older");
    std::fs::create_dir(&copy).unwrap();
    let path = copy
        .join("main.sqlite")
        .display()
        .to_string()
        .replace('\'', "''");
    desk.sql(&format!("VACUUM INTO '{path}'")).await;
    take(&desk, candidate).await;
    desk.moves().to_hub(S).await.unwrap();
    panic!("the requested crash point was not reached");
}

async fn check(dir: &Path, candidate: Candidate, actor: bool) {
    let home = dir.join("home");
    let main = store(dir).await;
    main.locate_transcripts(home.clone()).await.unwrap();
    main.settle_transcript_marks().await.unwrap();
    main.settle_session_marks(Some(home.clone()), None)
        .await
        .unwrap();
    let left = main.left_out_sessions().await.unwrap();
    let expected = actor.then_some(LeftOut::Moved { generation: 1 });
    assert_eq!(left.get(S), expected.as_ref());
    assert_eq!(main.every_session_held(), None);
    let stored = main.stored_session(S).await.unwrap().unwrap();
    assert_eq!(stored.providers, [candidate.name()]);
    assert_eq!(stored.columns["agent_session_id"], NATIVE);
    assert!(main.transcript_moved(S).await.unwrap());
    let host = open(&home).await.unwrap();
    let owner = host.ledger().read(|db| rows::generation(db, S)).unwrap();
    assert_eq!(owner, actor.then_some(1));
    if actor {
        let state = load(host.actor_state(&format!("session:{S}"), SCOPE).unwrap()).unwrap();
        assert!(state.paused);
        assert!(
            state
                .restart
                .is_some_and(|restart| restart.held && !restart.started)
        );
        assert_eq!((state.queue.len(), state.drafts.len()), (3, 5));
        // This copy really predates the fence. Without its mark it must not
        // restore the stale queue beside an actor, even on the second start.
        let old = store(&dir.join("older")).await;
        for _ in 0..2 {
            old.settle_session_marks(Some(home.clone()), None)
                .await
                .unwrap();
            let held = old.left_out_sessions().await.unwrap();
            assert!(matches!(held.get(S), Some(LeftOut::Unavailable(_))));
        }
    } else {
        assert_eq!(stored.queue().unwrap().len(), 3);
        assert_eq!(stored.drafts().unwrap().len(), 5);
    }
}

#[tokio::test]
async fn only_the_committed_owner_recovers() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for &candidate in CASES {
        for (point, actor) in [
            ("after the session mark", false),
            ("after the session commit", true),
            ("after the session export", true),
            ("after the return mark", true),
            ("after the return commit", false),
        ] {
            let root = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&format!("{module}::child"), "--exact", "--ignored"])
                .env(ROOT, root.path())
                .env(PROVIDER, candidate.name())
                .env(KILL_AT, point)
                .status()
                .unwrap();
            assert_eq!(status.signal(), Some(9), "{candidate:?} {point}: {status}");
            let dir = std::fs::read_dir(root.path())
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            check(&dir, candidate, actor).await;
        }
    }
}
