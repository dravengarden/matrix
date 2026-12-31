//! Shows one session checkout: finds file names, lists a directory and reads a
//! file or a change. The Machine starts it with a private socket and its own directories.
//! Selection review can add unreferenced objects, never change a checkout.
//! Project checks and read programs of agents require a separate, explicit
//! request from the resident.
mod changes;
mod checks;
mod git;
mod history;
mod place;
mod programs;
mod search;
mod selection;
mod view;

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

const REQUEST_BYTES: usize = 16 * 1024;
/// A program with its SDK, or one answer of 256 KiB for it.
const PROGRAM_BYTES: u64 = 1024 * 1024;
const PARALLEL: usize = 8;
const PEER_PATIENCE: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Checks {
        root: PathBuf,
        session: String,
        action: checks::Action,
    },
    Search {
        root: PathBuf,
        query: String,
        limit: usize,
    },
    Tree {
        root: PathBuf,
        path: String,
    },
    File {
        root: PathBuf,
        path: String,
        offset: usize,
        revision: Option<String>,
    },
    Changes {
        root: PathBuf,
        base: bool,
    },
    Selection {
        root: PathBuf,
        source: String,
        path: String,
        base: Option<String>,
    },
    FileBlob {
        root: PathBuf,
        path: String,
    },
    Log {
        root: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        worktrees: Vec<String>,
    },
    Commit {
        root: PathBuf,
        oid: String,
    },
    Patch {
        root: PathBuf,
        oid: String,
        path: String,
    },
    Diff {
        root: PathBuf,
        path: String,
        old: Option<String>,
        base: bool,
        context: u32,
        whitespace: bool,
    },
}

fn main() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-unit")) {
        return checks::unit();
    }
    let (socket, roots) = arguments(std::env::args_os().skip(1).map(PathBuf::from))?;
    match std::fs::remove_file(&socket) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    serve(&UnixListener::bind(&socket)?, &Arc::from(roots))
}

fn arguments(mut given: impl Iterator<Item = PathBuf>) -> Result<(PathBuf, Vec<PathBuf>)> {
    let (mut socket, mut roots) = (None, Vec::new());
    while let Some(name) = given.next() {
        let value = given.next().context("an option needs a value")?;
        match name.to_str() {
            Some("--socket") => socket = Some(value),
            Some("--workspace") => roots.push(value),
            _ => bail!("unknown option"),
        }
    }
    ensure!(!roots.is_empty(), "at least one directory is needed");
    Ok((socket.context("a socket is needed")?, roots))
}

fn serve(listener: &UnixListener, roots: &Arc<[PathBuf]>) -> Result<()> {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let (stream, roots, open) = (stream?, roots.clone(), open.clone());
        let busy = open.fetch_add(1, Ordering::Relaxed) >= PARALLEL;
        std::thread::spawn(move || {
            // A peer that went away needs no answer.
            let _ = converse(&stream, &roots, busy, &open);
            open.fetch_sub(1, Ordering::Relaxed);
        });
    }
    Ok(())
}

fn converse(
    mut stream: &UnixStream,
    roots: &[PathBuf],
    busy: bool,
    open: &AtomicUsize,
) -> Result<()> {
    stream.set_read_timeout(Some(PEER_PATIENCE))?;
    stream.set_write_timeout(Some(PEER_PATIENCE))?;
    let mut line = String::new();
    BufReader::new(stream.take(PROGRAM_BYTES)).read_line(&mut line)?;
    let program = programs::requested(&line);
    let answer = if let Some((session, step)) = program {
        // A waiting program must not take the place of a file view.
        open.fetch_sub(1, Ordering::Relaxed);
        let answer = programs::handle(stream, &session, step);
        open.fetch_add(1, Ordering::Relaxed);
        answer
    } else if line.len() > REQUEST_BYTES {
        Err(anyhow::anyhow!("not a file search"))
    } else if busy {
        Err(anyhow::anyhow!("too many file searches"))
    } else {
        answer(&line, roots, stream)
    };
    let answer = match answer {
        Ok(value) => json!({"ok": true, "value": value}),
        Err(error) => json!({"ok": false, "error": error.to_string()}),
    };
    writeln!(stream, "{answer}")?;
    Ok(())
}

