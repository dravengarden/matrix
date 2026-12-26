use super::*;
use journal::Step;
use std::{
    process::Command,
    thread,
    time::{Duration, Instant},
};

// The child receives only throwaway public material and signed fixture bytes.
// Parent SIGKILL bypasses all destructors, including cleanup of the staging file.
#[test]
fn child() -> Result<()> {
    if !Path::new("switch-fixture.json").exists() {
        return Ok(());
    }
    let (public, next, stop): (Vec<u8>, Option<Release>, String) =
        serde_json::from_slice(&fs::read("switch-fixture.json")?)?;
    let mut p = policy(&key());
    p.key = Arc::new(PublicKey::from_bytes(p.key.alg(), &public).unwrap());
    let mut home = Home::open(Path::new("view"), p, InMemory)?;
    let change = next.map_or(Change::Previous, Change::Forward);
    home.switch(change, |step| {
        if format!("{step:?}") == stop {
            fs::write("paused", b"").unwrap();
            thread::sleep(Duration::from_secs(30));
        }
    })?;
    panic!("missed crash point")
}

#[test]
fn kill_at_each_switch_and_rollback_step() -> Result<()> {
    use Step::*;
    let signer = key();
    for rollback in [false, true] {
        for step in [
            Verified, Prepared, Created, Written, Synced, Renamed, Durable, Published,
        ] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("view");
            let mut home = Home::create(&path, policy(&signer), InMemory, release(&signer, 1))?;
            home.switch(Change::Forward(release(&signer, 2)), |_| {})?;
            drop(home);
            let next = (!rollback).then(|| release(&signer, 3));
            fs::write(
                dir.path().join("switch-fixture.json"),
                serde_json::to_vec(&(signer.public_key().as_slice(), next, format!("{step:?}")))?,
            )?;
            let mut child = Command::new(std::env::current_exe()?)
                .args(["--exact", "pack_release::tests::crash::child"])
                .current_dir(dir.path())
                .spawn()?;
            let deadline = Instant::now() + Duration::from_secs(15);
            while !dir.path().join("paused").exists() {
                if let Some(status) = child.try_wait()? {
                    anyhow::bail!("missed {step:?}: {status}");
                }
                if Instant::now() > deadline {
                    child.kill()?;
                    child.wait()?;
                    anyhow::bail!("timeout at {step:?}");
                }
                thread::sleep(Duration::from_millis(5));
            }
            child.kill()?;
            assert!(!child.wait()?.success());
            let mut home = Home::open(&path, policy(&signer), InMemory)?;
            let committed = matches!(step, Renamed | Durable | Published);
            let number = match (committed, rollback) {
                (false, _) => 2,
                (true, false) => 3,
                (true, true) => 1,
            };
            assert_eq!(home.active.read()?.number, number);
            assert_eq!(
                home.active.read()?.generation,
                if committed { 3 } else { 2 }
            );
            assert_eq!(home.active.read()?.view, artifact(number)["module_source"]);
            let high = if committed && !rollback { 3 } else { 2 };
            assert!(
                home.switch(Change::Forward(release(&signer, high)), |_| {})
                    .is_err()
            );
            home.switch(Change::Forward(release(&signer, high + 1)), |_| {})?;
        }
    }
    Ok(())
}
