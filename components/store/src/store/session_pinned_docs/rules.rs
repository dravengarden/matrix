//! What a change of the pinned documents does, without a database. The tables
//! of the main Store use the same rules for one document; a user's actor
//! decides over all documents of its user.
use std::collections::HashSet;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{
    MAX_ACTIVE_PINS_PER_SESSION, MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER, MAX_SNAPSHOT_BYTES,
    PinnedDocError, PinnedDocInput, PinnedDocPlacementUpdate, PinnedDocRevision, PinnedDocStatus,
    SessionPinnedDoc,
};
use crate::store::NullableFieldUpdate;

pub(super) struct Snapshot<'a> {
    pub sha256: String,
    pub bytes: &'a [u8],
    pub truncated: bool,
}

impl<'a> Snapshot<'a> {
    pub(super) fn prepare(content: &'a str, truncated: bool) -> Self {
        let end = content.floor_char_boundary(content.len().min(MAX_SNAPSHOT_BYTES));
        let bytes = &content.as_bytes()[..end];
        Self {
            sha256: format!("{:x}", Sha256::digest(bytes)),
            bytes,
            truncated: truncated || end < content.len(),
        }
    }

    pub(super) fn meta(&self, now_ms: i64) -> Result<SnapshotMeta> {
        Ok(SnapshotMeta {
            sha256: self.sha256.clone(),
            byte_len: i64::try_from(self.bytes.len())?,
            truncated: self.truncated,
            created_at_ms: now_ms,
        })
    }
}

impl SessionPinnedDoc {
    pub(super) fn new(
        id: String,
        owner: &str,
        session: &str,
        input: &PinnedDocInput,
        sha256: &str,
        now_ms: i64,
    ) -> Self {
        Self {
            id,
            owner_user_id: owner.to_owned(),
            session_id: Some(session.to_owned()),
            presented_by: input.presented_by,
            status: PinnedDocStatus::Active,
            source_kind: input.source_kind,
            title: input.title.clone(),
            title_source: input.title_source,
            summary: input.summary.clone(),
            change_id: input.change_id.clone(),
            workspace_path: input.workspace_path.clone(),
            message_id: input.message_id.clone(),
            draft_id: input.draft_id.clone(),
            resource_plugin_id: input.resource_plugin_id.clone(),
            resource_kind: input.resource_kind.clone(),
            resource_uri: input.resource_uri.clone(),
            resource_key: input.resource_key.clone(),
            machine_id: input.revision.machine_id.clone(),
            branch: input.revision.branch.clone(),
            worktree_head_sha: input.revision.worktree_head_sha.clone(),
            closed_commit_sha: input.revision.closed_commit_sha.clone(),
            revision_label: input.revision.revision_label.clone(),
            spec_digest: input.revision.spec_digest.clone(),
            snapshot_sha: sha256.to_owned(),
            previous_snapshot_sha: None,
            promoted_to_sidebar: false,
            sidebar_folder_id: String::new(),
            trashed_at_ms: None,
            card_id: None,
            card_event_seq: None,
            request_feedback: input.request_feedback,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        }
    }

    pub(super) fn update_presentation(
        &mut self,
        input: &PinnedDocInput,
        sha256: &str,
        now_ms: i64,
    ) {
        self.presented_by = input.presented_by;
        self.source_kind = input.source_kind;
        self.title.clone_from(&input.title);
        self.title_source = input.title_source;
        self.summary.clone_from(&input.summary);
        self.change_id.clone_from(&input.change_id);
        self.workspace_path.clone_from(&input.workspace_path);
        self.message_id.clone_from(&input.message_id);
        self.draft_id.clone_from(&input.draft_id);
        self.resource_plugin_id
            .clone_from(&input.resource_plugin_id);
        self.resource_kind.clone_from(&input.resource_kind);
        self.resource_uri.clone_from(&input.resource_uri);
        self.resource_key.clone_from(&input.resource_key);
        self.request_feedback = input.request_feedback;
        self.refresh(&input.revision, sha256, now_ms);
    }

    pub(super) fn refresh(&mut self, revision: &PinnedDocRevision, sha256: &str, now_ms: i64) {
        // Re-reading identical bytes must not erase the useful previous diff.
        if self.snapshot_sha != sha256 {
            self.previous_snapshot_sha =
                Some(std::mem::replace(&mut self.snapshot_sha, sha256.to_owned()));
        }
        self.machine_id.clone_from(&revision.machine_id);
        self.branch.clone_from(&revision.branch);
        self.worktree_head_sha
            .clone_from(&revision.worktree_head_sha);
        if self.closed_commit_sha.is_none() {
            self.closed_commit_sha
                .clone_from(&revision.closed_commit_sha);
        }
        self.revision_label.clone_from(&revision.revision_label);
        self.spec_digest.clone_from(&revision.spec_digest);
        self.updated_at_ms = now_ms;
    }

