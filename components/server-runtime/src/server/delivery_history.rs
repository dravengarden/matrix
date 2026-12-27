//! Unmounted delivery history contract. A caller supplies the authoritative
//! scope and a reader bound to its transaction. A cursor supplies no rights.

pub use crate::matrix_session_rules::delivery_history::*;
use crate::{
    agent_model::NoticeKind,
    matrix_session_rules::work::NoticeSource,
    session_rows::history::{self, History, ReadError},
};
use serde::{Deserialize, Serialize};

use crate::matrix_session_rules::proof::Proof;
pub use history::{Generation, Reader, Revision, Scope};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    pub accepted_ms: i64,
    pub item: Item,
}

/// Data from an authorized index. None means the indexed payload failed to decode.
#[derive(Debug, Clone)]
pub struct Record {
    pub owner: String,
    pub personal_draft: Option<String>,
    pub entry: Option<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Row {
    Item {
        entry: Box<Entry>,
        #[serde(skip_serializing_if = "Option::is_none")]
        copy: Option<CopyToDraft>,
    },
    InconsistentRow {
        key: Key,
    },
}

pub type Page = history::Page<Key, Row>;
pub type Cursor = history::Cursor<Key>;

/// Query fields for the GET shape. Owner and revision come from the reader.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub session: Option<String>,
    pub notices_only: bool,
    pub limit: u16,
    /// Encoded continuation, decoded before comparing the full scope.
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub provider: String,
    pub named: bool,
    pub machine: String,
    pub release: String,
    pub retired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub scope: Scope,
    pub bindings: Vec<Binding>,
    pub producers: Vec<Producer>,
    pub per_machine_revocation_live: bool,
    pub exact_stop: bool,
    pub recovery_ready: bool,
}

/// The owner must verify this evidence inside the same commit as retirement.
/// Expiry, Clear and acknowledgement do not supply removal evidence.
pub enum Retirement {
    PersonDeletedItem { operation: String },
    PersonPurgedSession { operation: String },
    VerifiedReadableCopy { reference: String },
}

/// Interface for a single owning transaction. No implementation is installed.
pub trait OwnerTransaction {
    /// # Errors
    /// Refuse a changed owner, binding or revision.
    fn capabilities_at(&self, scope: &Scope) -> Result<Capabilities, Denial>;

    /// Return the original receipt on an identical repeat.
    /// # Errors
    /// Refuse changed caller input under the same operation. Compare before
    /// resolving the current worker, target or attachment pins.
    fn record_acceptance(&mut self, receipt: Receipt) -> Result<Acceptance, Denial>;

    /// Record possible delivery before any handoff.
    /// # Errors
    /// Refuse stale targets, repeats and unproved retries.
    fn record_attempt(&mut self, attempt: Attempt) -> Result<(), Denial>;

    /// # Errors
    /// Refuse evidence that cannot be attributed to this attempt. An ACK
    /// for the same command bars retry even from another worker.
    fn record_evidence(&mut self, report: Report) -> Result<Proof, Denial>;

    /// # Errors
    /// Compare item, version and expected revision before parking. Refuse
    /// any decrease in the absolute charged count and advance the revision
    /// atomically with a successful park.
    fn park(&mut self, disposition: Park) -> Result<(), Denial>;

    /// # Errors
    /// Refuse if the exact command is no longer current.
    fn stop(&mut self, target: &ExactStop) -> Result<(), Denial>;

    /// # Errors
    /// Refuse every removal while the outcome is open, including a person's
    /// session purge. Once closed require verified removal or a complete copy.
    fn retire_body(&mut self, item: &Item, proof: Retirement) -> Result<(), Denial>;
}

/// Inventory only. A classification never grants admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Personal,
    Queue,
    Timer,
    Transfer,
    Supervision,
    CurrentTurn,
    Widget,
    External,
    Notice(NoticeKind),
}

