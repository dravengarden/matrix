//! What both sides had before a person has chosen one, in a file for each choice.
//!
//! The files are beside the ledger, in no backup, and only for a person to read. The purge
//! of a session removes its rows from them too, and each file goes after [`KEPT_MS`]. One
//! that nobody can read, or without any time, is perhaps all that is left of a side. It
//! stays, with whatever sessions it has, and each pass reports it until a person acts.
//! Copies of the account registry, the supply and Portolan do not expire.
use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead as _, BufReader, BufWriter, ErrorKind, Write as _},
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, anyhow};
use serde_json::Value;

/// A file stays until then, or until a person removes it.
const BEFORE: &str = "before-choices";
/// 30 days, like the Trash.
const KEPT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// When a file goes, in the file. An earlier release wrote only `at_ms`.
const UNTIL: &str = "until_ms";
/// Of a file that is being written. Nothing refers to it, so a crash can leave it.
const NEW: &str = "new";
/// Far longer than any write. Then one with that name is left from a crash.
const LEFT_AFTER: Duration = Duration::from_hours(24);

fn sync(directory: &Path) -> Result<()> {
    Ok(fs::File::open(directory)?.sync_all()?)
}

/// The whole file gets its name at once, so nobody ever finds half of one there.
fn store(path: &Path, copy: &Value, replace: bool) -> Result<()> {
    let directory = path.parent().context("a file without a directory")?;
    // Only its owner can read it, and a failure removes it.
    let mut new = tempfile::Builder::new()
        .suffix(&format!(".{NEW}"))
        .tempfile_in(directory)?;
    new.write_all(&serde_json::to_vec(copy)?)?;
    new.as_file().sync_all()?;
    #[cfg(any(test, feature = "test-support"))]
    super::faults::hit("before a copy has its name")?;
    if replace {
        new.persist(path)?;
    } else {
        new.persist_noclobber(path)?;
    }
    sync(directory)
}

/// Keep `copy` for a while. Its `at_ms` says since when.
pub(in crate::store) fn write_copy(home: &Path, domain: &str, mut copy: Value) -> Result<PathBuf> {
    let directory = home.join(BEFORE);
    match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error.into()),
        _ => {}
    }
    let at_ms = copy["at_ms"].as_i64().context("a copy without its time")?;
    // A choice or a return can leave the only copy of a registry operation or
    // of a frozen collection here. Keep it until explicit removal. Session
    // purges still apply.
    copy[UNTIL] = if matches!(domain, "account_registry" | "supply" | "portolan") {
        i64::MAX
    } else {
        at_ms.saturating_add(KEPT_MS)
    }
    .into();
    let path = directory.join(format!("{domain}-{}.json", uuid::Uuid::new_v4()));
    store(&path, &copy, false)?;
    sync(home)?;
    Ok(path)
}

/// Publish a small manifest together with the files for both sides.
/// A failed write cannot leave a manifest pointing to partial files.
pub(in crate::store) fn archive_copy(
    home: &Path,
    mut copy: Value,
    fill: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let directory = home.join(BEFORE);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)?;
    let domain = copy["domain"]
        .as_str()
        .context("missing archive domain")?
        .to_owned();
    anyhow::ensure!(
        matches!(domain.as_str(), "widgets" | "images"),
        "unknown archive domain"
    );
    let staged = tempfile::Builder::new()
        .prefix(".archive-")
        .suffix(&format!(".{NEW}"))
        .tempdir_in(&directory)?;
    let lease = fs::File::open(staged.path())?;
    lease.lock()?;
    fill(staged.path())?;
    let at = copy["at_ms"].as_i64().context("a copy without its time")?;
    copy[UNTIL] = at.saturating_add(KEPT_MS).into();
    let manifest = staged.path().join("choice.json");
    let mut choice = fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&manifest)?;
    serde_json::to_writer(&mut choice, &copy)?;
    choice.sync_all()?;
    lease.sync_all()?;
    let path = directory.join(format!("{domain}-{}", uuid::Uuid::new_v4()));
    fs::rename(staged.path(), &path)?;
    sync(&directory)?;
    sync(home)?;
    Ok(path.join("choice.json"))
}

// Widget archives contain one complete row per line. The session column owns
// the row. Never treat arbitrary words inside a document as session IDs.
fn visit_widgets(path: &Path, mut visit: impl FnMut(&str, &str) -> Result<()>) -> Result<()> {
    for line in BufReader::new(fs::File::open(path)?).lines() {
        let line = line?;
        let row: Value = serde_json::from_str(&line)?;
        let session = row
            .as_object()
            .filter(|fields| fields.len() == 1)
            .and_then(|fields| fields.values().next())
            .and_then(|record| record["session_id"].as_str())
            .context("widget row without a session")?;
        visit(session, &line)?;
    }
    Ok(())
}