    pub(super) fn update_placement(&mut self, update: &PinnedDocPlacementUpdate) {
        if let Some(status) = update.status {
            self.status = status;
        }
        if let Some(promoted) = update.promoted_to_sidebar {
            self.promoted_to_sidebar = promoted;
        }
        if let Some(folder) = &update.sidebar_folder_id {
            self.sidebar_folder_id.clone_from(folder);
        }
        if let NullableFieldUpdate::Set(trashed) = update.trashed_at_ms {
            self.trashed_at_ms = trashed;
        }
        if self.closed_commit_sha.is_none() {
            self.closed_commit_sha.clone_from(&update.closed_commit_sha);
        }
        if let NullableFieldUpdate::Set(card_id) = &update.card_id {
            self.card_id.clone_from(card_id);
        }
        if let NullableFieldUpdate::Set(seq) = update.card_event_seq {
            self.card_event_seq = seq;
        }
    }
}

/// A snapshot without its text.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SnapshotMeta {
    pub sha256: String,
    pub byte_len: i64,
    pub truncated: bool,
    pub created_at_ms: i64,
}

/// A command for one user's actor. Its text is already an Object.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// A new document, or a new presentation of one that is there.
    PinPresent {
        id: String,
        is_new: bool,
        session: String,
        input: Box<PinnedDocInput>,
        snapshot: SnapshotMeta,
        now_ms: i64,
    },
    PinRefresh {
        id: String,
        revision: PinnedDocRevision,
        snapshot: SnapshotMeta,
        now_ms: i64,
    },
    PinPlace {
        id: String,
        update: PinnedDocPlacementUpdate,
        now_ms: i64,
    },
    PinDelete {
        id: String,
    },
    PinExpire {
        cutoff_ms: i64,
    },
    PinClearFolder {
        folder: String,
        now_ms: i64,
    },
    /// These sessions were purged.
    PinForget {
        sessions: Vec<String>,
        now_ms: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Doc(Box<SessionPinnedDoc>),
    /// How many documents the command changed.
    Count(u64),
    Refused(PinnedDocError),
}

/// All pinned documents of one user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pins {
    pub docs: Vec<SessionPinnedDoc>,
    pub snapshots: Vec<SnapshotMeta>,
}

/// What `command` answers and leaves behind, or None if it changes nothing.
///
/// # Errors
/// When the command cannot be right, whatever the documents are.
pub fn decide(owner: &str, before: &Pins, command: &Command) -> Result<(Reply, Option<Pins>)> {
    let mut after = before.clone();
    match after.apply(owner, command) {
        Ok(reply) => Ok((reply, (after != *before).then_some(after))),
        Err(error) => match error.downcast_ref::<PinnedDocError>() {
            Some(refused) => Ok((Reply::Refused(*refused), None)),
            None => Err(error),
        },
    }
}

impl Pins {
    fn apply(&mut self, owner: &str, command: &Command) -> Result<Reply> {
        match command {
            Command::PinPresent {
                id,
                is_new,
                session,
                input,
                snapshot,
                now_ms,
            } => {
                let sha256 = &snapshot.sha256;
                let doc = if *is_new {
                    self.check_active_slot(session)?;
                    ensure!(self.docs.iter().all(|doc| doc.id != *id), "ID is in use");
                    let id = id.clone();
                    let doc = SessionPinnedDoc::new(id, owner, session, input, sha256, *now_ms);
                    self.docs.push(doc.clone());
                    doc
                } else {
                    let doc = self.doc(id)?;
                    if doc.session_id.as_ref() != Some(session) {
                        return Err(PinnedDocError::NotFound.into());
                    }
                    doc.update_presentation(input, sha256, *now_ms);
                    doc.clone()
                };
                self.put_snapshot(snapshot);
                if *is_new && self.referenced_bytes() > MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER {
                    return Err(PinnedDocError::SnapshotBudgetExceeded.into());
                }
                self.collect_snapshots();
                Ok(Reply::Doc(Box::new(doc)))
            }
            Command::PinRefresh {
                id,
                revision,
                snapshot,
                now_ms,
            } => {
                let doc = self.doc(id)?;
                if doc.session_id.is_none() {
                    return Err(PinnedDocError::Detached.into());
                }
                doc.refresh(revision, &snapshot.sha256, *now_ms);
                let doc = doc.clone();
                self.put_snapshot(snapshot);
                self.collect_snapshots();
                Ok(Reply::Doc(Box::new(doc)))
            }
            Command::PinPlace { id, update, now_ms } => self.place(id, update, *now_ms),
            Command::PinDelete { id } => Ok(self.remove(|doc| doc.id == *id)),
            Command::PinExpire { cutoff_ms } => Ok(self.remove(|doc| expired(doc, *cutoff_ms))),
            Command::PinClearFolder { folder, now_ms } => {
                let mut count = 0;
                for doc in &mut self.docs {
                    if doc.sidebar_folder_id == *folder {
                        doc.sidebar_folder_id.clear();
                        doc.updated_at_ms = *now_ms;
                        count += 1;
                    }
                }
                Ok(Reply::Count(count))
            }
            Command::PinForget { sessions, now_ms } => {
                let gone = |doc: &SessionPinnedDoc| {
                    let session = doc.session_id.as_ref();
                    session.is_some_and(|session| sessions.contains(session))
                };
                let removed = self.remove(|doc| gone(doc) && !doc.promoted_to_sidebar);
                for doc in &mut self.docs {
                    if gone(doc) {
                        doc.session_id = None;
                        doc.updated_at_ms = *now_ms;
                    }
                }
                Ok(removed)
            }
        }
    }

