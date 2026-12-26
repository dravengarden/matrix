use super::{
    tests::{fixture, sample},
    *,
};
use std::{
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn setup(dir: &Path) -> Result<(Profile, SigningKey)> {
    let profile = sample(dir.to_owned());
    use rand::RngCore as _;
    let mut seed = [0; SEED_LEN];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    let key = SigningKey::from_seed(&seed);
    fs::write(dir.join("release.pub"), key.public_key())?;
    let binary = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("workerd"))
        .find(|p| p.is_file())
        .unwrap();
    std::os::unix::fs::symlink(binary, dir.join("workerd"))?;
    let base = profile.sign_for_gate(&key, 1, &fixture(&profile, 1))?.0;
    profile.command("init", Some(0), &serde_json::to_vec(&base)?[..])?;
    Ok((profile, key))
}

fn entries(dir: &Path, ext: &str) -> Result<Vec<Value>> {
    let mut rows = vec![];
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|v| v == ext) {
            rows.push(serde_json::from_slice(&fs::read(path)?)?);
        }
    }
    Ok(rows)
}

#[test]
fn view_release_keeps_every_selection_and_refusal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let (p, key) = setup(path)?;
    let second = p.sign_for_gate(&key, 2, &fixture(&p, 2))?.0;
    let bytes = serde_json::to_vec(&second)?;
    for tip in [Some("b".repeat(40)), None] {
        assert!(
            p.logged(
                "switch",
                Some(1),
                "fresh main",
                &bytes[..],
                || tip.context("offline"),
                |_| {}
            )
            .is_err()
        );
    }
    let mut bad = second.clone();
    bad.signature.clear();
    assert!(
        p.command("switch", Some(1), &serde_json::to_vec(&bad)?[..])
            .is_err()
    );
    assert!(p.command("switch", Some(0), &bytes[..]).is_err());
    let mut unavailable = p.clone();
    unavailable.workerd = path.join("absent");
    assert!(unavailable.command("switch", Some(1), &bytes[..]).is_err());
    p.command("switch", Some(1), &bytes[..])?;
    let third = p.sign_for_gate(&key, 3, &fixture(&p, 3))?.0;
    p.command("switch", Some(2), &serde_json::to_vec(&third)?[..])?;
    for (action, generation, number) in [("rollback", 3, 2), ("baseline", 4, 1)] {
        let receipt = p.logged(
            action,
            Some(generation),
            "restore",
            std::io::empty(),
            || panic!("offline restoration"),
            |_| {},
        )?;
        assert_eq!(receipt["number"], number);
    }
    let rows = entries(path, "outcome")?;
    assert_eq!(rows.len(), 10);
    assert_eq!(entries(path, "intent")?.len(), 10);
    assert_eq!(rows.iter().filter(|v| v["outcome"] == "refused").count(), 5);
    let last = rows.iter().find(|v| v["action"] == "baseline").unwrap();
    assert_eq!(
        last["previous"]["artifact"],
        hex_sha256(second.artifact.as_bytes())
    );
    assert_eq!(last["previous"]["claims"]["number"], 2);
    assert_eq!(last["candidate"]["commit"], "a".repeat(40));
    assert_eq!(last["candidate"]["calls"], json!(["first", "second"]));
    assert_eq!(last["reason"], "restore");
    assert!(last["uid"].is_number() && last["finished_ms"].is_number());
    assert!(
        entries(path, "candidate")?
            .iter()
            .any(|v| v["release"]["signature"] == third.signature)
    );
    Ok(())
}

#[test]
fn view_release_audit_child() -> Result<()> {
    if !Path::new("stop-step").exists() {
        return Ok(());
    }
    let stop = fs::read_to_string("stop-step")?;
    let p = sample(std::env::current_dir()?);
    p.logged(
        "switch",
        Some(1),
        "crash",
        fs::File::open("candidate")?,
        || Ok("a".repeat(40)),
        |s| {
            if format!("{s:?}") == stop {
                fs::write("paused", b"").unwrap();
                thread::sleep(Duration::from_secs(30));
            }
        },
    )?;
    anyhow::bail!("missed crash point")
}

#[test]
fn view_release_audit_unfinished_at_every_publication_step() -> Result<()> {
    use journal::Step::*;
    for step in [
        Verified, Prepared, Created, Written, Synced, Renamed, Durable, Published,
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let (p, key) = setup(dir)?;
        fs::write(
            dir.join("candidate"),
            serde_json::to_vec(&p.sign_for_gate(&key, 2, &fixture(&p, 2))?.0)?,
        )?;
        fs::write(dir.join("stop-step"), format!("{step:?}"))?;
        let mut child = Command::new(std::env::current_exe()?)
            .arg("view_release_audit_child")
            .current_dir(dir)
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while !dir.join("paused").exists() {
            if let Some(status) = child.try_wait()? {
                anyhow::bail!("missed {step:?}: {status}")
            }
            if Instant::now() > deadline {
                child.kill()?;
                child.wait()?;
                anyhow::bail!("timeout at {step:?}")
            }
            thread::sleep(Duration::from_millis(5));
        }
        child.kill()?;
        child.wait()?;
        let attempts = entries(dir, "intent")?;
        let interrupted = attempts.iter().find(|a| a["reason"] == "crash").unwrap();
        let id = &interrupted["id"];
        assert!(
            entries(dir, "candidate")?
                .iter()
                .any(|r| r["attempt"]["id"] == *id)
        );
        assert!(entries(dir, "outcome")?.iter().all(|r| r["id"] != *id));
        let (r, _) = journal::Journal::snapshot(&dir.join("home"))?;
        assert_eq!(
            r.generation,
            if matches!(step, Renamed | Durable | Published) {
                2
            } else {
                1
            }
        );
    }
    Ok(())
}

#[test]
fn signer_review_4_init_and_switch_require_exact_issuance() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (profile, key) = setup(dir.path())?;
    let built = fixture(&profile, 2);
    let valid = profile.sign_for_gate(&key, 2, &built)?.0;
    let unrecorded = profile
        .sign_reviewed(
            &key,
            2,
            &built,
            ["first".into(), "second".into()],
            |_, _| Ok(()),
        )?
        .0;
    let policy = profile.installed()?;
    profile.authorized(&policy.verify(&valid)?.claims)?;
    assert!(
        profile
            .authorized(&policy.verify(&unrecorded)?.claims)
            .is_err()
    );
    let bytes = serde_json::to_vec(&unrecorded)?;
    for (action, generation) in [("init", 0), ("switch", 1)] {
        let error = profile
            .command(action, Some(generation), &bytes[..])
            .unwrap_err();
        assert!(
            error.to_string().contains("no Controller authorization"),
            "{error:#}"
        );
    }
    profile.command("switch", Some(1), &serde_json::to_vec(&valid)?[..])?;
    Ok(())
}
