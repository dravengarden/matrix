//! What the main Store has to do for a purge, from the rows of the ledger alone.
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;

use super::{Rest, Tx, Worktree};
use crate::{
    file_origin::has_table,
    session_binding::rows::{self, Place},
    session_details,
    store::{
        native_conversation_purges::{
            PurgedSessionNativeScope, canonical_uuid, supports_native_conversation_purge,
        },
        session_lineage::worktree_deletions::{Evidence, placement},
    },
};

/// `others`: where the other sessions work, as far as the main Store knows.
///
/// The conversations of subagents are not in these rows, so they stay at the Provider.
///
/// # Errors
/// When the ledger does not have the whole state of the session. Then nobody knows what
/// would stay behind.
pub(super) fn rest(tx: &Tx<'_>, session: &str, others: &[String]) -> Result<Rest> {
    ensure!(
        has_table(tx, "core_session_parts")?
            && has_table(tx, "core_session_details")?
            && rows::part(tx, session)?.place == Place::Actor,
        "the ledger does not have the state of this session"
    );
    let binding = rows::for_purge(tx, session)?;
    let details = session_details::rows::read(tx, tx.cas(), session)?;
    let details = details.context("the ledger has no details of this session")?;
    let frozen = |name: &str| details.frozen.get(name).and_then(Value::as_str);
    let machine = frozen("machine_id").context("a session without its Machine")?;

    // The same rule as `ISOLATED_WEB`.
    let source = details.columns.get("workspace_source_path");
    let source = source.and_then(Value::as_str).unwrap_or_default();
    let isolated_web = frozen("origin") == Some("web")
        && ![source, ""].contains(&binding.cwd.as_str())
        && !source.is_empty();
    let execution = binding.execution.map(|execution| execution.to_string());
    let worktree = match placement(session, machine.to_owned(), execution, isolated_web) {
        Some(Evidence::Deleted {
            runtime,
            execution,
            incarnation,
        }) if !is_shared(tx, session, &binding.cwd, others)? => Some(Worktree {
            runtime,
            execution,
            incarnation,
        }),
        _ => None,
    };

    let mut natives = Vec::new();
    for agent in session_details::rows::agents(tx, tx.cas(), session)? {
        let Some(account_id) = agent.account else {
            continue;
        };
        if !supports_native_conversation_purge(&agent.provider, &account_id) {
            continue;
        }
        let ids = binding.natives.get(&agent.agent_no).into_iter().flatten();
        natives.push(PurgedSessionNativeScope {
            agent_no: i32::try_from(agent.agent_no)?,
            machine_id: machine.to_owned(),
            provider_id: agent.provider,
            account_id,
            session_id: session.to_owned(),
            native_ids: ids.filter_map(|id| canonical_uuid(id)).collect(),
        });
    }
    natives.retain(|scope| !scope.native_ids.is_empty());
    Ok(Rest { worktree, natives })
}

/// Whether another session works in this worktree. The rows of the main Store can be old for
/// a session whose binding is in the ledger, so both are asked, and either keeps it.
fn is_shared(tx: &Tx<'_>, session: &str, cwd: &str, others: &[String]) -> Result<bool> {
    let root = root(session, cwd);
    if others
        .iter()
        .any(|other| Path::new(other).starts_with(&root))
    {
        return Ok(true);
    }
    let mut query = tx.prepare("SELECT cwd FROM core_session_bindings WHERE session_id<>?")?;
    let mut rows = query.query([session])?;
    while let Some(row) = rows.next()? {
        if Path::new(&row.get::<_, String>(0)?).starts_with(&root) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The session can work in a directory of its worktree, which has the name of the session.
fn root(session: &str, cwd: &str) -> PathBuf {
    let mut above = Path::new(cwd).ancestors();
    let named = above.find(|path| path.file_name().is_some_and(|name| name == session));
    named.unwrap_or_else(|| Path::new(cwd)).to_owned()
}
