use super::*;
use std::fs;
use std::os::unix::fs::symlink;

#[test]
fn checks_are_bounded_and_bound_to_the_exact_declaration() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    for name in [".cowboy", ".matrix"] {
        fs::create_dir(dir.join(name))?
    }
    let legacy = dir.join(format::LEGACY_CONFIG_PATH);
    let first = dir.join(format::CONFIG_PATH);
    let config = |id: &str| {
        json!({"schemaVersion":1,"checks":[{"id":id,"format":"lines","argv":["tool"],"timeoutSeconds":9999}]}).to_string()
    };
    fs::write(&legacy, config("one"))?;
    let (declared, epoch) = declarations(dir)?;
    assert_eq!(declared[0].timeout().as_secs(), 1800);
    fs::write(&first, config("two"))?;
    assert!(declarations(dir).is_err());
    fs::remove_file(&legacy)?;
    assert_ne!(declarations(dir)?.1, epoch);
    fs::write(&first, vec![b' '; 262145])?;
    assert!(declarations(dir).is_err());
    fs::remove_file(&first)?;
    fs::write(&legacy, config("one"))?;
    symlink(&legacy, &first)?;
    assert!(declarations(dir).is_err());
    let (local, _) = UnixStream::pair()?;
    assert!(handle(&local, dir, "n-case", &Action::List).is_err());
    Ok(())
}

#[test]
fn a_retry_never_runs_again_and_a_lost_lease_cannot_be_revived() -> Result<()> {
    let mut book = Book::default();
    let key = ("n-a".into(), "operation".into());
    let start = Instant::now();
    assert!(
        book.reserve(&key, "lint", "epoch", "ticket", start)?
            .is_none()
    );
    assert!(!book.requests[&key].authorized);
    assert!(!book.renew(&key, "wrong", start));
    assert!(book.renew(&key, "ticket", start));
    assert!(!book.renew(&key, "ticket", start + LEASE));
    assert!(
        book.reserve(&key, "other", "epoch", "ticket", start)
            .is_err()
    );
    assert!(
        book.reserve(&key, "lint", "another", "ticket", start)
            .is_err()
    );
    let next = ("n-a".into(), "next".into());
    assert_eq!(
        book.reserve(&next, "lint", "epoch", "other", start)?
            .unwrap()["status"],
        "refused"
    );
    book.requests.get_mut(&key).unwrap().running = false;
    assert_eq!(
        book.reserve(&key, "lint", "epoch", "again", start)?
            .unwrap()["status"],
        "existing"
    );
    assert!(!book.renew(&key, "ticket", start));
    for n in 1..64 {
        let k = ("n-a".into(), n.to_string());
        assert!(
            book.reserve(&k, "lint", "epoch", "ticket", start)?
                .is_none()
        );
        book.requests.get_mut(&k).unwrap().running = false;
    }
    assert_eq!(
        book.reserve(&next, "lint", "epoch", "other", start)?
            .unwrap()["status"],
        "refused"
    );
    Ok(())
}

#[test]
fn diagnostics_match_the_review_page() {
    use format::{Format, Severity, parse};
    for (kind, line) in [
        (Format::Lines, "/work/a.ts:4:2: warning: sample"),
        (Format::Tsc, "a.ts(4,2): warning TS123: sample"),
        (
            Format::CargoJson,
            r#"{"reason":"compiler-message","message":{"message":"sample","level":"warning","spans":[{"is_primary":true,"file_name":"a.ts","line_start":4,"column_start":2}]}}"#,
        ),
    ] {
        let run = parse(kind, line, "", "/work");
        let d = &run.diagnostics[0];
        assert_eq!(
            (&*d.path, d.line, d.column, d.severity, &*d.message),
            ("a.ts", 4, 2, Severity::Warning, "sample")
        );
    }
    let run = parse(
        Format::Lines,
        &"file:4: error: sample\n".repeat(1001),
        "",
        "/work",
    );
    assert!(run.truncated);
    assert_eq!(run.diagnostics.len(), 1000);
}

#[test]
fn a_worker_cgroup_going_empty_ends_the_run() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("events");
    fs::write(&path, "populated 1\nfrozen 0\n")?;
    let mut handle = File::open(&path)?;
    assert!(runner::populated(&mut handle));
    fs::write(&path, "populated 0\nfrozen 0\n")?;
    fs::remove_file(&path)?;
    fs::write(&path, "populated 1\nfrozen 0\n")?;
    assert!(!runner::populated(&mut handle));
    Ok(())
}
