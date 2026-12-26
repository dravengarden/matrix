//! Value projections for a caller holding one checked snapshot. There is no
//! storage lookup here. The caller must validate the publication token under
//! the same exclusion as publication, including for the rows off the page.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use crate::session_binding::Stored;
use crate::session_details::{AGENTS, Details, SEGMENTS};
use crate::store::session_state::{Location, Subject};
use anyhow::{Result, ensure};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Id {
    session: String,
    incarnation: i64,
}

impl From<&Subject> for Id {
    fn from(subject: &Subject) -> Self {
        Self {
            session: subject.session.clone(),
            incarnation: subject.incarnation,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Main,
    Home,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Version {
    subject: Subject,
    side: Side,
    // Binding changes and approval changes do not share a counter.
    revision: i64,
    approvals: BTreeMap<String, i64>,
    position: u64,
    cursor: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Queue {
    position: u64,
    title: String,
    status: String,
    draft: Option<String>,
    pending: Vec<String>,
    activity: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Notice {
    id: String,
    position: u64,
    body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Approval {
    id: String,
    revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Anchor {
    id: Id,
    archived: bool,
    parent: Option<Id>,
}

#[derive(Clone, Debug)]
struct Event {
    id: Id,
    seq: i64,
    envelope: Option<String>,
}

#[derive(Clone, Debug)]
struct Snapshot {
    version: Version,
    anchor: Anchor,
    details: Details,
    stored: Stored,
    // None means unavailable. Only an observed queue can be empty.
    queue: Option<Queue>,
    permissions: Option<Vec<Approval>>,
    notices: Vec<Notice>,
    review: Result<Option<String>, String>,
    events: Vec<Event>,
}

struct Candidate<'a> {
    expected: &'a Version,
    location: Location<&'a Snapshot, &'a Snapshot>,
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    anchor: Anchor,
    queue: Queue,
    permissions: Vec<Approval>,
    notices: Vec<Notice>,
    review: Result<Option<String>, String>,
    cwd: String,
    position: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct Page {
    rows: Vec<Row>,
    unavailable: BTreeMap<Id, String>,
}

struct Batch {
    versions: BTreeMap<Id, Version>,
    page: Page,
}

impl Candidate<'_> {
    fn checked(&self, viewer: &str) -> Result<&Snapshot> {
        let (side, data) = match &self.location {
            Location::Held(reason) => anyhow::bail!("{reason}"),
            Location::Main(data) => (Side::Main, *data),
            Location::Home(data) => (Side::Home, *data),
        };
        let expected = self.expected;
        let subject = &expected.subject;
        ensure!(
            side == expected.side && data.version == *expected,
            "snapshot changed"
        );
        ensure!(data.anchor.id == Id::from(subject), "anchor changed");
        ensure!(data.stored.revision == expected.revision, "binding changed");
        let owner = data
            .details
            .frozen
            .get("owner_user_id")
            .and_then(|v| v.as_str());
        ensure!(
            !viewer.is_empty() && owner == Some(viewer),
            "owner mismatch"
        );
        ensure!(
            data.creation(&subject.session)? == Some(subject.incarnation),
            "incarnation changed"
        );
        Ok(data)
    }
}

impl Snapshot {
    fn row(&self) -> Result<Row> {
        let queue = self
            .queue
            .clone()
            .ok_or_else(|| anyhow::anyhow!("queue unavailable"))?;
        ensure!(queue.position == self.version.position, "queue lag");
        let permissions = self
            .permissions
            .clone()
            .ok_or_else(|| anyhow::anyhow!("permissions unavailable"))?;
        let mut approvals = BTreeSet::new();
        for approval in &permissions {
            ensure!(
                self.version.approvals.get(&approval.id) == Some(&approval.revision)
                    && approvals.insert(&approval.id),
                "stale approval"
            );
        }
        ensure!(
            approvals.len() == self.version.approvals.len(),
            "incomplete approvals"
        );
        let mut notices = self.notices.clone();
        let mut seen = BTreeSet::new();
        for notice in &notices {
            ensure!(
                notice.position <= self.version.position && seen.insert(&notice.id),
                "inconsistent notice"
            );
        }
        notices.sort_by(|a, b| (a.position, &a.id).cmp(&(b.position, &b.id)));
        Ok(Row {
            anchor: self.anchor.clone(),
            queue,
            permissions,
            notices,
            review: self.review.clone(),
            cwd: self.stored.binding.cwd.clone(),
            position: self.version.position,
        })
    }
}

impl Batch {
    fn prepare(
        viewer: &str,
        inputs: &[Candidate<'_>],
        offset: usize,
        limit: usize,
    ) -> Result<Self> {
        let mut versions = BTreeMap::new();
        let mut unavailable = BTreeMap::new();
        let mut rows = Vec::new();
        for input in inputs {
            let id = Id::from(&input.expected.subject);
            ensure!(
                versions
                    .insert(id.clone(), input.expected.clone())
                    .is_none(),
                "duplicate subject"
            );
            match input.checked(viewer).and_then(Snapshot::row) {
                Ok(row) => rows.push(row),
                Err(error) => {
                    unavailable.insert(id, error.to_string());
                }
            }
        }
        rows.sort_by(|a, b| {
            b.queue
                .activity
                .cmp(&a.queue.activity)
                .then_with(|| a.anchor.id.cmp(&b.anchor.id))
        });
        let rows = rows.into_iter().skip(offset).take(limit).collect();
        Ok(Self {
            versions,
            page: Page { rows, unavailable },
        })
    }

    fn publish(self, current: &BTreeMap<Id, Version>) -> Result<Page> {
        ensure!(self.versions == *current, "batch changed");
        Ok(self.page)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Attributed<'a> {
    seq: i64,
    agent: i32,
    body: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
struct Window<'a> {
    version: &'a Version,
    anchor: &'a Anchor,
    through: i64,
    events: Vec<Attributed<'a>>,
}

impl Snapshot {
    fn creation(&self, id: &str) -> Result<Option<i64>> {
        if id != self.anchor.id.session {
            return Ok(None);
        }
        let frozen = &self.details.frozen;
        ensure!(
            frozen.get("id").and_then(|v| v.as_str()) == Some(id),
            "foreign details"
        );
        let created = frozen
            .get("created_at_ms")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| anyhow::anyhow!("missing creation"))?;
        Ok(Some(created))
    }

    fn segments(&self, id: &str, through: i64) -> Result<Vec<(i64, i32)>> {
        if self.creation(id)?.is_none() {
            return Ok(Vec::new());
        }
        let number = |row: &crate::session_details::Row| -> Result<i32> {
            row.get("agent_no")
                .and_then(serde_json::Value::as_i64)
                .filter(|n| *n > 0)
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| anyhow::anyhow!("invalid agent"))
        };
        let mut agents = BTreeSet::new();
        for row in self.details.rows_of(AGENTS) {
            ensure!(agents.insert(number(row)?), "duplicate agent");
        }
        let mut segments = BTreeMap::new();
        for row in self.details.rows_of(SEGMENTS) {
            let start = row
                .get("start_seq")
                .and_then(serde_json::Value::as_i64)
                .filter(|n| *n >= 0)
                .ok_or_else(|| anyhow::anyhow!("invalid start"))?;
            if start <= through {
                let agent = number(row)?;
                ensure!(agents.contains(&agent), "missing agent");
                ensure!(segments.insert(start, agent).is_none(), "ambiguous segment");
            }
        }
        Ok(segments.into_iter().collect())
    }

    // The caller supplies the required event sequence from the transcript
    // index. A sparse range must never turn a missing envelope into progress.
    fn window(&self, after: i64, through: i64, required: &[i64]) -> Result<Window<'_>> {
        ensure!(
            after <= through && through <= self.version.cursor,
            "invalid range"
        );
        let segments = self.segments(&self.anchor.id.session, through)?;
        let mut events = Vec::new();
        let mut previous = after;
        let mut rows = self
            .events
            .iter()
            .filter(|event| after < event.seq && event.seq <= through);
        for &seq in required {
            ensure!(previous < seq && seq <= through, "invalid sequence");
            let event = rows
                .next()
                .ok_or_else(|| anyhow::anyhow!("missing event"))?;
            ensure!(
                event.id == self.anchor.id && event.seq == seq,
                "event mismatch"
            );
            let end = segments.partition_point(|(start, _)| *start <= seq);
            let (_, agent) = segments[..end]
                .last()
                .ok_or_else(|| anyhow::anyhow!("missing segment"))?;
            let body = event
                .envelope
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("missing envelope"))?;
            events.push(Attributed {
                seq,
                agent: *agent,
                body,
            });
            previous = seq;
        }
        ensure!(
            rows.next().is_none() && previous == through,
            "incomplete window"
        );
        Ok(Window {
            version: &self.version,
            anchor: &self.anchor,
            through,
            events,
        })
    }
}

impl Window<'_> {
    // Only a proposal. The owner must still join the eval commit with
    // validation of the version and the prior checkpoint.
    fn proposed_checkpoint(&self, current: &Version) -> Result<i64> {
        ensure!(self.version == current, "event source changed");
        Ok(self.through)
    }
}

#[derive(Clone, Copy)]
enum Evals<'a> {
    Disabled,
    Unavailable,
    Sealed(&'a Version),
}

enum Removal {
    Clear,
    Purge,
}

fn before_removal(_action: Removal, version: &Version, evals: Evals<'_>) -> Result<()> {
    match evals {
        Evals::Disabled => Ok(()),
        Evals::Sealed(sealed) if sealed == version => Ok(()),
        _ => anyhow::bail!("evaluation unavailable"),
    }
}