fn forget_widgets(path: &Path, gone: &BTreeSet<String>) -> Result<()> {
    let directory = path.parent().context("no choice directory")?;
    let before = directory.parent().context("no copy directory")?;
    let mut new = tempfile::Builder::new()
        .suffix(&format!(".{NEW}"))
        .tempfile_in(before)?;
    {
        let mut output = BufWriter::new(&mut new);
        visit_widgets(path, |session, line| {
            if !gone.contains(session) {
                writeln!(output, "{line}")?;
            }
            Ok(())
        })?;
        output.flush()?;
    }
    new.as_file().sync_all()?;
    new.persist(path)?;
    sync(before)?;
    sync(directory)
}

fn end_archive(path: &Path, domain: &str, now_ms: i64, stay: &mut Vec<Words>) -> Result<()> {
    let copy = read(&path.join("choice.json"))?.context("missing archive manifest")?;
    anyhow::ensure!(copy["domain"] == domain, "wrong archive manifest");
    if copy[UNTIL].as_i64().context("archive without expiry")? <= now_ms {
        fs::remove_dir_all(path)?;
    } else if domain == "widgets" {
        for side in ["main.jsonl", "home.jsonl"] {
            let file = path.join(side);
            let mut sessions = BTreeSet::new();
            visit_widgets(&file, |session, _| {
                sessions.insert(session.to_owned());
                Ok(())
            })?;
            stay.push((file, sessions));
        }
    }
    Ok(())
}

/// The parts of a text that can be an ID.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|letter: char| !(letter.is_alphanumeric() || letter == '-' || letter == '_'))
        .filter(|word| !word.is_empty())
}

fn collect(value: &Value, found: &mut BTreeSet<String>) {
    let mut add = |text: &str| found.extend(words(text).map(str::to_owned));
    match value {
        Value::String(text) => add(text),
        Value::Array(all) => all.iter().for_each(|one| collect(one, found)),
        Value::Object(all) => {
            for (key, one) in all {
                found.extend(words(key).map(str::to_owned));
                collect(one, found);
            }
        }
        _ => {}
    }
}

/// Remove what names one of the sessions: a row that does so itself, an entry with such a
/// key, an element of a list. `false` when the whole value is about one.
fn take_out(value: &mut Value, gone: &BTreeSet<String>) -> bool {
    match value {
        Value::String(text) => !words(text).any(|word| gone.contains(word)),
        Value::Array(all) => {
            // Its own columns first. A row does not stay without one of them.
            let mut own = all.iter_mut().filter(|one| one.is_string());
            if !own.all(|one| take_out(one, gone)) {
                return false;
            }
            all.retain_mut(|one| take_out(one, gone));
            true
        }
        Value::Object(all) => {
            all.retain(|key, _| !words(key).any(|word| gone.contains(word)));
            all.values_mut().all(|one| {
                if let Value::Array(all) = one {
                    all.retain_mut(|one| take_out(one, gone));
                    return true;
                }
                take_out(one, gone)
            })
        }
        _ => true,
    }
}

fn read(path: &Path) -> Result<Option<Value>> {
    match fs::read(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        text => Ok(Some(serde_json::from_slice(&text?)?)),
    }
}

/// A file, and the words in it that can be a session.
type Words = (PathBuf, BTreeSet<String>);

fn end(copy: &Value) -> Option<i64> {
    let since = || copy["at_ms"].as_i64()?.checked_add(KEPT_MS);
    copy[UNTIL].as_i64().or_else(since)
}

/// Remove the file if its time is over. Otherwise the words, and whether it has a time.
fn end_copy(path: &Path, now_ms: i64) -> Result<Option<(BTreeSet<String>, bool)>> {
    let Some(copy) = read(path)? else {
        return Ok(None);
    };
    let end = end(&copy);
    if end.is_some_and(|end| end <= now_ms) {
        fs::remove_file(path)?;
        return Ok(None);
    }
    let mut found = BTreeSet::new();
    collect(&copy, &mut found);
    // Without a time it stays, but a purged session still leaves it.
    Ok(Some((found, end.is_some())))
}

