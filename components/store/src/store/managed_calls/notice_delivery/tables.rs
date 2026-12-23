//! Per-ledger table routing and shared SQL builders for the seven durable
//! notice ledgers. Peer and approval ledgers (S3) key delivery on
//! `COALESCE(delivery_cmid, completion_id)` and settle echoes only when an
//! authoritative Cowboy `prompt_dispatches` row backs them.

use crate::agent_model::NoticeKind;
use crate::prompt_origin::DeliveryOrigin;

use super::ECHO_UNREADABLE;

pub(super) const SELECT_COLS: &str = "completion_id, call_id, parent_session_id, state, \
    dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, \
    echo_seq, reason, last_undelivered_key, created_at_ms, updated_at_ms";
const BG_SELECT_COLS: &str = "completion_id, command_id AS call_id, parent_session_id, state, \
    dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, \
    echo_seq, reason, last_undelivered_key, created_at_ms, updated_at_ms";
const SUBAGENT_SELECT_COLS: &str = "completion_id, subagent_id AS call_id, parent_session_id, state, \
    dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, \
    echo_seq, reason, last_undelivered_key, created_at_ms, updated_at_ms";
const SWARM_SELECT_COLS: &str = "completion_id, target_participant_id AS call_id, parent_session_id, state, \
    dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, \
    echo_seq, reason, last_undelivered_key, created_at_ms, updated_at_ms";
const WORKFLOW_SELECT_COLS: &str = "completion_id, workflow_id AS call_id, parent_session_id, state, \
    dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, \
    echo_seq, reason, last_undelivered_key, created_at_ms, updated_at_ms";
const PEER_SELECT_COLS: &str = "completion_id, completion_id AS call_id, parent_session_id, state, \
    dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, \
    echo_seq, reason, last_undelivered_key, created_at_ms, updated_at_ms";
const APPROVAL_SELECT_COLS: &str = "completion_id, approval_id AS call_id, parent_session_id, state, \
    dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, \
    echo_seq, reason, last_undelivered_key, created_at_ms, updated_at_ms";

pub(in crate::store) fn notice_kind_or_call(completion_id: &str) -> NoticeKind {
    NoticeKind::from_cmid(completion_id).unwrap_or(NoticeKind::Call)
}

#[must_use]
pub(in crate::store) const fn kind_table(kind: NoticeKind) -> &'static str {
    match kind {
        NoticeKind::Call => "managed_call_notices",
        NoticeKind::BackgroundCommand => "background_command_notices",
        NoticeKind::Subagent => "subagent_notices",
        NoticeKind::Swarm => "swarm_notices",
        NoticeKind::Workflow => "workflow_notices",
        NoticeKind::Peer => "peer_notices",
        NoticeKind::Approval => "approval_notices",
    }
}

pub(in crate::store) fn notice_table(completion_id: &str) -> &'static str {
    kind_table(notice_kind_or_call(completion_id))
}

pub(super) fn notice_select_cols(completion_id: &str) -> &'static str {
    match notice_kind_or_call(completion_id) {
        NoticeKind::Call => SELECT_COLS,
        NoticeKind::BackgroundCommand => BG_SELECT_COLS,
        NoticeKind::Subagent => SUBAGENT_SELECT_COLS,
        NoticeKind::Swarm => SWARM_SELECT_COLS,
        NoticeKind::Workflow => WORKFLOW_SELECT_COLS,
        NoticeKind::Peer => PEER_SELECT_COLS,
        NoticeKind::Approval => APPROVAL_SELECT_COLS,
    }
}

/// Effective delivery key of a ledger row: the queued/dispatched/echoed
/// `cmid`. Rebindable ledgers prefer `delivery_cmid` over `completion_id`.
#[must_use]
pub(in crate::store) fn kind_key(kind: NoticeKind, qualifier: Option<&str>) -> String {
    let prefix = qualifier.map_or_default(|table| format!("{table}."));
    if kind.rebindable() {
        format!("COALESCE({prefix}delivery_cmid, {prefix}completion_id)")
    } else {
        format!("{prefix}completion_id")
    }
}

/// [`kind_key`] for the ledger addressed by `cmid`.
pub(super) fn notice_key(cmid: &str) -> String {
    kind_key(notice_kind_or_call(cmid), None)
}

/// Lookup predicate for `$2` naming either the logical `completion_id` or a
/// rebound `delivery_cmid`.
pub(super) fn notice_lookup(cmid: &str) -> &'static str {
    if notice_kind_or_call(cmid).rebindable() {
        "(completion_id = $2 OR delivery_cmid = $2)"
    } else {
        "completion_id = $2"
    }
}

