//! Name the work that keeps a session out of Trash, so a refusal says what to
//! wait for or stop instead of only that something is active.
use crate::store::session_work::SessionWorkRow;
use std::collections::BTreeMap;

/// The Trash-blocking rows as one phrase, such as "2 running calls and 1
/// scheduled wakeup". `None` when nothing blocks.
pub fn blocking_work(rows: &[SessionWorkRow]) -> Option<String> {
    let mut counts: BTreeMap<(u8, &str, &str), usize> = BTreeMap::new();
    for row in rows.iter().filter(|row| row.blocks_trash) {
        *counts.entry(phrase(row)).or_default() += 1;
    }
    let mut parts: Vec<String> = counts
        .into_iter()
        .map(|((_, one, many), count)| format!("{count} {}", if count == 1 { one } else { many }))
        .collect();
    let last = parts.pop()?;
    Some(if parts.is_empty() {
        last
    } else {
        format!("{} and {last}", parts.join(", "))
    })
}

fn phrase(row: &SessionWorkRow) -> (u8, &'static str, &'static str) {
    let owner = row.role == "owner";
    match row.work_kind.as_str() {
        "peer_watch" if !owner => (
            0,
            "session waiting for its result",
            "sessions waiting for its result",
        ),
        "peer_watch" if row.stage == "active" => (
            1,
            "session it is still waiting for",
            "sessions it is still waiting for",
        ),
        "managed_call" if owner => (2, "running agent call", "running agent calls"),
        "background_command" => (3, "running command", "running commands"),
        "subagent" if owner => (4, "unfinished subagent", "unfinished subagents"),
        "swarm" if owner => (5, "open swarm", "open swarms"),
        "workflow" if owner => (6, "unfinished workflow step", "unfinished workflow steps"),
        "managed_call" | "subagent" | "swarm" | "workflow" => {
            (7, "task for another session", "tasks for another session")
        }
        "pending_approval" => (8, "call waiting for approval", "calls waiting for approval"),
        "automation_run" => (9, "automation run", "automation runs"),
        "scheduled_wakeup" => (10, "scheduled wakeup", "scheduled wakeups"),
        _ => (
            11,
            "completion notice it has not read",
            "completion notices it has not read",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, role: &str, stage: &str, blocks: bool) -> SessionWorkRow {
        SessionWorkRow {
            session_id: "s".into(),
            work_kind: kind.into(),
            work_id: "w".into(),
            role: role.into(),
            stage: stage.into(),
            blocks_trash: blocks,
            blocks_purge: true,
            pins_restore: true,
        }
    }

    #[test]
    fn a_refusal_names_and_counts_only_blocking_work() {
        assert_eq!(blocking_work(&[]), None);
        assert_eq!(
            blocking_work(&[row("background_command", "owner", "cleanup", false)]),
            None
        );
        assert_eq!(
            blocking_work(&[row("scheduled_wakeup", "owner", "active", true)]).as_deref(),
            Some("1 scheduled wakeup")
        );
        assert_eq!(
            blocking_work(&[
                row("peer_notice", "owner", "notice", true),
                row("peer_watch", "owner", "active", true),
                row("peer_watch", "owner", "notice", true),
                row("peer_watch", "owner", "active", true),
                row("managed_call", "owner", "active", true),
            ])
            .as_deref(),
            Some(
                "2 sessions it is still waiting for, 1 running agent call and \
                 2 completion notices it has not read"
            )
        );
    }
}