    fn place(&mut self, id: &str, update: &PinnedDocPlacementUpdate, now_ms: i64) -> Result<Reply> {
        let before = self.doc(id)?.clone();
        if before.status == PinnedDocStatus::Unpinned
            && update.status == Some(PinnedDocStatus::Active)
            && let Some(session) = &before.session_id
        {
            self.check_active_slot(session)?;
        }
        let doc = self.doc(id)?;
        doc.update_placement(update);
        if doc.session_id.is_none() && !doc.promoted_to_sidebar {
            return Err(PinnedDocError::Detached.into());
        }
        if *doc != before {
            doc.updated_at_ms = now_ms;
        }
        Ok(Reply::Doc(Box::new(doc.clone())))
    }

    fn doc(&mut self, id: &str) -> Result<&mut SessionPinnedDoc> {
        let doc = self.docs.iter_mut().find(|doc| doc.id == id);
        doc.ok_or_else(|| PinnedDocError::NotFound.into())
    }

    pub(super) fn check_active_slot(&self, session: &str) -> Result<()> {
        let active = self.docs.iter().filter(|doc| {
            doc.session_id.as_deref() == Some(session) && doc.status == PinnedDocStatus::Active
        });
        if i64::try_from(active.count())? >= MAX_ACTIVE_PINS_PER_SESSION {
            return Err(PinnedDocError::ActiveLimit.into());
        }
        Ok(())
    }

    /// Equal bytes are one snapshot. It counts as cut as long as one of its
    /// documents was longer, or a part could be approved as the whole.
    fn put_snapshot(&mut self, new: &SnapshotMeta) {
        let stored = self.snapshots.iter_mut();
        match stored.into_iter().find(|old| old.sha256 == new.sha256) {
            Some(old) => old.truncated |= new.truncated,
            None => self.snapshots.push(new.clone()),
        }
    }

    fn referenced(&self) -> HashSet<&String> {
        let docs = self.docs.iter();
        docs.flat_map(|doc| [Some(&doc.snapshot_sha), doc.previous_snapshot_sha.as_ref()])
            .flatten()
            .collect()
    }

    fn referenced_bytes(&self) -> i64 {
        let referenced = self.referenced();
        let snapshots = self.snapshots.iter();
        snapshots
            .filter(|snapshot| referenced.contains(&snapshot.sha256))
            .map(|snapshot| snapshot.byte_len)
            .sum()
    }

    fn collect_snapshots(&mut self) {
        let mut snapshots = std::mem::take(&mut self.snapshots);
        let referenced = self.referenced();
        snapshots.retain(|snapshot| referenced.contains(&snapshot.sha256));
        self.snapshots = snapshots;
    }

    fn remove(&mut self, gone: impl Fn(&SessionPinnedDoc) -> bool) -> Reply {
        let before = self.docs.len();
        self.docs.retain(|doc| !gone(doc));
        self.collect_snapshots();
        Reply::Count((before - self.docs.len()) as u64)
    }
}

/// Unpinned for long enough, and not in the sidebar.
pub(super) fn expired(doc: &SessionPinnedDoc, cutoff_ms: i64) -> bool {
    doc.status == PinnedDocStatus::Unpinned
        && !doc.promoted_to_sidebar
        && doc.updated_at_ms <= cutoff_ms
}
