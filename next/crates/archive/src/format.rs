use crate::{digest, is_digest};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const FORMAT: u32 = 1;
pub const MANIFEST: &str = "manifest.json";
/// One attachment, one record or one page of events with a single huge event.
pub const MAX_OBJECT: u64 = 256 * 1024 * 1024;
pub const MAX_MANIFEST: u64 = 64 * 1024 * 1024;

/// Written only after a complete run. Its absence means the archive is not
/// finished. `digest` covers every other field.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub digest: String,
    pub made_ms: u64,
    /// Sessions in the server's list, whether archived or left out.
    pub listed: u64,
    /// The server's own count for this account, which also holds sessions that
    /// it never lists, such as automation runs.
    pub counted: u64,
    /// Counted by the server, but named nowhere, so not in `left_out` either.
    pub unnamed: u64,
    /// Object: JSON array with the list row of each archived session, in the
    /// order of `sessions`.
    pub rows: String,
    /// Object: JSON array with the title, order and folder messages.
    pub state: String,
    pub sessions: Vec<Entry>,
    pub left_out: Vec<LeftOut>,
    /// Attachment name to object.
    pub attachments: BTreeMap<String, String>,
    /// Named by a conversation, unknown to the server.
    pub missing_attachments: BTreeSet<String>,
    /// Every object of this archive with its size.
    pub objects: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    /// Object: [`Record`].
    pub record: String,
    pub events: u64,
    /// The server's count when the session was read.
    pub server_events: u64,
    /// See [`Stream::digest`].
    pub digest: String,
    /// What of this session is not in the archive, for a person. The list row
    /// has the same as `archive_notes`.
    pub notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// In the server's Trash.
    Trashed,
    /// The server says that it cannot read this history.
    Unreadable,
    /// The server refused it in several runs while it answered for others.
    Refused,
    /// The run of an automation.
    Automation,
    /// In the list, but not found when it was read.
    Vanished,
    /// Not in the list any more. Another session or an earlier run names it.
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeftOut {
    pub id: String,
    pub reason: Reason,
    /// In the server's list.
    pub listed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    pub sessions: u64,
    pub events: u64,
    pub attachments: u64,
    pub bytes: u64,
}

impl Manifest {
    fn sum(&self) -> Result<String> {
        let mut bare = self.clone();
        bare.digest.clear();
        Ok(digest(&serde_json::to_vec(&bare)?))
    }

    pub fn seal(mut self) -> Result<Self> {
        self.digest = self.sum()?;
        self.check()?;
        Ok(self)
    }

    pub fn check(&self) -> Result<()> {
        ensure!(
            self.format == FORMAT,
            "archive format {} is not supported",
            self.format
        );
        ensure!(
            self.sum()? == self.digest,
            "damaged archive: the manifest does not match its digest"
        );
        let skipped = self.left_out.iter().filter(|l| l.listed).count();
        ensure!(
            self.listed == (self.sessions.len() + skipped) as u64,
            "incomplete archive: the server listed {} sessions, {} are archived and {skipped} left out",
            self.listed,
            self.sessions.len()
        );
        let ids: BTreeSet<_> = self
            .sessions
            .iter()
            .map(|s| &s.id)
            .chain(self.left_out.iter().map(|l| &l.id))
            .collect();
        ensure!(
            ids.len() == self.sessions.len() + self.left_out.len(),
            "damaged archive: a session appears twice"
        );
        let named = [&self.rows, &self.state]
            .into_iter()
            .chain(self.sessions.iter().map(|s| &s.record))
            .chain(self.attachments.values());
        for name in named.chain(self.objects.keys()) {
            ensure!(
                is_digest(name) && self.objects.contains_key(name),
                "damaged archive: the manifest names an unknown object"
            );
        }
        Ok(())
    }

    pub fn reasons(&self) -> BTreeMap<Reason, u64> {
        let mut reasons = BTreeMap::new();
        for one in &self.left_out {
            *reasons.entry(one.reason).or_insert(0) += 1;
        }
        reasons
    }

    pub fn totals(&self) -> Totals {
        Totals {
            sessions: self.sessions.len() as u64,
            events: self.sessions.iter().map(|s| s.events).sum(),
            attachments: self.attachments.len() as u64,
            bytes: self.objects.values().sum(),
        }
    }
}

/// Everything of one session. Texts from the server are kept word for word.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    /// Nothing ran while the session was read, so an unchanged server count
    /// proves unchanged events.
    pub settled: bool,
    pub server_events: u64,
    /// The server's session details.
    pub info: Box<RawValue>,
    pub events: Stream,
    pub lineage: Option<Box<RawValue>>,
    /// Earlier conversations that this one continues, by session.
    pub hops: BTreeMap<String, Hop>,
    /// Conversations of the agent's own helpers, by helper.
    pub children: BTreeMap<String, Stream>,
    /// Waiting and unsent texts and options, as the GUI receives them.
    pub messages: Vec<Box<RawValue>>,
    /// What could not be read, for a person.
    pub notes: Vec<String>,
    pub attachments: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hop {
    /// Only events below this number belong to the hop.
    pub before: u64,
    /// Absent if the archived session of that name holds the same events.
    pub stream: Option<Stream>,
}

/// Events in one object: JSON arrays, one after another.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub count: u64,
    /// Over every event text from the newest to the oldest, each followed by a
    /// line feed. Independent of page borders.
    pub digest: String,
    /// Absent without events.
    pub object: Option<String>,
    /// Oldest first.
    pub chunks: Vec<Chunk>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chunk {
    pub first: u64,
    pub last: u64,
    pub count: u64,
    pub offset: u64,
    pub length: u64,
    pub digest: String,
}

/// Sums events that arrive newest page first and checks their order.
#[derive(Default)]
pub struct Sum {
    hash: Sha256,
    pub count: u64,
    pub oldest: Option<u64>,
}

#[derive(Deserialize)]
struct Numbered {
    seq: u64,
}

pub fn number(event: &RawValue) -> Result<u64> {
    Ok(serde_json::from_str::<Numbered>(event.get())?.seq)
}

impl Sum {
    /// Add one ascending page. Returns its first and last number.
    pub fn add(&mut self, events: &[Box<RawValue>]) -> Result<Option<(u64, u64)>> {
        let mut last = None;
        for event in events.iter().rev() {
            let seq = number(event)?;
            ensure!(
                self.oldest.is_none_or(|oldest| seq < oldest),
                "events are not in order"
            );
            self.oldest = Some(seq);
            last.get_or_insert(seq);
            self.hash.update(event.get());
            self.hash.update(b"\n");
            self.count += 1;
        }
        Ok(last.zip(self.oldest).map(|(last, first)| (first, last)))
    }

    pub fn finish(self) -> (u64, String) {
        (self.count, format!("{:x}", self.hash.finalize()))
    }
}
