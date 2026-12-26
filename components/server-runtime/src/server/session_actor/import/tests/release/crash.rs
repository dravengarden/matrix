//! Kill the writer in SQLite, at one-shot permission and on either side of
//! each commit. The next reader only has the two files in the test directory.
use std::{os::unix::process::ExitStatusExt as _, process::Stdio};

use super::*;

const DIRECTORY: &str = "MATRIX_TEST_RELEASE_DIRECTORY";

#[tokio::test]
async fn child() -> Result<()> {
    let Some(directory) = std::env::var_os(DIRECTORY) else {
        return Ok(());
    };
    let mut desk = fixture().await;
    std::fs::write(
        Path::new(&directory).join("path"),
        desk.directory().to_str().unwrap(),
    )?;
    desk.moves().to_actor(S).await?;
    change(&mut desk, reload()).await?;
    faults::hit("after pin")?;
    let op = operation(&desk.host);
    attempt(&mut desk, &op).await?;
    faults::hit("after stop intent")?;
    report(&desk.host, &op, true)?;
    faults::hit("after refusal receipt")?;
    desk.host.deliver_due().await?;
    faults::hit("after refusal")?;
    undo(&mut desk, &op).await?;
    faults::hit("after undo")?;
    desk.moves().to_hub(S).await?;
    anyhow::bail!("missed crash point")
}

fn kill(dir: &Path, point: &str) -> Result<PathBuf> {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe()?)
        .args([&format!("{module}::child"), "--exact", "--nocapture"])
        .env(DIRECTORY, dir)
        .env("TMPDIR", dir)
        .env(faults::KILL_AT, point)
        .stdout(Stdio::null())
        .status()?;
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
    Ok(PathBuf::from(std::fs::read_to_string(dir.join("path"))?))
}

#[tokio::test]
async fn kill_at_each_move_pin_stop_answer_undo_and_return_boundary() -> Result<()> {
    for (point, moved, revision) in [
        ("after the session mark", false, 0),
        ("after the session commit", true, 0),
        ("inside binding 0", true, 0),
        ("after pin", true, 1),
        ("inside binding 1", true, 1),
        ("after stop intent", true, 2),
        ("inside stop permission", true, 2),
        ("after stop permission", true, 2),
        ("after refusal receipt", true, 2),
        ("inside binding 2", true, 2),
        ("after refusal", true, 3),
        ("inside binding 3", true, 3),
        ("after undo", true, 4),
        ("after the session export", true, 4),
        ("after the return mark", true, 4),
        ("after the return commit", false, 4),
    ] {
        let dir = tempfile::tempdir()?;
        let path = kill(dir.path(), point)?;
        let home = path.join("home");
        let main = store(&path).await;
        main.settle_session_marks(Some(home.clone()), None).await?;
        let owners = main.left_out_sessions().await?;
        assert_eq!(
            owners.get(S),
            moved.then_some(&LeftOut::Moved { generation: 1 }),
            "{point}"
        );

        let host = open(&home).await?;
        let actor = SessionActor::new(host.cas().clone()).with_releases(Arc::new(Fixture));
        let host = host.with_rust_actor(actor);
        assert_eq!(
            host.scalar("SELECT revision FROM core_session_fixture_binding"),
            revision,
            "{point}"
        );
        assert_eq!(
            host.scalar("SELECT count(*) FROM effects"),
            i64::from(revision >= 2),
            "{point}"
        );
        if moved {
            let current = view(&host);
            let pending = (1..4).contains(&revision);
            let expected = if pending { "new" } else { "old" };
            let binding = &current.stored.binding;
            assert_eq!(binding.release.digest.as_deref(), Some(expected), "{point}");
            assert_eq!(binding.reload_rollback.is_some(), pending, "{point}");
            let state = load(host.actor_state("session:sess-1", SCOPE)?)?;
            assert_eq!(state.status == RuleStatus::Starting, pending, "{point}");
            if revision == 2 {
                let stop = format!("{}/stop", operation(&host));
                let effect = host.effect(AUTH, &stop)?;
                assert_eq!(effect.class, EffectClass::Unverifiable);
                if point == "inside stop permission" {
                    assert!(!effect.may_have_sent);
                    assert_eq!(effect.attempt.attempt_generation, 0);
                }
                if point == "after stop permission" {
                    assert!(effect.may_have_sent);
                    assert_eq!(
                        effect.execution,
                        crate::actor_ledger::ExecutionState::Abandoned
                    );
                    let attempt = effect.attempt;
                    assert!(
                        host.ledger()
                            .write(WriteClass::Control, move |home| home
                                .start_attempt(&attempt))
                            .is_err()
                    );
                }
            }
        }
        host.shutdown().await?;
    }
    Ok(())
}
