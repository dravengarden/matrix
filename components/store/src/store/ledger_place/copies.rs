//! What both sides had before a person has chosen one, in a file for each choice.
//!
//! The files are beside the ledger, in no backup, and only for a person to read. The purge
//! of a session removes its rows from them too, and each file goes after [`KEPT_MS`].
use std::{
    collections::BTreeSet,
    fs,
    io::{ErrorKind, Write as _},
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use serde_json::Value;

/// A file stays until then, or until a person removes it.
const BEFORE: &str = "before-choices";
/// 30 days, like the Trash.
const KEPT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// When a file goes, in the file.
const UNTIL: &str = "until_ms";

fn sync(directory: &Path) -> Result<()> {
    Ok(fs::File::open(directory)?.sync_all()?)
}

fn store(path: &Path, copy: &Value) -> Result<()> {
    let mut options = fs::File::options();
    let options = options.write(true).create_new(true).mode(0o600);
    let mut file = options.open(path)?;
    file.write_all(&serde_json::to_vec(copy)?)?;
    Ok(file.sync_all()?)
}

/// Keep `copy` for a while. Its `at_ms` says since when.
pub(in crate::store) fn write_copy(home: &Path, domain: &str, mut copy: Value) -> Result<PathBuf> {
    let directory = home.join(BEFORE);
    match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error.into()),
        _ => {}
    }
    let at_ms = copy["at_ms"].as_i64().context("a copy without its time")?;
    copy[UNTIL] = at_ms.saturating_add(KEPT_MS).into();
    let path = directory.join(format!("{domain}-{}.json", uuid::Uuid::new_v4()));
    store(&path, &copy)?;
    sync(&directory)?;
    sync(home)?;
    Ok(path)
}

/// Publish a small manifest together with both directories of image files.
/// A failed write cannot leave a manifest pointing to partial files.
pub(in crate::store) fn write_images(
    home: &Path,
    mut copy: Value,
    fill: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let directory = home.join(BEFORE);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)?;
    let staged = tempfile::Builder::new()
        .prefix(".images-")
        .tempdir_in(home)?;
    fill(staged.path())?;
    let at = copy["at_ms"].as_i64().context("a copy without its time")?;
    copy[UNTIL] = at.saturating_add(KEPT_MS).into();
    let manifest = staged.path().join("choice.json");
    let mut file = fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&manifest)?;
    serde_json::to_writer(&mut file, &copy)?;
    file.sync_all()?;
    sync(staged.path())?;
    let path = directory.join(format!("images-{}", uuid::Uuid::new_v4()));
    fs::rename(staged.path(), &path)?;
    sync(&directory)?;
    sync(home)?;
    Ok(path.join("choice.json"))
}

// Image names are content hashes, never session identifiers. Expiry only needs the manifest.
fn end_images(path: &Path, now_ms: i64) -> Result<()> {
    let copy = read(&path.join("choice.json"))?.context("missing image manifest")?;
    anyhow::ensure!(copy["domain"] == "images", "wrong image manifest");
    if copy[UNTIL].as_i64().context("image copy without expiry")? <= now_ms {
        fs::remove_dir_all(path)?;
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
        // One that cannot be read says nothing about its sessions.
        text => Ok(Some(serde_json::from_slice(&text?).unwrap_or_default())),
    }
}

/// A file, and the words in it that can be a session.
type Words = (PathBuf, BTreeSet<String>);

/// Remove the file if its time is over.
fn end_copy(path: &Path, now_ms: i64) -> Result<Option<BTreeSet<String>>> {
    let Some(copy) = read(path)? else {
        return Ok(None);
    };
    if copy[UNTIL].as_i64().is_none_or(|until| until <= now_ms) {
        fs::remove_file(path)?;
        return Ok(None);
    }
    let mut found = BTreeSet::new();
    collect(&copy, &mut found);
    Ok(Some(found))
}

/// The files whose time is over go, and the others are returned. So is the last error of
/// one that cannot be read or removed: it keeps no other file.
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
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("images-"))
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            && path.symlink_metadata()?.is_dir()
        {
            if let Err(error) = end_images(&path, now_ms) {
                failed = Some(error.context(format!("read {}", path.display())));
            }
            continue;
        }
        match end_copy(&path, now_ms) {
            Ok(Some(words)) => stay.push((path, words)),
            Ok(None) => {}
            Err(error) => failed = Some(error.context(format!("read {}", path.display()))),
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
    let directory = path.parent().context("a file without a directory")?;
    let Some(mut copy) = read(path)? else {
        return Ok(());
    };
    if take_out(&mut copy, gone) {
        // A crash can leave it. Half of one has no time, so the next pass removes it.
        let new = path.with_extension("new");
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        store(&new, &copy)?;
        fs::rename(&new, path)?;
    } else {
        fs::remove_file(path)?;
    }
    sync(directory)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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

        // What a crash has left, or nobody can read.
        fs::write(path.with_extension("new"), "{\"rows\":").unwrap();
        assert_eq!(end_copies(home, 5 + KEPT_MS - 1).unwrap().0.len(), 1);
        assert!(end_copies(home, 5 + KEPT_MS).unwrap().0.is_empty());
        assert!(fs::read_dir(home.join(BEFORE)).unwrap().next().is_none());
    }
}
