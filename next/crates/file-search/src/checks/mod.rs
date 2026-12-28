//! Receipts never expire during a reader lifetime. The epoch changes on restart
//! and on declaration edits. Old requests can therefore never start again.
mod format;
mod runner;
use anyhow::{Context, Result, ensure};
use format::Check;
pub(crate) use runner::unit;
use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::Path,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    List,
    Start {
        operation: String,
        check: String,
        epoch: String,
    },
    Renew {
        operation: String,
        ticket: String,
    },
}
const LEASE: Duration = Duration::from_secs(4);
type Key = (String, String);
struct Receipt {
    id: String,
    epoch: String,
    ticket: String,
    deadline: Instant,
    authorized: bool,
    running: bool,
}
#[derive(Default)]
struct Book {
    requests: BTreeMap<Key, Receipt>,
    latest: BTreeMap<Key, Value>,
}
static BOOK: LazyLock<Mutex<Book>> = LazyLock::new(Default::default);
static BOOT: LazyLock<String> = LazyLock::new(|| nonce().expect("check runner entropy"));
fn nonce() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("entropy unavailable"))?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn read(dir: &File, name: &str) -> Result<Option<Vec<u8>>> {
    let fd = match openat2(
        dir,
        name,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
    ) {
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        result => result?,
    };
    let file = File::from(fd);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1,
        "invalid declaration file"
    );
    let mut data = Vec::new();
    file.take(262145).read_to_end(&mut data)?;
    ensure!(data.len() <= 262144, "oversized declaration");
    Ok(Some(data))
}

fn declarations(root: &Path) -> Result<(Vec<Check>, String)> {
    let dir = File::from(openat2(
        rustix::fs::CWD,
        root,
        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?);
    let meta = dir.metadata()?;
    let [a, b] = format::CONFIG_PATHS;
    let first = read(&dir, a)?;
    let second = read(&dir, b)?;
    let (_, config) = format::select_config(first.as_deref(), second.as_deref())
        .map_err(|s| anyhow::anyhow!(s))?;
    let digest = Sha256::digest(serde_json::to_vec(&(
        &*BOOT,
        root,
        meta.dev(),
        meta.ino(),
        &config,
    ))?);
    Ok((config.checks, format!("{digest:x}")))
}

impl Book {
    fn reserve(
        &mut self,
        key: &Key,
        id: &str,
        epoch: &str,
        token: &str,
        now: Instant,
    ) -> Result<Option<Value>> {
        if let Some(old) = self.requests.get(key) {
            ensure!(old.id == id && old.epoch == epoch, "operation changed");
            return Ok(Some(json!({"status":"existing","runId":key.1})));
        }
        if self.requests.len() >= 4096
            || self.requests.keys().filter(|k| k.0 == key.0).count() >= 64
            || self.requests.values().filter(|v| v.running).count() >= 4
            || self.requests.iter().any(|(k, v)| k.0 == key.0 && v.running)
        {
            return Ok(Some(
                json!({"status":"refused","reason":"Check capacity reached. Inspect results."}),
            ));
        }
        self.requests.insert(
            key.clone(),
            Receipt {
                id: id.into(),
                epoch: epoch.into(),
                ticket: token.into(),
                deadline: now + LEASE,
                authorized: false,
                running: true,
            },
        );
        Ok(None)
    }
    fn renew(&mut self, key: &Key, ticket: &str, at: Instant) -> bool {
        let Some(r) = self.requests.get_mut(key) else {
            return false;
        };
        if !r.running || r.ticket != ticket || at >= r.deadline {
            return false;
        }
        r.deadline = at + LEASE;
        r.authorized = true;
        true
    }
}
fn live(key: &Key) -> Option<bool> {
    BOOK.lock()
        .ok()?
        .requests
        .get(key)
        .filter(|r| r.running && Instant::now() < r.deadline)
        .map(|r| r.authorized)
}

pub(crate) fn handle(stream: &UnixStream, root: &Path, s: &str, action: &Action) -> Result<Value> {
    // A local process with the same uid is not the Machine.
    let peer = rustix::net::sockopt::socket_peercred(stream)?;
    ensure!(
        Some(peer.pid) == rustix::process::getppid() && s.starts_with("n-") && s.len() > 2,
        "resident required"
    );
    if let Action::Renew { operation, ticket } = action {
        return Ok(json!(BOOK.lock().unwrap().renew(
            &(s.into(), operation.clone()),
            ticket,
            Instant::now()
        )));
    }
    let (checks, epoch, error) = match declarations(root) {
        Ok((list, id)) => (list, id, None),
        Err(e) => (
            vec![],
            BOOT.clone(),
            Some(e.to_string().chars().take(256).collect::<String>()),
        ),
    };
    let Action::Start {
        check,
        operation,
        epoch: expected,
    } = action
    else {
        let book = BOOK.lock().unwrap();
        let runs: Vec<_> = book
            .latest
            .iter()
            .filter(|((session, _), _)| session == s)
            .map(|(_, r)| r)
            .collect();
        let declared: Vec<_> = checks
            .iter()
            .map(|c| {
                let mut row =
                    json!({"id":c.id,"format":c.format,"timeoutSeconds":c.timeout().as_secs()});
                if let Some(t) = &c.title {
                    row["title"] = json!(t)
                }
                row
            })
            .collect();
        let mut page = json!({"apiVersion":1,"epoch":epoch,"runnable":runner::available(),"declared":declared,"runs":runs});
        if let Some(message) = error {
            page["declarationError"] = json!(message)
        }
        return Ok(page);
    };
    if expected != &epoch {
        return Ok(
            json!({"status":"epoch_changed","reason":"Runner restarted or checks changed. Inspect the outcome before starting a new check."}),
        );
    }
    ensure!(
        !operation.is_empty()
            && operation.len() <= 128
            && operation
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        "bad operation"
    );
    let Some(command) = checks.into_iter().find(|c| &c.id == check) else {
        return Ok(json!({"status":"refused","reason":"Unknown check."}));
    };
    let key = (s.to_owned(), operation.clone());
    let ticket = nonce()?;
    let mut book = BOOK.lock().unwrap();
    if let Some(answer) = book.reserve(&key, check, &epoch, &ticket, Instant::now())? {
        return Ok(answer);
    }
    let slot = (s.to_owned(), check.clone());
    let row = json!({"runId":operation,"check":check,"startedAtMs":now(),"state":"running","diagnostics":[],"truncated":false,"outputTruncated":false});
    book.latest.insert(slot.clone(), row.clone());
    drop(book);
    let root = root.to_owned();
    let done = key.clone();
    let accepted = row.clone();
    if std::thread::Builder::new()
        .spawn(move || {
            let result = runner::run(&root, &command, &epoch, &key, row);
            finish(&key, result);
        })
        .is_err()
    {
        finish(&done, Err(anyhow::anyhow!("start failed")))
    }
    Ok(json!({"status":"accepted","runId":operation,"ticket":ticket,"run":accepted}))
}

fn finish(key: &Key, result: Result<Value>) {
    let mut book = BOOK.lock().unwrap();
    let receipt = book.requests.get_mut(key).unwrap();
    receipt.running = false;
    let slot = (key.0.clone(), receipt.id.clone());
    if let Some(row) = book.latest.get_mut(&slot) {
        if let Ok(value) = result {
            *row = value
        } else {
            row["state"] = json!("error");
            row["error"] = json!("Check interrupted or unavailable. Outcome unknown.")
        }
        row["finishedAtMs"] = json!(now());
    }
}

#[cfg(test)]
mod tests;