/// Match the stored source and the independently observed kind.
///
/// # Errors
/// Any missing, unexpected or different notice kind is refused.
pub fn classify(producer: Producer, actual: Option<NoticeKind>) -> Result<Route, Denial> {
    use Producer as P;
    let route = match producer {
        P::Person => Route::Personal,
        P::FirstPrompt | P::Queued => Route::Queue,
        P::ScheduledDraft | P::Wakeup => Route::Timer,
        P::Transfer | P::Handover | P::Child => Route::Transfer,
        P::SupervisedWake | P::SupervisedFollowUp => Route::Supervision,
        P::Steer | P::Interrupt | P::WrapUp | P::SideQuestion => Route::CurrentTurn,
        P::WidgetClick => Route::Widget,
        P::Peer | P::Automation => Route::External,
        P::Notice(source) => Route::Notice(match source {
            NoticeSource::ManagedCall => NoticeKind::Call,
            NoticeSource::BackgroundCommand => NoticeKind::BackgroundCommand,
            NoticeSource::Subagent => NoticeKind::Subagent,
            NoticeSource::Swarm => NoticeKind::Swarm,
            NoticeSource::Workflow => NoticeKind::Workflow,
            NoticeSource::SessionNotice => NoticeKind::Peer,
            NoticeSource::ApprovalNotice => NoticeKind::Approval,
        }),
    };
    let expected = match route {
        Route::Notice(kind) => Some(kind),
        _ => None,
    };
    if actual != expected {
        return Err(Denial::NoticeMismatch);
    }
    Ok(route)
}

/// # Errors
/// Every route remains closed, including a matching notice.
pub fn may_enter(_facts: &Capabilities, _route: Route) -> Result<(), Denial> {
    Err(Denial::Closed)
}

/// Only index keys authorized by the scan may reach this projection.
/// Never expose an inconsistent payload or accept a stored action.
#[must_use]
pub fn read_entry(scope: &Scope, key: &Key, record: Record) -> Row {
    let gap = || Row::InconsistentRow { key: key.clone() };
    let Some(entry) = record.entry else {
        return gap();
    };
    if record.owner != scope.owner
        || entry.item != key.item
        || entry.accepted_ms != key.accepted_ms
        || scope.session.as_ref().is_some_and(|(id, incarnation)| {
            *id != entry.item.session || *incarnation != entry.item.incarnation
        })
        || (scope.notices_only && !matches!(entry.producer, Producer::Notice(_)))
        || entry
            .evidence
            .iter()
            .any(|e| e.attempt.item != entry.item || e.attempt.command_id != e.report.command_id)
    {
        return gap();
    }
    let authorized = matches!(&scope.reader, Reader::Person { id, can_copy: true }
        if id == &scope.owner && record.personal_draft.as_ref() == Some(id));
    let copy = (authorized
        && entry.view == View::Kept
        && entry.producer == Producer::Person
        && matches!(entry.wording, Wording::Original(_)))
    .then(|| CopyToDraft {
        original: entry.item.clone(),
        expected_revision: entry.revision,
    });
    Row::Item {
        entry: Box::new(entry),
        copy,
    }
}

struct Checked<'a, R>(&'a R);

impl<R: History<Key, Record>> History<Key, Row> for Checked<'_, R> {
    fn scan(
        &self,
        scope: &Scope,
        cutoff: Revision,
        after: Option<&Key>,
        count: usize,
    ) -> Result<Vec<(Key, Row)>, ReadError> {
        Ok(self
            .0
            .scan(scope, cutoff, after, count)?
            .into_iter()
            .map(|(key, record)| {
                let row = read_entry(scope, &key, record);
                (key, row)
            })
            .collect())
    }
}

/// # Errors
/// A failed read gives no partial page or permission to retry a delivery.
pub fn history_page(
    reader: &impl History<Key, Record>,
    scope: &Scope,
    cursor: Option<&Cursor>,
    limit: u16,
) -> Result<Page, Denial> {
    history::history_page(&Checked(reader), scope, cursor, usize::from(limit)).map_err(
        |e| match e {
            ReadError::StaleCursor => Denial::StaleRevision,
            ReadError::InvalidLimit => Denial::InvalidPage,
            ReadError::Unordered | ReadError::Unavailable => Denial::Unavailable,
        },
    )
}

#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
#[cfg(test)]
mod tests;
