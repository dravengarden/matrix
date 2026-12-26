//! The receiver for a program of this host that comes for the alarms.
//!
//! Matrix writes `owed/list.json`: what nobody has accepted yet. The program writes
//! `stored/list.json`: what somebody outside has stored. Nobody waits for the other one,
//! and neither can write the file of the other. The host makes both directories. Without
//! them Matrix works as always, and the alarms stay owed.
use std::collections::BTreeSet;
use std::fs::{self, File, Permissions};
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use futures::future::BoxFuture;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::{Alarm, Answer, Look, Receiver, alarm::Left};
use crate::actor_runtime::now_ms;

/// More than one report can carry.
const SHOWN: usize = 100;
const LONGEST: u64 = 64 * 1024;
/// Of our own list.
const OWN: u64 = 1024 * 1024;

pub(super) struct List {
    owed: PathBuf,
    stored: PathBuf,
    state: Mutex<State>,
    /// See [`Receiver::left`].
    left: Option<Alarm>,
}

#[derive(Default)]
struct State {
    /// In the order of the last offers, so the most urgent is first.
    owed: Vec<Alarm>,
    /// Incident and state of what is stored outside, as of the last look.
    stored: BTreeSet<(String, String)>,
    /// When the ledger was last read.
    read_at_ms: Option<i64>,
    /// As of the last [`Look::Writer`].
    writer_works: bool,
    /// The last look failed, and that is in the log.
    failed: bool,
}

#[derive(Serialize)]
struct Owed<'a> {
    v: u8,
    written_at_ms: i64,
    /// Older than `written_at_ms` if the ledger does not answer: then alarms may be
    /// missing here.
    read_at_ms: Option<i64>,
    /// See [`Look::Writer`]. False also says that nothing is known.
    writer_works: bool,
    /// Alarms that are not in `alarms`.
    more: usize,
    alarms: &'a [Alarm],
}

/// Other fields are for the program only.
#[derive(Deserialize)]
struct Stored {
    stored: Vec<StoredAlarm>,
}

#[derive(Deserialize)]
struct StoredAlarm {
    incident: String,
    state: String,
}

impl List {
    pub(super) fn new(directory: &Path) -> Self {
        let owed = directory.join("owed/list.json");
        let left = left(&owed).unwrap_or_else(|error| {
            let error = format!("{error:#}");
            tracing::warn!(error, "the last list of alarms cannot be read");
            None
        });
        Self {
            owed,
            stored: directory.join("stored/list.json"),
            // The first list of this process has it as well.
            state: Mutex::new(State {
                owed: left.iter().cloned().collect(),
                ..State::default()
            }),
            left,
        }
    }

    fn write(&self, state: &State) -> Result<()> {
        let shown = state.owed.len().min(SHOWN);
        let list = Owed {
            v: 1,
            written_at_ms: now_ms(),
            read_at_ms: state.read_at_ms,
            writer_works: state.writer_works,
            more: state.owed.len() - shown,
            alarms: &state.owed[..shown],
        };
        // The other side sees the old file or the new one, never a part.
        let new = self.owed.with_extension("new");
        let mut file = File::create(&new)?;
        // The directory gives the group.
        file.set_permissions(Permissions::from_mode(0o640))?;
        file.write_all(&serde_json::to_vec(&list)?)?;
        drop(file);
        fs::rename(&new, &self.owed)?;
        Ok(())
    }
}

/// None if there is no file.
fn read<T: serde::de::DeserializeOwned>(path: &Path, longest: u64) -> Result<Option<T>> {
    let file = match File::open(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let mut text = Vec::new();
    file.take(longest + 1).read_to_end(&mut text)?;
    ensure!(text.len() as u64 <= longest, "the file is too long");
    serde_json::from_slice(&text).context("reading the list")
}

/// The alarm about the writer in the list of an earlier process.
fn left(owed: &Path) -> Result<Option<Alarm>> {
    #[derive(Deserialize)]
    struct Before {
        alarms: Vec<Left>,
    }
    let before: Option<Before> = read(owed, OWN)?;
    Ok(before.and_then(|it| it.alarms.iter().find_map(Alarm::read)))
}

fn read_stored(path: &Path) -> Result<BTreeSet<(String, String)>> {
    let stored: Option<Stored> = read(path, LONGEST)?;
    let pairs = stored.into_iter().flat_map(|it| it.stored);
    Ok(pairs.map(|it| (it.incident, it.state)).collect())
}

impl Receiver for List {
    fn deliver<'a>(&'a self, alarm: &'a Alarm) -> BoxFuture<'a, Answer> {
        let mut state = self.state.lock();
        state.owed.retain(|it| it.id != alarm.id);
        // Only what Matrix offers is ever looked up, so other entries mean nothing.
        let answer = if state
            .stored
            .contains(&(alarm.incident.clone(), alarm.state.to_owned()))
        {
            Answer::Accepted
        } else {
            state.owed.push(alarm.clone());
            Answer::Ready
        };
        Box::pin(std::future::ready(answer))
    }

    fn left(&self) -> Option<Alarm> {
        self.left.clone()
    }

    fn looked(&self, look: Look) {
        let mut state = self.state.lock();
        match look {
            Look::Ledger => state.read_at_ms = Some(now_ms()),
            Look::Writer { works } => state.writer_works = works,
            Look::Domains => {}
        }
        // Nothing but this list knows the one about the writer after a restart.
        state
            .owed
            .sort_by_key(|alarm| (!alarm.is_first(), alarm.is_end(), alarm.priority));
        let read = read_stored(&self.stored).map(|stored| state.stored = stored);
        let done = read.and(self.write(&state));
        if let Err(error) = &done
            && !state.failed
        {
            let error = format!("{error:#}");
            tracing::warn!(error, "alarms cannot be exchanged with the host");
        }
        state.failed = done.is_err();
    }
}
