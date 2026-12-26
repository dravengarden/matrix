//! The questions that the main Store answers about notices, asked of the ledger.
use std::collections::HashMap;

use anyhow::{Context as _, Result, bail};
use rusqlite::{Params, Row};
use serde_json::Value;

use crate::{
    actor_ledger::Connection,
    agent_model::{APPROVAL_NOTICE_PREFIX, NoticeKind, PEER_NOTICE_PREFIX},
    store::{
        CallNoticeDelivery, NoticeDeliveryState as State,
        background_commands::types::BackgroundCommandNoticeRecord,
        managed_calls::{
            ApprovalNoticeOutcome, ApprovalNoticeRecord, NoticeLedgerFields, PeerNoticeKind,
            PeerNoticeRecord,
        },
        workflows::types::WorkflowNoticeRecord,
    },
};

/// A row with all that it says. One that an actor wrote has no other columns, and
/// its text is gone once the session has it.
struct Shown {
    id: String,
    session: String,
    subject: String,
    delivery: String,
    state: State,
    echo_seq: Option<i64>,
    reason: Option<String>,
    old: Value,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Shown {
    fn of(row: &Row<'_>) -> rusqlite::Result<(Self, String, Option<String>)> {
        let shown = Self {
            id: row.get(0)?,
            session: row.get(1)?,
            subject: row.get(2)?,
            delivery: row.get(3)?,
            state: State::Unknown,
            echo_seq: row.get(5)?,
            reason: row.get(6)?,
            old: Value::Null,
            created_at_ms: row.get(8)?,
            updated_at_ms: row.get(9)?,
        };
        Ok((shown, row.get(4)?, row.get(7)?))
    }

    fn text(&self, column: &str) -> Option<String> {
        self.old[column].as_str().map(str::to_owned)
    }

    fn number(&self, column: &str) -> Option<i64> {
        self.old[column].as_i64()
    }

    fn call(self) -> Result<CallNoticeDelivery> {
        Ok(CallNoticeDelivery {
            dispatch_started_at_ms: self.number("dispatch_started_at_ms"),
            dispatch_command_id: self.text("dispatch_command_id"),
            dispatch_worker_epoch: self.text("dispatch_worker_epoch"),
            last_undelivered_key: self.text("last_undelivered_key"),
            completion_id: self.id,
            call_id: self.subject,
            parent_session_id: self.session,
            state: self.state,
            echo_seq: self.echo_seq.map(u64::try_from).transpose()?,
            reason: self.reason,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }

    fn fields(self) -> NoticeLedgerFields {
        NoticeLedgerFields {
            clear_generation: self.number("clear_generation").unwrap_or(0),
            dispatch_started_at_ms: self.number("dispatch_started_at_ms"),
            dispatch_command_id: self.text("dispatch_command_id"),
            dispatch_worker_epoch: self.text("dispatch_worker_epoch"),
            last_undelivered_key: self.text("last_undelivered_key"),
            notice_text: self.text("notice_text").unwrap_or_default(),
            delivery_cmid: (self.delivery != self.id).then_some(self.delivery),
            completion_id: self.id,
            parent_session_id: self.session,
            state: self.state,
            echo_seq: self.echo_seq,
            reason: self.reason,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

fn shown(db: &Connection, which: &str, values: impl Params) -> Result<Vec<Shown>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT notice,session,subject,delivery,state,echo_seq,reason,old,
             created_at_ms,updated_at_ms
         FROM core_notices_rows WHERE {which}"
    ))?;
    let rows = query.query_map(values, Shown::of)?;
    rows.map(|row| {
        let (shown, state, old) = row?;
        Ok(Shown {
            state: State::parse(&state)?,
            old: old.map_or(Ok(Value::Null), |old| serde_json::from_str(&old))?,
            ..shown
        })
    })
    .collect()
}

/// By its own ID or that of its prompt.
fn named(db: &Connection, session: &str, id: &str, kind: NoticeKind) -> Result<Option<Shown>> {
    let which = "session=?1 AND (notice=?2 OR delivery=?2)";
    let found = shown(db, which, [session, id])?.pop();
    Ok(found.filter(|_| NoticeKind::from_cmid(id) == Some(kind)))
}

/// A notice of any kind that moves.
///
/// # Errors
/// When the ledger cannot be read, as for everything below.
pub fn delivery(db: &Connection, session: &str, id: &str) -> Result<Option<CallNoticeDelivery>> {
    let Some(kind) = NoticeKind::from_cmid(id) else {
        return Ok(None);
    };
    named(db, session, id, kind)?.map(Shown::call).transpose()
}

/// Those of these calls, each with the call.
///
/// # Errors
/// See [`delivery`].
pub fn of_calls(
    db: &Connection,
    session: &str,
    calls: &[String],
) -> Result<HashMap<String, CallNoticeDelivery>> {
    let mut all = HashMap::new();
    for call in calls {
        let id = crate::store::completion_id_for_call(call);
        if let Some(found) = delivery(db, session, &id)? {
            all.insert(call.clone(), found);
        }
    }
    Ok(all)
}

/// # Errors
/// See [`delivery`].
pub fn of_command(
    db: &Connection,
    session: &str,
    id: &str,
) -> Result<Option<BackgroundCommandNoticeRecord>> {
    let Some(shown) = named(db, session, id, NoticeKind::BackgroundCommand)? else {
        return Ok(None);
    };
    let command_id = shown.subject.clone();
    let of = shown.fields();
    Ok(Some(BackgroundCommandNoticeRecord {
        completion_id: of.completion_id,
        command_id,
        parent_session_id: of.parent_session_id,
        clear_generation: of.clear_generation,
        state: of.state,
        dispatch_started_at_ms: of.dispatch_started_at_ms,
        dispatch_command_id: of.dispatch_command_id,
        dispatch_worker_epoch: of.dispatch_worker_epoch,
        echo_seq: of.echo_seq.map(u64::try_from).transpose()?,
        reason: of.reason,
        last_undelivered_key: of.last_undelivered_key,
        notice_text: of.notice_text,
        created_at_ms: of.created_at_ms,
        updated_at_ms: of.updated_at_ms,
    }))
}

/// # Errors
/// See [`delivery`].
pub fn of_workflow(
    db: &Connection,
    session: &str,
    id: &str,
) -> Result<Option<WorkflowNoticeRecord>> {
    let Some(shown) = named(db, session, id, NoticeKind::Workflow)? else {
        return Ok(None);
    };
    let workflow_id = shown.subject.clone();
    let of = shown.fields();
    Ok(Some(WorkflowNoticeRecord {
        completion_id: of.completion_id,
        workflow_id,
        parent_session_id: of.parent_session_id,
        clear_generation: of.clear_generation,
        state: of.state,
        dispatch_started_at_ms: of.dispatch_started_at_ms,
        dispatch_command_id: of.dispatch_command_id,
        dispatch_worker_epoch: of.dispatch_worker_epoch,
        echo_seq: of.echo_seq,
        reason: of.reason,
        last_undelivered_key: of.last_undelivered_key,
        notice_text: of.notice_text,
        created_at_ms: of.created_at_ms,
        updated_at_ms: of.updated_at_ms,
    }))
}

/// What the ID says about a notice that a watch wrote.
pub(super) fn kind_of(id: &str) -> PeerNoticeKind {
    let rest = id.strip_prefix(PEER_NOTICE_PREFIX).unwrap_or_default();
    let last = rest.rsplit(':').next().unwrap_or_default();
    let number = last.strip_prefix('r').unwrap_or_default();
    if rest.starts_with("signal-digest:") {
        PeerNoticeKind::SignalDigest
    } else if rest.starts_with("wave:") {
        PeerNoticeKind::Wave
    } else if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
        PeerNoticeKind::Reminder
    } else {
        PeerNoticeKind::Single
    }
}

/// # Errors
/// See [`delivery`].
pub fn of_peer(db: &Connection, session: &str, id: &str) -> Result<Option<PeerNoticeRecord>> {
    let Some(shown) = named(db, session, id, NoticeKind::Peer)? else {
        return Ok(None);
    };
    let kind = shown.text("notice_kind");
    let members = shown.text("member_keys_json");
    Ok(Some(PeerNoticeRecord {
        notice_kind: match kind {
            Some(kind) => PeerNoticeKind::parse(&kind)?,
            None => kind_of(&shown.id),
        },
        membership_available: shown.number("membership_available") == Some(1),
        member_keys: match members {
            Some(members) => serde_json::from_str(&members)?,
            None => Vec::new(),
        },
        startup_failure_json: shown.text("startup_failure_json"),
        ledger: shown.fields(),
    }))
}

/// # Errors
/// See [`delivery`].
pub fn of_approval(
    db: &Connection,
    session: &str,
    id: &str,
) -> Result<Option<ApprovalNoticeRecord>> {
    let Some(shown) = named(db, session, id, NoticeKind::Approval)? else {
        return Ok(None);
    };
    let outcome = shown.id.rsplit_once(':');
    let (named, outcome) = outcome.context("an approval notice without an outcome")?;
    if named.strip_prefix(APPROVAL_NOTICE_PREFIX) != Some(shown.subject.as_str()) {
        bail!("the notice of another approval");
    }
    Ok(Some(ApprovalNoticeRecord {
        outcome: ApprovalNoticeOutcome::parse(outcome)?,
        approval_id: shown.subject.clone(),
        ledger: shown.fields(),
    }))
}

/// Whether this one ended for this reason.
///
/// # Errors
/// See [`delivery`].
pub fn ended_as(db: &Connection, session: &str, id: &str, reason: &str) -> Result<bool> {
    let which = "session=? AND notice=? AND state='unknown' AND reason=?";
    Ok(!shown(db, which, [session, id, reason])?.is_empty())
}
