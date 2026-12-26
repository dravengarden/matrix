//! Unmounted delivery history contract. A caller supplies the authoritative
//! scope and a reader bound to its transaction. A cursor supplies no rights.

pub use crate::matrix_session_rules::delivery_history::*;
use crate::{
    agent_model::NoticeKind,
    matrix_session_rules::work::NoticeSource,
    session_rows::history::{self, History, ReadError},
};
use serde::{Deserialize, Serialize};

pub use history::Scope;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    pub accepted_ms: i64,
    pub item: Item,
}

pub type Page = history::Page<Key, Entry>;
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
    /// Refuse changed input under the same operation.
    fn record_acceptance(&mut self, receipt: Receipt) -> Result<Receipt, Denial>;

    /// Record possible delivery before any handoff.
    /// # Errors
    /// Refuse stale targets, repeats and unproved retries.
    fn record_attempt(&mut self, attempt: Attempt) -> Result<(), Denial>;

    /// # Errors
    /// Refuse evidence that cannot be attributed to this attempt.
    fn record_evidence(&mut self, evidence: Evidence) -> Result<(), Denial>;

    /// # Errors
    /// Refuse an unverified removal or a copy missing any block or pin.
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

/// Validate the projected row against its index key before returning it.
///
/// # Errors
/// Reject mixed versions, out-of-scope rows and inconsistent projections.
pub fn read_entry(scope: &Scope, key: &Key, entry: Entry) -> Result<Entry, Denial> {
    if entry.item != key.item {
        return Err(Denial::Unavailable);
    }
    if entry.accepted_ms != key.accepted_ms
        || entry.revision > scope.revision
        || scope.session.as_ref().is_some_and(|(id, incarnation)| {
            *id != entry.item.session || *incarnation != entry.item.incarnation
        })
        || (scope.notices_only && !matches!(entry.producer, Producer::Notice(_)))
    {
        return Err(Denial::Unavailable);
    }
    Ok(entry)
}

struct Checked<'a, R>(&'a R);

impl<R: History<Key, Entry>> History<Key, Entry> for Checked<'_, R> {
    fn scan(
        &self,
        scope: &Scope,
        after: Option<&Key>,
        count: usize,
    ) -> Result<Vec<(Key, Entry)>, ReadError> {
        self.0
            .scan(scope, after, count)?
            .into_iter()
            .map(|(key, entry)| {
                let row = read_entry(scope, &key, entry).map_err(|_| ReadError::Unavailable)?;
                Ok((key, row))
            })
            .collect()
    }
}

/// # Errors
/// A failed read gives no partial page or permission to retry a delivery.
pub fn history_page(
    reader: &impl History<Key, Entry>,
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

#[cfg(test)]
pub mod fixtures;
#[cfg(test)]
mod tests;