/// Remove what a crash has left of a file, and nothing that is being written.
fn end_new(path: &Path, now_ms: i64) -> Result<()> {
    let written = match fs::metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        file => file?.modified()?,
    };
    let written = written.duration_since(UNIX_EPOCH).unwrap_or_default();
    let now = Duration::from_millis(u64::try_from(now_ms).unwrap_or_default());
    if now.saturating_sub(written) >= LEFT_AFTER {
        if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(".archive-"))
            && path.symlink_metadata()?.is_dir()
        {
            let directory = fs::File::open(path)?;
            match directory.try_lock() {
                Ok(()) => fs::remove_dir_all(path)?,
                Err(fs::TryLockError::WouldBlock) => (),
                Err(error) => return Err(error.into()),
            }
        } else {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// The files whose time is over go, and the others are returned. So is the last error of
/// one that has no time, or that cannot be read or removed: it keeps no other file.
///
/// # Errors
/// When nobody can say which files there are.
pub(in crate::store) fn end_copies(
    home: &Path,
    now_ms: i64,
) -> Result<(Vec<Words>, Option<anyhow::Error>)> {
    let directory = home.join(BEFORE);
    let files = match fs::read_dir(&directory) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((Vec::new(), None)),
        files => files?,
    };
    let (mut stay, mut failed) = (Vec::new(), None);
    for file in files {
        let path = file?.path();
        let mut fails = |error: anyhow::Error| {
            failed = Some(error.context(format!("{} stays", path.display())));
        };
        if path.extension().is_some_and(|kind| kind == NEW) {
            end_new(&path, now_ms).unwrap_or_else(fails);
            continue;
        }
        if let Some((domain, id)) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.split_once('-'))
            && matches!(domain, "images" | "widgets")
            && uuid::Uuid::parse_str(id).is_ok()
            && path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        {
            if let Err(error) = end_archive(&path, domain, now_ms, &mut stay) {
                fails(error);
            }
            continue;
        }
        match end_copy(&path, now_ms) {
            Ok(Some((words, ends))) => {
                if !ends {
                    fails(anyhow!("nobody knows when it was written"));
                }
                stay.push((path, words));
            }
            Ok(None) => {}
            Err(error) => fails(error),
        }
    }
    sync(&directory)?;
    Ok((stay, failed))
}

