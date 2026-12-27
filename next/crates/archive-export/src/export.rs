use crate::{
    Old, Refused,
    files::{Collector, Files, attachments, sizes},
    now_ms, readable,
    refusals::{MOST_REFUSED, Refusals},
    stop,
};
use anyhow::{Context, Result, bail, ensure};
use archive::{
    Archive, Entry, FORMAT, Hop, LeftOut, MAX_OBJECT, Manifest, Reason, Record, Stream, Totals,
    object, read_object,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_');
/// Above every number that the server can hold.
pub const TRY_GAP: Duration = Duration::from_secs(600);
pub const NEWEST: u64 = i64::MAX as u64;
const HELPER: &str = "cowboy_subagent";
/// Stands for the server's list of automations where a session is expected.
const AUTOMATIONS: &str = "automations";
const NO_HELPERS: &str = "the server has no conversation of these helpers: ";

pub struct Options {
    pub archive: PathBuf,
    pub keep_free: u64,
    /// Read everything again.
    pub fresh: bool,
    /// Go on although many archived sessions are gone from the server's list.
    pub accept_removed: bool,
    /// Sessions to leave out at once if the server refuses them.
    pub allow_unreadable: BTreeSet<String>,
    /// Refusals closer together count as one.
    pub try_gap: Duration,
}

#[derive(Debug, Serialize)]
pub struct Outcome {
    pub totals: Totals,
    pub listed: u64,
    pub counted: u64,
    pub left_out: BTreeMap<Reason, u64>,
    pub read: u64,
    pub unchanged: u64,
    /// Changed while they were read. The next run reads them again.
    pub unsettled: u64,
    /// The server counts more or fewer events than it showed.
    pub other_count: u64,
    /// Counted by the server, named nowhere.
    pub unnamed: u64,
    /// Texts that wait or were not sent. Reading them would write to the server.
    pub not_copied: Texts,
    pub with_notes: u64,
    /// Sessions and parts that the server refused although it answered for others.
    pub refused: Vec<String>,
    pub missing_attachments: u64,
    pub requests: u64,
    pub received: u64,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Texts {
    pub sessions: u64,
    pub waiting: u64,
    pub unsent: u64,
}

#[derive(Deserialize)]
pub struct Row {
    pub id: String,
    trashed_at_ms: Option<Value>,
    history_unavailable: Option<Value>,
    parent_session_id: Option<String>,
    sidebar_parent_id: Option<String>,
    continued_from: Option<String>,
    forked_from: Option<String>,
    execution_binding: Option<Value>,
}

impl Row {
    /// Why an archive leaves the session out.
    pub fn refused(&self) -> Option<Reason> {
        let bound = self.execution_binding.as_ref();
        if bound.is_some_and(|binding| binding["phase"] == "automation_run") {
            Some(Reason::Automation)
        } else if self.trashed_at_ms.is_some() {
            Some(Reason::Trashed)
        } else if self.history_unavailable.is_some() {
            Some(Reason::Unreadable)
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
pub struct Info {
    status: String,
    pub event_count: u64,
    queue_count: u64,
    drafts_count: u64,
}

impl Info {
    fn quiet(&self) -> bool {
        !matches!(self.status.as_str(), "busy" | "starting")
    }
}

#[derive(Deserialize)]
struct History {
    events: Vec<Box<RawValue>>,
    next_before_seq: Option<u64>,
    reached_start: bool,
}

#[derive(Deserialize)]
struct Helper {
    events: Vec<Box<RawValue>>,
    more_before: bool,
}

#[derive(Deserialize)]
struct Lineage {
    hops: Vec<Ancestor>,
}

#[derive(Deserialize)]
struct Ancestor {
    session_id: String,
    before_seq: Option<u64>,
    history_state: String,
    edge_version: u64,
    segment_id: Option<Value>,
}

/// What a finished session leaves for the next run.
#[derive(Serialize, Deserialize)]
struct Done {
    id: String,
    record: String,
}

pub fn segment(text: &str) -> String {
    utf8_percent_encode(text, SEGMENT).to_string()
}

fn parse<'a, T: Deserialize<'a>>(bytes: &'a [u8], what: &str) -> Result<T> {
    readable(serde_json::from_slice(bytes), what)
}

pub async fn info(old: &mut Old, id: &str) -> Result<Option<(Box<RawValue>, Info)>> {
    let Some(body) = old
        .get(&format!("/api/sessions/{}/info", segment(id)))
        .await?
    else {
        return Ok(None);
    };
    let raw: Box<RawValue> = parse(&body, "session")?;
    let info = parse(&body, "session")?;
    Ok(Some((raw, info)))
}

/// Walk a history from `before` to its start. Returns false if it is not there.
pub async fn history(
    old: &mut Old,
    path: &str,
    query: &str,
    mut before: u64,
    mut page: impl FnMut(&[Box<RawValue>]) -> Result<()>,
) -> Result<bool> {
    loop {
        let target = format!("{path}?before_seq={before}{query}");
        let Some(body) = old.get(&target).await? else {
            return Ok(false);
        };
        let answer: History = parse(&body, "history")?;
        page(&answer.events)?;
        if answer.reached_start {
            return Ok(true);
        }
        before = answer
            .next_before_seq
            .filter(|next| *next < before)
            .context("the server's history does not end")?;
    }
}

pub fn history_path(id: &str) -> String {
    format!("/api/history/{}", segment(id))
}

fn lineage_path(id: &str) -> String {
    format!("/api/sessions/{}/lineage", segment(id))
}

struct Run<'a, 'b> {
    old: &'a mut Old,
    refusals: &'a mut Refusals<'b>,
    files: &'a Files,
    /// Sessions that this archive holds.
    held: &'a BTreeSet<String>,
}

impl Run<'_, '_> {
    fn present(&self, stream: &Stream) -> Result<bool> {
        // The newest page was written first, so the oldest one ends the file.
        match (&stream.object, stream.chunks.first()) {
            (Some(name), Some(end)) => Ok(fs::symlink_metadata(object(&self.files.root, name)?)
                .is_ok_and(|m| m.len() == end.offset + end.length)),
            _ => Ok(stream.count == 0),
        }
    }

    /// Whether an earlier record is still whole and right in this archive.
    fn usable(&self, record: &Record) -> Result<bool> {
        for stream in std::iter::once(&record.events).chain(record.children.values()) {
            if !self.present(stream)? {
                return Ok(false);
            }
        }
        for (id, hop) in &record.hops {
            let good = match &hop.stream {
                Some(stream) => self.present(stream)?,
                None => self.held.contains(id),
            };
            if !good {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The record and whether anything was read again. `None` if the session is gone.
    async fn session(
        &mut self,
        id: &str,
        earlier: Option<Record>,
    ) -> Result<Option<(Record, bool)>> {
        let Some((raw, before)) = info(self.old, id).await? else {
            return Ok(None);
        };
        let mut earlier = match earlier {
            Some(record) if self.usable(&record)? => Some(record),
            _ => None,
        };
        if let Some(record) = &earlier
            && record.settled
            && record.info.get() == raw.get()
            && (record.hops.is_empty() || self.same_lineage(id, record).await?)
        {
            return Ok(earlier.map(|record| (record, false)));
        }
        let mut names = BTreeSet::new();
        let mut notes = Vec::new();
        attachments(raw.get(), &mut names);
        // The same odd count twice is a fact about the server, not a race.
        let known = earlier
            .as_ref()
            .map(|r| (r.server_events, r.events.digest.clone()));
        let same =
            earlier.take_if(|record| record.settled && record.server_events == before.event_count);
        let mut all_parts = true;
        let (events, children) = match same {
            Some(record) => {
                names.extend(record.attachments);
                let kept = record.notes.into_iter();
                notes.extend(kept.filter(|note| note.starts_with(NO_HELPERS)));
                (record.events, record.children)
            }
            None => {
                let mut helpers = BTreeSet::new();
                let mut all = Collector::new(self.files)?;
                let found = history(self.old, &history_path(id), "", NEWEST, |page| {
                    for event in page {
                        attachments(event.get(), &mut names);
                        if event.get().contains(HELPER) {
                            let value: Value =
                                readable(serde_json::from_str(event.get()), "history")?;
                            if value["update"]["sessionUpdate"] == HELPER
                                && let Some(helper) = value["update"]["sessionId"].as_str()
                            {
                                helpers.insert(helper.to_owned());
                            }
                        }
                    }
                    all.add(page)
                })
                .await?;
                if !found {
                    return Ok(None);
                }
                let mut children = BTreeMap::new();
                let mut unknown = Vec::new();
                for helper in helpers {
                    match self.helper(id, &helper, &mut names).await {
                        Ok(Some(stream)) => {
                            children.insert(helper, stream);
                        }
                        Ok(None) => unknown.push(helper),
                        Err(error) => {
                            let part = format!("the conversation of helper {helper}");
                            let out = &mut self.refusals;
                            out.leave_out(self.old, id, &part, error).await?;
                            notes.push(format!("not copied, the server refused {part}"));
                            all_parts = false;
                        }
                    }
                }
                if !unknown.is_empty() {
                    notes.push(format!("{NO_HELPERS}{}", unknown.join(", ")));
                }
                (all.finish()?, children)
            }
        };
        let (lineage, hops, whole) = self.lineage(id, &mut names, &mut notes).await?;
        let Some((raw, after)) = info(self.old, id).await? else {
            return Ok(None);
        };
        // Only opening the session in the server gives these texts, and that
        // writes to its database.
        if after.queue_count + after.drafts_count > 0 {
            notes.push(format!(
                "not copied: {} waiting and {} unsent texts",
                after.queue_count, after.drafts_count
            ));
        }
        let counted = events.count == after.event_count
            || known == Some((after.event_count, events.digest.clone()));
        let record = Record {
            id: id.to_owned(),
            settled: all_parts
                && whole
                && counted
                && before.quiet()
                && after.quiet()
                && before.event_count == after.event_count,
            server_events: after.event_count,
            info: raw,
            events,
            lineage,
            hops,
            children,
            messages: Vec::new(),
            notes,
            attachments: names,
        };
        Ok(Some((record, true)))
    }

    /// Clearing an earlier session moves a later one's view of it into a sealed
    /// part. Nothing else of the later session shows that.
    async fn same_lineage(&mut self, id: &str, record: &Record) -> Result<bool> {
        let body = match self.old.get(&lineage_path(id)).await {
            Ok(body) => body,
            Err(error) => {
                let out = &mut self.refusals;
                out.leave_out(self.old, id, "its lineage", error).await?;
                return Ok(true);
            }
        };
        Ok(body.as_deref() == record.lineage.as_ref().map(|l| l.get().as_bytes()))
    }

    /// The observed conversation of one helper, if the server kept any.
    async fn helper(
        &mut self,
        id: &str,
        helper: &str,
        names: &mut BTreeSet<String>,
    ) -> Result<Option<Stream>> {
        let path = format!(
            "/api/sessions/{}/subagents/{}/transcript",
            segment(id),
            segment(helper)
        );
        let mut all = Collector::new(self.files)?;
        let mut query = String::new();
        loop {
            let body = match self.old.get(&format!("{path}{query}")).await {
                Ok(Some(body)) => body,
                // It calls names invalid under which it cannot have anything.
                Ok(None) => break,
                Err(error) if matches!(error.downcast_ref(), Some(Refused(400))) => break,
                Err(error) => return Err(error),
            };
            let page: Helper = parse(&body, "helper conversation")?;
            for event in &page.events {
                attachments(event.get(), names);
            }
            all.add(&page.events)?;
            let Some(first) = page.events.first().filter(|_| page.more_before) else {
                break;
            };
            query = format!("?before_seq={}", archive::number(first)?);
        }
        let stream = all.finish()?;
        Ok((stream.count > 0).then_some(stream))
    }

    async fn lineage(
        &mut self,
        id: &str,
        names: &mut BTreeSet<String>,
        notes: &mut Vec<String>,
    ) -> Result<(Option<Box<RawValue>>, BTreeMap<String, Hop>, bool)> {
        let path = lineage_path(id);
        let mut hops = BTreeMap::new();
        let body = match self.old.get(&path).await {
            Ok(Some(body)) => body,
            Ok(None) => return Ok((None, hops, true)),
            Err(error) => {
                let out = &mut self.refusals;
                out.leave_out(self.old, id, "its lineage", error).await?;
                notes.push("not copied, the server refused its lineage".to_owned());
                return Ok((None, hops, false));
            }
        };
        let raw: Box<RawValue> = parse(&body, "lineage")?;
        attachments(raw.get(), names);
        let lineage: Lineage = parse(&body, "lineage")?;
        let mut whole = true;
        for hop in lineage.hops {
            let parent = hop.session_id;
            let before = hop.before_seq.unwrap_or(NEWEST).min(NEWEST);
            // A sealed prefix can differ from what the parent shows today.
            let shared = hop.segment_id.is_none() && self.held.contains(&parent);
            if shared {
                hops.insert(
                    parent,
                    Hop {
                        before,
                        stream: None,
                    },
                );
                continue;
            }
            if hop.history_state == "unavailable" || hop.before_seq.is_none() {
                notes.push(format!(
                    "the server no longer has the earlier part {parent}"
                ));
                continue;
            }
            let part = format!("the earlier part {parent}");
            let refused = format!("not copied, the server refused {part}");
            if self.refusals.sessions.contains(&parent) {
                notes.push(refused);
                whole = false;
                continue;
            }
            let mut all = Collector::new(self.files)?;
            let found = history(
                self.old,
                &format!("{path}/{}/history", segment(&parent)),
                &format!("&edge_version={}", hop.edge_version),
                before,
                |page| {
                    for event in page {
                        attachments(event.get(), names);
                    }
                    all.add(page)
                },
            )
            .await;
            let found = match found {
                Ok(found) => found,
                Err(error) => {
                    let out = &mut self.refusals;
                    out.leave_out(self.old, id, &part, error).await?;
                    notes.push(refused);
                    whole = false;
                    continue;
                }
            };
            if found {
                let stream = Some(all.finish()?);
                hops.insert(parent, Hop { before, stream });
            } else {
                whole = false;
                notes.push(format!(
                    "the earlier part {parent} changed while it was read"
                ));
            }
        }
        Ok((Some(raw), hops, whole))
    }

    /// What an earlier run copied of a session that is refused now.
    fn kept(&self, id: &str) -> Result<Option<Record>> {
        const KEPT: &str = "the server refused this session, this is the copy of an earlier run";
        if self.refusals.options.fresh {
            return Ok(None);
        }
        let Some((_, mut record)) = earlier(&self.files.root, id) else {
            return Ok(None);
        };
        if !self.usable(&record)? {
            return Ok(None);
        }
        record.settled = false;
        record.notes.retain(|note| note != KEPT);
        record.notes.insert(0, KEPT.to_owned());
        Ok(Some(record))
    }

    /// The object of an attachment, `None` if the server does not have it.
    async fn attachment(&mut self, name: &str) -> Result<Option<String>> {
        let hash = &name[..64];
        if archive::is_digest(hash)
            && fs::symlink_metadata(object(&self.files.root, hash)?).is_ok_and(|m| m.is_file())
        {
            return Ok(Some(hash.to_owned()));
        }
        let Some(bytes) = self.old.get(&format!("/api/artifacts/{name}")).await? else {
            return Ok(None);
        };
        self.files.put(&bytes).map(Some)
    }
}

fn work(id: &str) -> String {
    format!("work/{}", archive::digest(id.as_bytes()))
}

fn earlier(root: &Path, id: &str) -> Option<(String, Record)> {
    let text = fs::read(root.join(work(id))).ok()?;
    let done: Done = serde_json::from_slice(&text).ok()?;
    let bytes = read_object(root, &done.record, MAX_OBJECT).ok()?;
    let record: Record = serde_json::from_slice(&bytes).ok()?;
    (done.id == id && record.id == id).then_some((done.record, record))
}

pub async fn counted(old: &mut Old) -> Result<u64> {
    #[derive(Deserialize)]
    struct Machine {
        sessions: u64,
    }
    let body = old
        .get("/api/session-maintenance")
        .await?
        .context("the server does not count its sessions")?;
    let machines: Vec<Machine> = parse(&body, "session count")?;
    Ok(machines.iter().map(|m| m.sessions).sum())
}

/// The sessions of automation runs that the server still knows.
async fn automation_runs(old: &mut Old) -> Result<BTreeSet<String>> {
    #[derive(Deserialize)]
    struct Automations {
        automations: Vec<Automation>,
    }
    #[derive(Deserialize)]
    struct Automation {
        id: String,
    }
    #[derive(Deserialize)]
    struct Runs {
        runs: Vec<OneRun>,
    }
    #[derive(Deserialize)]
    struct OneRun {
        session_id: Option<String>,
    }
    let mut found = BTreeSet::new();
    let all = "/api/automations?include_archived=true";
    let Some(body) = old.get(all).await? else {
        return Ok(found);
    };
    let all: Automations = parse(&body, "list of automations")?;
    for one in all.automations {
        let runs = format!("/api/automations/{}/runs?limit=200", segment(&one.id));
        if let Some(body) = old.get(&runs).await? {
            let runs: Runs = parse(&body, "list of runs")?;
            found.extend(runs.runs.into_iter().filter_map(|run| run.session_id));
        }
    }
    Ok(found)
}

/// A list row that also says what is missing.
fn noted(row: &RawValue, notes: &[String]) -> Result<Box<RawValue>> {
    let Some(open) = row.get().strip_suffix('}').filter(|_| !notes.is_empty()) else {
        return Ok(row.to_owned());
    };
    let notes = serde_json::to_string(notes)?;
    Ok(RawValue::from_string(format!(
        "{open},\"archive_notes\":{notes}}}"
    ))?)
}

pub fn rows(listing: &[Box<RawValue>]) -> Result<Vec<Row>> {
    listing
        .iter()
        .map(|row| readable(serde_json::from_str(row.get()), "session list"))
        .collect()
}

pub async fn export(old: &mut Old, options: &Options) -> Result<Outcome> {
    ensure!(
        options.allow_unreadable.len() <= MOST_REFUSED,
        "at most {MOST_REFUSED} sessions may be named as unreadable"
    );
    let files = Files::open(&options.archive, options.keep_free)?;
    let previous = Archive::open(&files.root).ok().map(|a| a.manifest);
    let listing = old.listing().await?;
    let rows = rows(&listing.rows)?;
    if rows.is_empty() {
        return stop("the server listed no sessions");
    }
    let listed: BTreeSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    ensure!(
        listed.len() == rows.len(),
        "the server listed a session twice"
    );
    if let Some(id) = options
        .allow_unreadable
        .iter()
        .find(|id| !listed.contains(id.as_str()) && *id != AUTOMATIONS)
    {
        bail!("{id} is not in the server's list");
    }
    let mut gone: BTreeSet<String> = BTreeSet::new();
    // The server names only its latest runs. The archive remembers earlier ones.
    let mut automation: BTreeSet<String> = BTreeSet::new();
    if let Some(manifest) = &previous {
        gone.extend(manifest.sessions.iter().map(|s| s.id.clone()));
        gone.retain(|id| !listed.contains(id.as_str()));
        if gone.len() > 10 && gone.len() * 20 > manifest.sessions.len() && !options.accept_removed {
            return stop(format!(
                "{} archived sessions are gone from the server's list; accept this explicitly",
                gone.len()
            ));
        }
        for one in &manifest.left_out {
            if !listed.contains(one.id.as_str()) {
                let set = match one.reason {
                    Reason::Automation => &mut automation,
                    _ => &mut gone,
                };
                set.insert(one.id.clone());
            }
        }
    }
    for row in &rows {
        let named = [
            &row.parent_session_id,
            &row.sidebar_parent_id,
            &row.continued_from,
            &row.forked_from,
        ];
        gone.extend(
            named
                .into_iter()
                .flatten()
                .filter(|id| !listed.contains(id.as_str()))
                .cloned(),
        );
    }
    let counted = counted(old).await?;
    let mut held: BTreeSet<String> = rows
        .iter()
        .filter(|row| row.refused().is_none())
        .map(|row| row.id.clone())
        .collect();
    let mut refusals = Refusals {
        options,
        files: &files,
        others: held.iter().cloned().collect(),
        names: Vec::new(),
        sessions: BTreeSet::new(),
    };
    let mut named = rows.len() as u64;
    match automation_runs(old).await {
        Ok(runs) => {
            for id in runs {
                if !listed.contains(id.as_str()) && info(old, &id).await?.is_some() {
                    named += 1;
                    automation.insert(id);
                }
            }
        }
        // Those that nothing else names stay visible as a number.
        Err(error) => refusals.leave_out(old, AUTOMATIONS, "", error).await?,
    }
    gone.retain(|id| !automation.contains(id));
    let (mut read, mut unchanged, mut unsettled, mut with_notes) = (0, 0, 0, 0);
    // A session that vanishes can be the earlier part of one read before it.
    // Then the others are looked at once more. Unchanged ones cost one request.
    let records = loop {
        let mut records = BTreeMap::new();
        let mut vanished = BTreeSet::new();
        for (at, row) in rows.iter().filter(|r| held.contains(&r.id)).enumerate() {
            files.room()?;
            let old_record = (!options.fresh)
                .then(|| earlier(&files.root, &row.id))
                .flatten();
            let (name, known) = old_record.unzip();
            let mut run = Run {
                old,
                refusals: &mut refusals,
                files: &files,
                held: &held,
            };
            let found = match run.session(&row.id, known).await {
                Ok(found) => found,
                Err(error) => {
                    let out = &mut run.refusals;
                    out.leave_out(run.old, &row.id, "", error).await?;
                    let kept = run.kept(&row.id)?;
                    if kept.is_none() {
                        run.refusals.sessions.insert(row.id.clone());
                    }
                    kept.map(|record| (record, true))
                }
            };
            let Some((record, changed)) = found else {
                vanished.insert(row.id.clone());
                continue;
            };
            if !refusals.holds(&row.id) {
                refusals.readable(&row.id)?;
            }
            let name = match name.filter(|_| !changed) {
                Some(name) => name,
                None => {
                    let name = files.put(&serde_json::to_vec(&record)?)?;
                    let done = Done {
                        id: row.id.clone(),
                        record: name.clone(),
                    };
                    files.write(&work(&row.id), &serde_json::to_vec(&done)?)?;
                    name
                }
            };
            if changed {
                read += 1;
            } else {
                unchanged += 1;
            }
            records.insert(row.id.clone(), (name, record));
            if (at + 1) % 25 == 0 {
                eprintln!(
                    "{} of {} sessions, {} requests, {} MB read",
                    at + 1,
                    held.len(),
                    old.requests,
                    old.received / 1_000_000
                );
            }
        }
        let broken = records
            .values()
            .flat_map(|(_, r)| &r.hops)
            .any(|(id, hop)| hop.stream.is_none() && vanished.contains(id));
        held.retain(|id| !vanished.contains(id));
        if !broken {
            break records;
        }
        (read, unchanged) = (0, 0);
    };

    let mut attached = BTreeMap::new();
    let mut missing = BTreeSet::new();
    for name in records.values().flat_map(|(_, r)| &r.attachments) {
        if attached.contains_key(name) || missing.contains(name) {
            continue;
        }
        files.room()?;
        let mut run = Run {
            old,
            refusals: &mut refusals,
            files: &files,
            held: &held,
        };
        match run.attachment(name).await? {
            Some(object) => {
                attached.insert(name.clone(), object);
            }
            None => {
                missing.insert(name.clone());
            }
        }
    }

    let mut left_out = Vec::new();
    let mut not_copied = Texts::default();
    let mut sessions = Vec::new();
    let mut shown = Vec::new();
    let mut names = BTreeSet::new();
    for (row, raw) in rows.iter().zip(&listing.rows) {
        if let Some((name, record)) = records.get(&row.id) {
            unsettled += u64::from(!record.settled);
            with_notes += u64::from(!record.notes.is_empty());
            let info: Info = parse(record.info.get().as_bytes(), "session details")?;
            if info.queue_count + info.drafts_count > 0 {
                not_copied.sessions += 1;
                not_copied.waiting += info.queue_count;
                not_copied.unsent += info.drafts_count;
            }
            sessions.push(Entry {
                id: row.id.clone(),
                record: name.clone(),
                events: record.events.count,
                server_events: record.server_events,
                digest: record.events.digest.clone(),
                notes: record.notes.clone(),
            });
            shown.push(noted(raw, &record.notes)?);
            names.insert(name.clone());
            let hops = record.hops.values().filter_map(|h| h.stream.as_ref());
            for stream in std::iter::once(&record.events)
                .chain(record.children.values())
                .chain(hops)
            {
                names.extend(stream.object.clone());
            }
        } else {
            let reason = row.refused().unwrap_or_else(|| {
                if refusals.sessions.contains(&row.id) {
                    Reason::Refused
                } else {
                    Reason::Vanished
                }
            });
            left_out.push(LeftOut {
                id: row.id.clone(),
                reason,
                listed: true,
            });
        }
    }
    for (ids, reason) in [(automation, Reason::Automation), (gone, Reason::Deleted)] {
        left_out.extend(ids.into_iter().map(|id| LeftOut {
            id,
            reason,
            listed: false,
        }));
    }
    let rows_object = files.put(&serde_json::to_vec(&shown)?)?;
    let state = files.put(&serde_json::to_vec(&listing.state)?)?;
    names.extend([rows_object.clone(), state.clone()]);
    names.extend(attached.values().cloned());
    let other_count = sessions
        .iter()
        .filter(|s| s.events != s.server_events)
        .count() as u64;
    let manifest = Manifest {
        format: FORMAT,
        digest: String::new(),
        made_ms: now_ms(),
        listed: rows.len() as u64,
        counted,
        unnamed: counted.saturating_sub(named),
        rows: rows_object,
        state,
        sessions,
        left_out,
        attachments: attached,
        missing_attachments: missing,
        objects: sizes(&files.root, &names)?,
    }
    .seal()?;
    // Published only after everything was read back from the disk.
    let archive = Archive::load(&files.root, manifest)?;
    archive
        .verify()
        .context("the new archive is damaged and was not published; read everything again")?;
    let manifest = archive.manifest;
    files.write(archive::MANIFEST, &serde_json::to_vec(&manifest)?)?;
    Ok(Outcome {
        totals: manifest.totals(),
        listed: manifest.listed,
        counted,
        left_out: manifest.reasons(),
        read,
        unchanged,
        unsettled,
        other_count,
        unnamed: manifest.unnamed,
        not_copied,
        refused: refusals.names,
        with_notes,
        missing_attachments: manifest.missing_attachments.len() as u64,
        requests: old.requests,
        received: old.received,
    })
}
