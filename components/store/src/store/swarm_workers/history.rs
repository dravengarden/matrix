//! Owner-scoped text displaced by restore. There is no delivery state,
//! claim, completion ID or path from these records to the dispatch queue.
use super::{Result, Session, WorkersView, recovery};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RecoveredText {
    owner_user_id: String,
    parent_session_id: String,
    pub worker: String,
    pub turn: Option<i64>,
    pub operation: String,
    pub field: String,
    pub text: String,
}

impl RecoveredText {
    pub(super) fn stored(&self) -> Result<[String; 2]> {
        let entry = serde_json::to_string(self)?;
        Ok([crate::digest::hex_sha256(entry.as_bytes()), entry])
    }
}

impl WorkersView {
    /// Only the authenticated owner's history for the requested parent.
    pub fn recovered_text<'a>(
        &'a self,
        owner: &'a str,
        parent: &'a str,
    ) -> impl Iterator<Item = &'a RecoveredText> {
        self.history
            .iter()
            .filter(move |item| item.owner_user_id == owner && item.parent_session_id == parent)
    }

    fn current_text(&self) -> BTreeSet<RecoveredText> {
        let mut items = BTreeSet::new();
        let mut record =
            |s: &Session, turn: Option<i64>, op: &str, field: &str, text: Option<&str>| {
                if let Some(text) = text.filter(|v| !v.is_empty()) {
                    items.insert(RecoveredText {
                        owner_user_id: s.owner_user_id.clone(),
                        parent_session_id: s.parent_session_id.clone(),
                        worker: s.subagent_id.clone(),
                        turn,
                        operation: op.to_owned(),
                        field: field.to_owned(),
                        text: text.to_owned(),
                    });
                }
            };
        for s in &self.sessions {
            record(
                s,
                None,
                &s.operation_id,
                "last_report",
                s.last_report.as_deref(),
            );
            record(
                s,
                None,
                &s.operation_id,
                "last_error",
                s.last_error.as_deref(),
            );
            record(s, None, &s.operation_id, "role", Some(&s.role));
        }
        for t in &self.turns {
            // The checked snapshot has a parent for each turn and notice.
            if let Some(s) = self.session(&t.subagent_id) {
                for (field, text) in [
                    ("prompt_preview", Some(t.prompt_preview.as_str())),
                    ("report", t.report.as_deref()),
                    ("error", t.error.as_deref()),
                    ("cancel_error", t.cancel_error.as_deref()),
                ] {
                    record(s, Some(t.turn_seq), &t.operation_id, field, text);
                }
            }
        }
        for n in &self.notices {
            if let (Some(s), Some(t)) = (
                self.session(&n.subagent_id),
                self.turn(&n.subagent_id, n.turn_seq),
            ) {
                record(
                    s,
                    Some(n.turn_seq),
                    &t.operation_id,
                    "notice_text",
                    Some(&n.notice_text),
                );
            }
        }
        items
    }
}

/// Compare against the final rows, after conflicting operations, missing
/// parents and uncertain turns have been handled. Repeat choices are idempotent.
pub(super) fn join(
    kept: WorkersView,
    other: Option<&WorkersView>,
    parents: &BTreeSet<String>,
) -> Result<WorkersView> {
    let mut before = kept.current_text();
    if let Some(other) = other {
        before.extend(other.current_text());
    }
    let mut joined = recovery::uncertain(kept, other, parents).checked()?;
    if let Some(other) = other {
        joined.history.extend(other.history.iter().cloned());
    }
    let visible = joined.current_text();
    joined.history.extend(before.difference(&visible).cloned());
    Ok(joined)
}