/// Remove these sessions from the file. One that is about such a session goes.
///
/// # Errors
/// When the file cannot be changed. It is then as it was.
pub(in crate::store) fn forget_in_copy(path: &Path, gone: &BTreeSet<String>) -> Result<()> {
    if path.extension().is_some_and(|ext| ext == "jsonl")
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name.to_string_lossy().starts_with("widgets-"))
    {
        return forget_widgets(path, gone);
    }
    let Some(mut copy) = read(path)? else {
        return Ok(());
    };
    if take_out(&mut copy, gone) {
        return store(path, &copy, true);
    }
    fs::remove_file(path)?;
    sync(path.parent().context("a file without a directory")?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::preferences::faults::{failing_at, meanwhile_at};

    #[test]
    fn a_purged_session_leaves_every_file_and_each_file_has_an_end() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        assert!(end_copies(home, 0).unwrap().0.is_empty());
        let copy = json!({
            "at_ms": 5, "domain": "x",
            "main": {
                "rows": [["sess-1", 1], ["sess-2", 2], ["sess-10", 3]],
                "texts": [{"id": "a", "payload": "{\"of\":\"sess-1\"}"}, {"id": "b"}],
                "by_id": {"sess-1": 1, "sess-2": 2},
                "ids": ["sess-1", "sess-2"],
                "groups": [[["sess-1"], ["sess-2"]], [["sess-2"]]],
            },
            "home": [],
        });
        let path = write_copy(home, "x", copy).unwrap();
        let of_one = json!({"at_ms": 5, "session": "sess-1", "main": [], "home": [[1]]});
        let of_one = write_copy(home, "y", of_one).unwrap();
        let (found, failed) = end_copies(home, 5 + KEPT_MS - 1).unwrap();
        assert!(failed.is_none());
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|(_, words)| words.contains("sess-1")));

        let gone = BTreeSet::from(["sess-1".to_owned()]);
        for _ in 0..2 {
            forget_in_copy(&path, &gone).unwrap();
            forget_in_copy(&of_one, &gone).unwrap();
        }
        assert!(!of_one.exists());
        let left = read(&path).unwrap().unwrap();
        let expected = json!({
            "rows": [["sess-2", 2], ["sess-10", 3]],
            "texts": [{"id": "b"}],
            "by_id": {"sess-2": 2},
            "ids": ["sess-2"],
            "groups": [[["sess-2"]], [["sess-2"]]],
        });
        assert_eq!(left["main"], expected);
        assert_eq!(left["domain"], "x");

        assert!(end_copies(home, 5 + KEPT_MS).unwrap().0.is_empty());
        assert!(files(home).is_empty());
    }

    #[test]
    fn interrupted_archive_expires_only_after_the_writer_leaves() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let manifest = archive_copy(home, json!({"domain":"images","at_ms":5}), |dir| {
            fs::write(dir.join("partial"), b"bytes")?;
            assert!(end_copies(home, i64::MAX)?.1.is_none());
            assert!(dir.join("partial").exists());
            Ok(())
        })?;
        let left = home.join(BEFORE).join(".archive-abandoned.new");
        fs::rename(manifest.parent().unwrap(), &left)?;
        assert!(end_copies(home, i64::MAX)?.1.is_none());
        assert!(!left.exists());
        Ok(())
    }

    fn files(home: &Path) -> Vec<PathBuf> {
        let files = fs::read_dir(home.join(BEFORE)).unwrap();
        files.map(|file| file.unwrap().path()).collect()
    }

    fn now_ms() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    /// An earlier release wrote no end.
    #[test]
    fn a_copy_of_an_earlier_release_has_the_same_end() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let path = write_copy(home, "x", json!({"at_ms": 5, "main": ["sess-1"]})).unwrap();
        fs::write(&path, json!({"at_ms": 5, "main": ["sess-1"]}).to_string()).unwrap();
        let (found, failed) = end_copies(home, 5 + KEPT_MS - 1).unwrap();
        assert!(failed.is_none(), "{failed:?}");
        assert_eq!(found[0].0, path);
        let (found, failed) = end_copies(home, 5 + KEPT_MS).unwrap();
        assert!(found.is_empty() && failed.is_none());
        assert!(files(home).is_empty());
    }

    /// It is perhaps all that is left of one side.
    #[test]
    fn a_file_without_a_time_or_that_nobody_can_read_stays_and_is_reported() {
        for text in ["{\"at_ms\":5,\"main\":[\"sess-1", "", "\u{0}"] {
            let home = tempfile::tempdir().unwrap();
            let home = home.path();
            let path = write_copy(home, "x", json!({"at_ms": 5})).unwrap();
            fs::write(&path, text).unwrap();
            let (found, failed) = end_copies(home, i64::MAX).unwrap();
            assert!(found.is_empty());
            let failed = format!("{:#}", failed.unwrap());
            assert!(failed.contains(&path.display().to_string()), "{failed}");
            let gone = BTreeSet::from(["sess-1".to_owned()]);
            assert!(forget_in_copy(&path, &gone).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert_eq!(files(home), [path]);
        }

        // One that can be read loses a purged session, also without a time.
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let path = write_copy(home, "x", json!({"at_ms": 5})).unwrap();
        let text = json!({"main": [["sess-1"], ["sess-2"]]}).to_string();
        fs::write(&path, text).unwrap();
        let (found, failed) = end_copies(home, i64::MAX).unwrap();
        assert!(failed.is_some());
        assert!(found[0].1.contains("sess-1"));
        forget_in_copy(&path, &BTreeSet::from(["sess-1".to_owned()])).unwrap();
        assert_eq!(read(&path).unwrap().unwrap(), json!({"main": [["sess-2"]]}));
    }

    /// A purge looks at the files while a choice, or another purge, writes one.
    #[tokio::test]
    async fn no_pass_removes_a_file_that_is_being_written() {
        const POINT: &str = "before a copy has its name";
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let pass = |finds: usize| {
            let home = home.to_owned();
            move || {
                assert_eq!(files(&home).len(), finds + 1);
                let (found, failed) = end_copies(&home, now_ms()).unwrap();
                assert!(failed.is_none(), "{failed:?}");
                assert_eq!(found.len(), finds);
            }
        };
        let copy = json!({"at_ms": now_ms(), "main": [["sess-1"], ["sess-2"]]});
        let write = async { write_copy(home, "x", copy) };
        let path = meanwhile_at(POINT, pass(0), write).await.unwrap();
        assert_eq!(files(home), std::slice::from_ref(&path));
        let gone = BTreeSet::from(["sess-1".to_owned()]);
        let forget = async { forget_in_copy(&path, &gone) };
        meanwhile_at(POINT, pass(1), forget).await.unwrap();
        assert_eq!(files(home), std::slice::from_ref(&path));
        let left = read(&path).unwrap().unwrap();
        assert_eq!(left["main"], json!([["sess-2"]]));

        // A failure leaves the file as it was, and no other one.
        let gone = BTreeSet::from(["sess-2".to_owned()]);
        let forget = async { forget_in_copy(&path, &gone) };
        assert!(failing_at(POINT, forget).await.is_err());
        assert_eq!(read(&path).unwrap().unwrap(), left);
        assert_eq!(files(home), std::slice::from_ref(&path));

        // What a crash has left goes after a day, whatever is in it.
        let new = path.with_extension(NEW);
        fs::write(&new, "{\"main\":").unwrap();
        let day = i64::try_from(LEFT_AFTER.as_millis()).unwrap();
        for (now, stays) in [
            (now_ms() + day - 60_000, true),
            (now_ms() + day + 60_000, false),
        ] {
            let (found, failed) = end_copies(home, now).unwrap();
            assert!(failed.is_none(), "{failed:?}");
            assert_eq!(found.len(), 1);
            assert_eq!(new.exists(), stays);
        }
        // Nothing replaces a file with the name of a new one.
        assert!(store(&path, &json!({}), false).is_err());
        assert_eq!(read(&path).unwrap().unwrap(), left);
    }
}
