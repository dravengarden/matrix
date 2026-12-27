use crate::{
    Chunk, MANIFEST, MAX_MANIFEST, MAX_OBJECT, Manifest, Record, Stream, Sum, digest, is_digest,
    number, object, open_file, read_object,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::value::RawValue;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub struct Archive {
    root: PathBuf,
    pub manifest: Manifest,
    pub rows: Vec<Box<RawValue>>,
    pub state: Box<RawValue>,
    index: BTreeMap<String, usize>,
}

/// Which conversation of a session.
#[derive(Clone, Copy, Debug)]
pub enum Part<'a> {
    Main,
    Hop(&'a str),
    Child(&'a str),
}

/// `first` and `last` are the borders of the whole conversation, 0 without
/// events. The page reaches the start when its first event is `first`.
#[derive(Debug, Default, Serialize)]
pub struct Page {
    pub events: Vec<Box<RawValue>>,
    pub first: u64,
    pub last: u64,
}

impl Archive {
    /// Refuses an unfinished or visibly damaged archive. Reads the manifest and
    /// checks that every object exists with its size. [`Self::verify`] also
    /// reads their contents.
    pub fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize().context("the archive does not exist")?;
        let access = fs::metadata(&root)?.permissions().mode();
        ensure!(
            access & 0o077 == 0,
            "the archive directory is open to other users"
        );
        let file = match open_file(&root.join(MANIFEST)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                bail!("incomplete archive: no export has finished")
            }
            Err(e) => return Err(e).context("the archive manifest cannot be opened"),
        };
        let mut text = Vec::new();
        file.take(MAX_MANIFEST).read_to_end(&mut text)?;
        let manifest: Manifest = serde_json::from_slice(&text)
            .context("damaged archive: the manifest cannot be read")?;
        Self::load(&root, manifest)
    }

    /// The archive that a manifest describes, before or after it is in place.
    pub fn load(root: &Path, manifest: Manifest) -> Result<Self> {
        let root = root.to_owned();
        manifest.check()?;
        for (name, size) in &manifest.objects {
            let found = fs::symlink_metadata(object(&root, name)?)
                .ok()
                .filter(fs::Metadata::is_file)
                .with_context(|| format!("incomplete archive: object {name} is missing"))?;
            ensure!(
                found.len() == *size,
                "damaged archive: object {name} has a wrong size"
            );
        }
        let rows: Vec<Box<RawValue>> =
            serde_json::from_slice(&read_object(&root, &manifest.rows, MAX_OBJECT)?)?;
        ensure!(
            rows.len() == manifest.sessions.len(),
            "damaged archive: list and manifest differ"
        );
        let state = serde_json::from_slice(&read_object(&root, &manifest.state, MAX_OBJECT)?)?;
        let index = manifest
            .sessions
            .iter()
            .enumerate()
            .map(|(at, session)| (session.id.clone(), at))
            .collect();
        Ok(Self {
            root,
            manifest,
            rows,
            state,
            index,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The position of a session in the list.
    pub fn position(&self, session: &str) -> Option<usize> {
        self.index.get(session).copied()
    }

    /// `None` for a session that is not in the archive.
    pub fn record(&self, session: &str) -> Result<Option<Record>> {
        let Some(at) = self.position(session) else {
            return Ok(None);
        };
        let bytes = read_object(&self.root, &self.manifest.sessions[at].record, MAX_OBJECT)?;
        let record: Record = serde_json::from_slice(&bytes)
            .context("damaged archive: a session record cannot be read")?;
        ensure!(
            record.id == session,
            "damaged archive: a record belongs to another session"
        );
        Ok(Some(record))
    }

    /// The page of events before a number, or the newest page.
    pub fn page(&self, session: &str, part: Part<'_>, before: Option<u64>) -> Result<Option<Page>> {
        let Some(record) = self.record(session)? else {
            return Ok(None);
        };
        match part {
            Part::Main => self.cut(&record.events, u64::MAX, before).map(Some),
            Part::Child(id) => match record.children.get(id) {
                Some(stream) => self.cut(stream, u64::MAX, before).map(Some),
                None => Ok(None),
            },
            Part::Hop(id) => {
                let Some(hop) = record.hops.get(id) else {
                    return Ok(None);
                };
                let shared;
                let stream = match &hop.stream {
                    Some(stream) => stream,
                    None => {
                        shared = self
                            .record(id)?
                            .context("damaged archive: an earlier conversation is missing")?;
                        &shared.events
                    }
                };
                self.cut(stream, hop.before, before).map(Some)
            }
        }
    }

    fn cut(&self, stream: &Stream, end: u64, before: Option<u64>) -> Result<Page> {
        let chunks = &stream.chunks[..stream.chunks.partition_point(|c| c.first < end)];
        let (Some(oldest), Some(newest)) = (chunks.first(), chunks.last()) else {
            return Ok(Page::default());
        };
        let below = |chunk, limit| -> Result<Vec<_>> {
            let mut events = self.chunk(stream, chunk)?;
            let mut keep = events.len();
            while keep > 0 && number(&events[keep - 1])? >= limit {
                keep -= 1;
            }
            events.truncate(keep);
            Ok(events)
        };
        // A border inside the newest chunk decides the last number.
        let last = if newest.last < end {
            newest.last
        } else {
            number(
                below(newest, end)?
                    .last()
                    .context("damaged archive: an event is missing")?,
            )?
        };
        let limit = before.unwrap_or(end).min(end);
        let events = match chunks[..chunks.partition_point(|c| c.first < limit)].last() {
            Some(chunk) => below(chunk, limit)?,
            None => Vec::new(),
        };
        Ok(Page {
            events,
            first: oldest.first,
            last,
        })
    }

    fn chunk(&self, stream: &Stream, chunk: &Chunk) -> Result<Vec<Box<RawValue>>> {
        let name = stream
            .object
            .as_deref()
            .context("damaged archive: events without an object")?;
        ensure!(
            chunk.length <= MAX_OBJECT,
            "damaged archive: a page is too large"
        );
        let mut file = open_file(&object(&self.root, name)?)
            .with_context(|| format!("incomplete archive: object {name} is missing"))?;
        file.seek(SeekFrom::Start(chunk.offset))?;
        let mut bytes = Vec::new();
        file.take(chunk.length).read_to_end(&mut bytes)?;
        ensure!(
            digest(&bytes) == chunk.digest,
            "damaged archive: a page of object {name} does not match its digest"
        );
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// `None` for a name that is not in the archive.
    pub fn attachment(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match self.manifest.attachments.get(name) {
            Some(object) => read_object(&self.root, object, MAX_OBJECT).map(Some),
            None => Ok(None),
        }
    }

    /// Read everything and compare it with every count and digest.
    pub fn verify(&self) -> Result<()> {
        let mut used: BTreeSet<&str> = [&*self.manifest.rows, &*self.manifest.state].into();
        used.extend(self.manifest.attachments.values().map(String::as_str));
        let mut streams = BTreeSet::new();
        for entry in &self.manifest.sessions {
            let record = self
                .record(&entry.id)?
                .context("damaged archive: a record is missing")?;
            ensure!(
                record.events.count == entry.events
                    && record.events.digest == entry.digest
                    && record.server_events == entry.server_events
                    && record.notes == entry.notes,
                "damaged archive: record and manifest differ"
            );
            for name in &record.attachments {
                ensure!(
                    self.manifest.attachments.contains_key(name)
                        || self.manifest.missing_attachments.contains(name),
                    "incomplete archive: an attachment is not accounted for"
                );
            }
            for (id, hop) in &record.hops {
                ensure!(
                    hop.stream.is_some() || self.position(id).is_some(),
                    "incomplete archive: an earlier conversation is missing"
                );
            }
            used.insert(&entry.record);
            for stream in std::iter::once(&record.events)
                .chain(record.children.values())
                .chain(record.hops.values().filter_map(|hop| hop.stream.as_ref()))
            {
                self.check(stream)?;
                streams.extend(stream.object.clone());
            }
        }
        used.extend(streams.iter().map(String::as_str));
        ensure!(
            used.iter().copied().eq(self.manifest.objects.keys()),
            "damaged archive: the manifest does not name the objects in use"
        );
        for name in self.manifest.attachments.values() {
            read_object(&self.root, name, MAX_OBJECT)?;
        }
        Ok(())
    }

    fn check(&self, stream: &Stream) -> Result<()> {
        let mut sum = Sum::default();
        for chunk in stream.chunks.iter().rev() {
            let events = self.chunk(stream, chunk)?;
            ensure!(
                events.len() as u64 == chunk.count
                    && sum.add(&events)? == Some((chunk.first, chunk.last)),
                "damaged archive: a page and its index differ"
            );
        }
        let (count, digest) = sum.finish();
        ensure!(
            is_digest(&stream.digest) && count == stream.count && digest == stream.digest,
            "damaged archive: a conversation does not match its digest"
        );
        Ok(())
    }
}