fn answer(line: &str, roots: &[PathBuf], stream: &UnixStream) -> Result<Value> {
    let request = serde_json::from_str(line).context("not a file search")?;
    let (Request::Checks { root, .. }
    | Request::Search { root, .. }
    | Request::Tree { root, .. }
    | Request::File { root, .. }
    | Request::Changes { root, .. }
    | Request::Selection { root, .. }
    | Request::FileBlob { root, .. }
    | Request::Log { root, .. }
    | Request::Commit { root, .. }
    | Request::Patch { root, .. }
    | Request::Diff { root, .. }) = &request;
    checkout(root, roots)?;
    Ok(match &request {
        Request::Checks {
            session, action, ..
        } => checks::handle(stream, root, session, action)?,
        Request::Search { query, limit, .. } => {
            json!({"type": "search", "value": search::search(root, query, (*limit).clamp(1, 100))})
        }
        Request::Tree { path, .. } => view::tree(root, path)?,
        Request::File {
            path,
            offset,
            revision,
            ..
        } => view::file(root, path, *offset, revision.as_deref())?,
        Request::Selection {
            source, path, base, ..
        } => selection::capture(root, roots, source, path, base.as_deref())?,
        Request::FileBlob { path, .. } => selection::blob(root, roots, path)?,
        Request::Log {
            after, worktrees, ..
        } => history::snapshot(root, roots, after.as_deref(), worktrees)?,
        Request::Commit { oid, .. } => history::commit(root, roots, oid)?,
        Request::Patch { oid, path, .. } => history::patch(root, roots, oid, path)?,
        Request::Changes { base, .. } => changes::changes(root, roots, *base)?,
        Request::Diff {
            path,
            old,
            base,
            context,
            whitespace,
            ..
        } => {
            let wanted = changes::Wanted {
                path,
                old: old.as_deref(),
                base: *base,
                context: *context,
                whitespace: *whitespace,
            };
            changes::diff(root, roots, &wanted)?
        }
    })
}

/// The checkout is named by its real path, strictly below a given directory.
fn checkout(root: &Path, roots: &[PathBuf]) -> Result<()> {
    let real = root.canonicalize().context("the checkout is not there")?;
    let below = roots
        .iter()
        .filter_map(|given| given.canonicalize().ok())
        .any(|given| real != given && real.starts_with(&given));
    ensure!(
        real.as_os_str() == root.as_os_str() && real.is_dir() && below,
        "not a session checkout"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(socket: &Path, line: &str) -> Value {
        let mut stream = UnixStream::connect(socket).unwrap();
        writeln!(stream, "{line}").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    }

    #[test]
    fn answers_only_searches_of_a_real_checkout_below_a_given_directory() {
        let place = tempfile::tempdir().unwrap();
        let place = place.path().canonicalize().unwrap();
        let trees = place.join("trees");
        std::fs::create_dir_all(trees.join("one")).unwrap();
        std::fs::create_dir_all(place.join("other")).unwrap();
        std::fs::write(trees.join("one/main.rs"), "").unwrap();
        std::fs::write(place.join("other/private.rs"), "").unwrap();
        std::os::unix::fs::symlink(place.join("other"), trees.join("linked")).unwrap();
        let socket = place.join("files.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let roots = Arc::from([trees.clone()]);
        std::thread::spawn(move || serve(&listener, &roots));

        let search = |root: &Path| {
            ask(
                &socket,
                &json!({"root": root, "type": "search", "query": "", "limit": 20}).to_string(),
            )
        };
        assert_eq!(
            search(&trees.join("one")),
            json!({"ok": true, "value": {"type": "search", "value": ["main.rs"]}})
        );
        for root in [
            trees.clone(),
            trees.join("linked"),
            trees.join("../other"),
            trees.join("one/../one"),
            trees.join("absent"),
            trees.join("one/main.rs"),
            place.join("other"),
            PathBuf::from("one"),
        ] {
            assert_eq!(search(&root)["ok"], false, "{}", root.display());
            for request in [
                json!({"root": root, "type": "tree", "path": ""}),
                json!({"root": root, "type": "file", "path": "main.rs", "offset": 0}),
            ] {
                assert_eq!(ask(&socket, &request.to_string())["ok"], false);
            }
        }
        for line in [
            json!({"root": trees.join("one"), "type": "write", "path": "main.rs"}).to_string(),
            json!({"root": trees.join("one"), "type": "tree", "path": "", "all": true}).to_string(),
            "nonsense".to_owned(),
        ] {
            assert_eq!(
                ask(&socket, &line),
                json!({"ok": false, "error": "not a file search"})
            );
        }
    }

    #[test]
    fn needs_a_socket_and_a_directory() {
        let parse = |given: &[&str]| arguments(given.iter().map(PathBuf::from));
        assert!(parse(&["--socket", "/s", "--workspace", "/w"]).is_ok());
        assert!(parse(&["--socket", "/s"]).is_err());
        assert!(parse(&["--workspace", "/w"]).is_err());
        assert!(parse(&["--socket"]).is_err());
        assert!(parse(&["--other", "/w"]).is_err());
    }
}