/// SQL `IN (...)` list of the serialized trusted Cowboy dispatch origins for
/// `kind` (exact `prompt_dispatches.origin` text).
#[must_use]
pub(in crate::store) fn trusted_origin_list(kind: NoticeKind) -> String {
    kind.cowboy_sources()
        .iter()
        .map(|source| {
            let origin = serde_json::to_string(&DeliveryOrigin::Cowboy {
                source: (*source).to_owned(),
            })
            .expect("origin serializes");
            format!("'{}'", origin.replace('\'', "''"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// ` AND EXISTS (...)` requiring an authoritative Cowboy dispatch row for
/// `(session_expr, cmid_expr)`; empty for ledgers without that rule.
#[must_use]
pub(in crate::store) fn kind_trusted_dispatch(
    kind: NoticeKind,
    session_expr: &str,
    cmid_expr: &str,
) -> String {
    if !kind.rebindable() {
        return String::new();
    }
    format!(
        " AND EXISTS (SELECT 1 FROM prompt_dispatches AS pd \
         WHERE pd.session_id = {session_expr} AND pd.cmid = {cmid_expr} \
           AND pd.origin IN ({}))",
        trusted_origin_list(kind)
    )
}

/// The S3 ledgers' echo rule beside [`kind_trusted_dispatch`]: the echo's own
/// `update.promptOrigin`, when present, names a Cowboy actor and a source of
/// this notice kind (a conflicting recorded origin never settles a notice).
#[must_use]
pub(in crate::store) fn echo_origin_compatible(
    kind: NoticeKind,
    update: &serde_json::Value,
) -> bool {
    if !kind.rebindable() {
        return true;
    }
    let origin = update.get("promptOrigin");
    let field = |name| {
        origin
            .and_then(|origin| origin.get(name))
            .and_then(serde_json::Value::as_str)
    };
    match (field("actor"), field("source")) {
        (None, None) => true,
        (Some("cowboy"), Some(source)) => kind.cowboy_sources().contains(&source),
        _ => false,
    }
}

/// Asks for a row when `$1` session and `$2` cmid have the dispatch row that
/// [`kind_trusted_dispatch`] requires; `None` for ledgers without that rule.
pub(super) fn trusted_dispatch_sql(cmid: &str) -> Option<String> {
    let trusted = kind_trusted_dispatch(notice_kind_or_call(cmid), "$1", "$2");
    (!trusted.is_empty()).then(|| format!("SELECT 1 WHERE 1 = 1{trusted}"))
}

/// Whether a returned prompt may still be repaired. The caller checks that the
/// transcript has no echo.
pub(super) fn reconcile_only_sql(completion_id: &str, for_update: &str) -> String {
    let (table, key) = (notice_table(completion_id), notice_key(completion_id));
    format!(
        "SELECT 1 FROM {table} \
         WHERE parent_session_id = $1 AND {key} = $2 \
           AND state = 'enqueued' \
           AND dispatch_started_at_ms IS NULL \
           AND echo_seq IS NULL \
           AND last_undelivered_key = $3{for_update}"
    )
}

/// Release a claim. The caller checks that the transcript has no echo.
pub(super) fn unclaim_sql(completion_id: &str, max_fn: &str) -> String {
    let (table, key) = (notice_table(completion_id), notice_key(completion_id));
    format!(
        "UPDATE {table} \
         SET state = 'enqueued', reason = NULL, \
             dispatch_started_at_ms = NULL, \
             dispatch_command_id = NULL, \
             dispatch_worker_epoch = NULL, \
             last_undelivered_key = $7, \
             updated_at_ms = {max_fn}(updated_at_ms + 1, $8) \
         WHERE parent_session_id = $1 AND {key} = $2 \
           AND (state = 'enqueued' OR (state = 'unknown' AND reason = 'dispatch_unconfirmed')) \
           AND echo_seq IS NULL \
           AND dispatch_started_at_ms IS NOT NULL \
           AND ($3 IS NULL OR dispatch_started_at_ms = $3) \
           AND ($4 IS NULL OR dispatch_command_id = $4) \
           AND ($5 = 0 OR dispatch_worker_epoch = $6) \
           AND (last_undelivered_key IS NULL OR last_undelivered_key != $7)"
    )
}

pub(super) fn build_settle_notice_unknown_sql(completion_id: &str, max_fn: &str) -> String {
    let table = notice_table(completion_id);
    let key = notice_key(completion_id);
    format!(
        "UPDATE {table} \
         SET state = 'unknown', reason = $3, \
             dispatch_started_at_ms = NULL, \
             dispatch_command_id = NULL, \
             dispatch_worker_epoch = NULL, \
             updated_at_ms = {max_fn}(updated_at_ms + 1, $4) \
         WHERE parent_session_id = $1 AND {key} = $2 \
           AND (state = 'enqueued' OR (state = 'unknown' AND reason = 'dispatch_unconfirmed'))"
    )
}

/// Live projection of a transcript echo of `cmid` (`$1` session, `$2` cmid,
/// `$3` echo seq, `$4` now). Only accept `enqueued` notices or a late
/// surviving echo for a `dispatch_unconfirmed` row; never resurrect
/// cancelled, superseded, withdrawn, or cleared notices. S3 ledgers settle
/// only an echo backed by an authoritative Cowboy dispatch record, never a
/// prefix-matched client echo.
///
/// `proven` is set for a session whose actor sends its notices: the origin on the
/// echo is the proof, and an echo that could not be read may turn up later.
pub(in crate::store) fn accept_echo_sql(cmid: &str, max_fn: &str, proven: bool) -> String {
    let kind = notice_kind_or_call(cmid);
    let table = kind_table(kind);
    let key = kind_key(kind, None);
    let (trusted, reasons) = if proven {
        (
            String::new(),
            format!("'dispatch_unconfirmed', '{ECHO_UNREADABLE}'"),
        )
    } else {
        (
            kind_trusted_dispatch(kind, "$1", "$2"),
            "'dispatch_unconfirmed'".to_owned(),
        )
    };
    format!(
        "UPDATE {table} \
         SET state = 'accepted', echo_seq = COALESCE(echo_seq, $3), \
             reason = NULL, updated_at_ms = {max_fn}(updated_at_ms + 1, $4) \
         WHERE parent_session_id = $1 AND {key} = $2 \
           AND (state = 'enqueued' OR (state = 'unknown' AND reason IN ({reasons}))){trusted}"
    )
}
