//! Finds file names inside one session checkout. The Machine starts it with a
//! private socket and its own directories; it never returns file contents.
mod search;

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

const REQUEST_BYTES: u64 = 16 * 1024;
const PARALLEL: usize = 4;
const PEER_PATIENCE: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    root: PathBuf,
    #[serde(rename = "type")]
    operation: Operation,
    query: String,
    limit: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Search,
}

fn main() -> Result<()> {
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
            let _ = converse(&stream, &roots, busy);
            open.fetch_sub(1, Ordering::Relaxed);
        });
    }
    Ok(())
}

fn converse(mut stream: &UnixStream, roots: &[PathBuf], busy: bool) -> Result<()> {
    stream.set_read_timeout(Some(PEER_PATIENCE))?;
    stream.set_write_timeout(Some(PEER_PATIENCE))?;
    let mut line = String::new();
    BufReader::new(stream.take(REQUEST_BYTES)).read_line(&mut line)?;
    let answer = if busy {
        Err(anyhow::anyhow!("too many file searches"))
    } else {
        answer(&line, roots)
    };
    let answer = match answer {
        Ok(value) => json!({"ok": true, "value": value}),
        Err(error) => json!({"ok": false, "error": error.to_string()}),
    };
    writeln!(stream, "{answer}")?;
    Ok(())
}

fn answer(line: &str, roots: &[PathBuf]) -> Result<Value> {
    let Request {
        root,
        operation: Operation::Search,
        query,
        limit,
    } = serde_json::from_str(line).context("not a file search")?;
    checkout(&root, roots)?;
    Ok(json!({"type": "search", "value": search::search(&root, &query, limit.clamp(1, 100))}))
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
        }
        for line in [
            json!({"root": trees.join("one"), "type": "file", "path": "main.rs"}).to_string(),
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
