//! A copy of a lost service is closed as a whole before it works again. The
//! service may have sent, answered or finished anything after the copy was
//! made, so nothing here acts because the copy says that it waits. Every table
//! is named in one of the two lists. An unfamiliar table with rows requires a newer reader.
use super::*;
use rusqlite::{Connection, Transaction};

type Park = fn(&Transaction<'_>, u64) -> Result<()>;

/// What the service acts on by itself, and how it stops. The text, the plan or
/// the draft stays, so a person can still send it, resume it or let it go.
const PARKED: &[(&str, Park)] = &[
    // The queue itself is in the state of each session.
    ("service_paused", pausing::all),
    ("service_idle_queue", |tx, _| {
        run(tx, "DELETE FROM service_idle_queue")
    }),
    ("queue_edit_wakes", |tx, _| {
        run(tx, "DELETE FROM queue_edit_wakes")
    }),
    ("queue_leases", |tx, _| run(tx, "DELETE FROM queue_leases")),
    ("service_again", |tx, _| {
        run(tx, "DELETE FROM service_again")
    }),
    // An End that only makes room for this Resume goes with it.
    ("service_reloads", |tx, _| {
        run(
            tx,
            "DELETE FROM service_rest WHERE (session,epoch) IN (SELECT session,epoch FROM service_reloads);
             DELETE FROM service_reloads",
        )
    }),
    ("service_provider_updates", |tx, _| {
        run(tx, "DELETE FROM service_provider_updates")
    }),
    ("service_auto_policy", |tx, _| {
        run(
            tx,
            "UPDATE service_auto_policy SET enabled=0,revision=revision+1 WHERE enabled<>0",
        )
    }),
    ("draft_timers", |tx, _| timers::park(tx)),
    ("agent_calls", calls_notice::park),
    ("agent_watches", control::park),
    // Its definition stays. A person resumes it with a new confirmation.
    ("automations", |tx, _| {
        run(
            tx,
            "UPDATE automations SET state='paused',revision=revision+1 WHERE state='active';
             UPDATE automations SET due=NULL,challenge=NULL",
        )
    }),
    ("automation_runs", |tx, _| {
        run(
            tx,
            "UPDATE automation_runs SET state='cancelled' WHERE state='queued';
             UPDATE automation_runs SET state='launch_unknown' WHERE state IN ('starting','running','unknown')",
        )
    }),
    ("service_steers", |tx, _| steer::withdraw(tx)),
    ("service_wrap_pending", |tx, _| {
        run(tx, "DELETE FROM service_wrap_pending")
    }),
    ("side_questions", |tx, _| {
        run(
            tx,
            "UPDATE side_questions SET state='refused' WHERE state='waiting'",
        )
    }),
    // They are about turns that the person has seen, or that ended otherwise.
    ("push_queue", |tx, _| run(tx, "DELETE FROM push_queue")),
    // Its generation counts for the next one.
    ("native_logins", |tx, _| {
        run(
            tx,
            "UPDATE native_logins SET state='failed' WHERE state IN ('sending','sent')",
        )
    }),
    // The eraser retries detached libraries, even after initial success. Only
    // a bare address digest can match its place. Keep the debt and digest
    // for review, distinct from any later deletion of the same library.
    ("reader_sent", |tx, _| {
        run(
            tx,
            "UPDATE reader_sent SET place='held:'||id||':'||place
             WHERE session IS NULL AND place NOT GLOB 'held:*'",
        )
    }),
    // Restored or not since then: the whole time before a deletion again.
    ("service_trash_moves", |tx, _| {
        run(tx, "UPDATE service_trash_moves SET waited=0")
    }),
    ("service_trash_waits", |tx, _| {
        run(
            tx,
            "UPDATE service_trash_waits SET waited=0 WHERE kind IN ('draft','folder')",
        )
    }),
];

/// What never sends, starts or deletes anything by itself, with the reason.
const QUIET: &[(&str, &[&str])] = &[
    (
        "The journal holds what was waiting there itself. No account may start before a person opens it",
        &[
            "home",
            "log",
            "effects",
            "interruptions",
            "deliveries",
            "attempts",
            "snapshots",
            "reviews",
            "backup_history",
        ],
    ),
    (
        "What was said and seen",
        &[
            "service_frames",
            "transcript_events",
            "transcript_heads",
            "transcript_numbers",
            "transcript_opaque",
            "transcript_streams",
            "service_begin",
            "service_end",
            "service_exits",
            "service_cursor",
            "service_activity",
            "service_late_events",
            "service_missing_output",
            "service_invalid_events",
            "service_unbound",
            "service_past_workers",
            "service_reported_crashes",
            "service_closed_questions",
            "work_events",
            "work_scan",
            "work_stops",
            "session_images",
            "session_widgets",
            "widget_receipts",
            "message_pins",
            "presented_files",
            "child_positions",
            "service_links",
        ],
    ),
    (
        "What a Machine reported about its workers, checked against its next report",
        &[
            "service_runs",
            "service_hibernated",
            "link_private",
            "link_reports",
            "link_targets",
            "link_views",
            "steer_live",
            "checkpoint_live",
            "service_wrap_live",
        ],
    ),
    (
        "Completes what a person ended, cleared or deleted. It ends a worker or removes its remains, and starts none",
        &[
            "service_ends",
            "service_end_returns",
            "service_forced_ends",
            "service_rest",
            "service_cleared",
            // Only the write of a start adds a boundary.
            "service_cache_boundaries",
            "service_cache_decisions",
            "service_cache_facts",
            "service_cache_turns",
            "service_retired",
            "service_trash",
            "service_trash_children",
            "service_trash_count",
            "service_trash_plans",
            "service_trash_policy",
            "service_deletions",
            "service_checkout_cleanup",
            "settings_logout",
            "subscription_resets",
        ],
    ),
    (
        "Receipts, so that no request counts twice",
        &[
            "agent_call_models",
            "agent_call_wait",
            "agent_operations",
            "automation_ops",
            "automation_proposals",
            "automation_revisions",
            "automation_spent",
            "call_visibility_receipts",
            "draft_timer_ops",
            "hidden_calls",
            "library_operations",
            "library_purged",
            "push_operations",
            "push_seen",
            "reader_receipts",
            "selection_reviews",
            "agent_image_rounds",
            "service_image_cleanup",
            "service_agent_receipts",
            "service_answer_refusals",
            "service_answers",
            "service_checkpoints",
            "service_closed",
            "service_dispatch_errors",
            "service_dropped",
            "service_folder_ops",
            "service_handoff_receipts",
            "service_ops",
            "service_reasked",
            "service_replacements",
            "service_reviews",
            "service_skill_receipts",
            "service_skips",
        ],
    ),
    (
        "Drafts and uploads. Without a timer only a person sends them",
        &[
            "draft_departures",
            "draft_moves",
            "library_documents",
            "library_history",
            "service_draft_order",
            "service_draft_positions",
            "service_drafts",
            "service_link_uploads",
            "service_prompt_more",
            "service_uploads",
            "steer_reservations",
            "steer_sources",
        ],
    ),
    (
        "What a session is and where it works, read when somebody starts it",
        &[
            "service_agent_bindings",
            "service_agent_budget",
            "service_colocated",
            "service_continuations",
            "service_creation_titles",
            "service_delivery_policy",
            "service_duplicates",
            "service_forks",
            "service_handoffs",
            "service_projects",
            "service_session_tools",
            "service_sessions",
            "service_tree_names",
            "service_worktrees",
        ],
    ),
    (
        "A setting that a person chose. A worker gets it, no turn begins with it",
        &["service_changes", "service_modes", "service_options"],
    ),
    (
        "How a person arranged and set up the service",
        &[
            "push_choices",
            "push_devices",
            "push_scope",
            "reader_dataset",
            "reader_settings",
            "service_about_layout",
            "service_cache_choices",
            "service_cache_settings",
            "service_agent_defaults",
            "service_agent_routes",
            "service_agent_seeds",
            "service_agents",
            "service_detached",
            "service_folder_defaults",
            "service_folder_lifts",
            "service_folder_trash",
            "service_folder_trash_items",
            "service_folders",
            "service_identity",
            "service_muted",
            "service_orders",
            "service_places",
            "service_routes",
            "service_skill_config",
            "service_skill_dataset",
            "service_workspace_upgrade",
        ],
    ),
    (
        "Counts and readings that only ever refuse something",
        &[
            "service_auto_hold",
            "service_direct_turns",
            "service_extension_operations",
            "settings_observed",
            "settings_quota",
            "settings_quota_worker",
            "settings_turn",
        ],
    ),
    (
        "The link of a running worker to its code Machine. What was open there waits for a person",
        &[
            "execution_operations",
            "execution_pending",
            "execution_recovery",
            "execution_routes",
            "execution_sessions",
        ],
    ),
];

fn run(tx: &Transaction<'_>, sql: &str) -> Result<()> {
    Ok(tx.execute_batch(sql)?)
}

fn names() -> impl Iterator<Item = &'static str> {
    PARKED
        .iter()
        .map(|(name, _)| *name)
        .chain(QUIET.iter().flat_map(|(_, names)| names.iter().copied()))
}

fn inventory(db: &Connection) -> Result<(Vec<String>, Option<String>)> {
    let found = db
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    for name in &found {
        if !names().any(|known| known == name) && super::return_check::unknown_has_rows(db, name)? {
            let unknown = name.clone();
            return Ok((found, Some(unknown)));
        }
    }
    Ok((found, None))
}

/// Whether this release knows all that is stored. A deletion that is half done is
/// no matter here: what is left of it belongs to no session any more.
pub(crate) fn readable(db: &Connection) -> Result<bool> {
    Ok(inventory(db)?.1.is_none())
}

/// A release before this one would leave the rest of a half-done deletion.
pub(crate) fn backup_reader(db: &Connection) -> Result<ledger::BackupReader> {
    let half = || -> Result<bool> {
        Ok(db.table_exists(None, "service_deletions")?
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_deletions WHERE cleaned<0)",
                [],
                |r| r.get(0),
            )?)
    };
    Ok(if !readable(db)? || half()? {
        ledger::BackupReader::NewerRelease
    } else {
        ledger::BackupReader::Current
    })
}

fn tables(db: &Connection) -> Result<Vec<String>> {
    let (found, unknown) = inventory(db)?;
    if let Some(name) = unknown {
        anyhow::bail!(
            "{name} contains unknown rows. Use a newer Matrix release to restore this backup."
        );
    }
    Ok(found)
}

/// Before anything on the new host changes.
pub(crate) fn check(db: &Connection) -> Result<()> {
    match tables(db) {
        Err(error) if error.is::<rusqlite::Error>() => Err(error.context("the copy is damaged")),
        found => found.map(|_| ()),
    }
}

fn close(tx: &Transaction<'_>, now: u64) -> Result<()> {
    let found = tables(tx)?;
    let has = |name: &str| found.iter().any(|table| table == name);
    for (name, park) in PARKED {
        // An older copy can have queues without the table for their pause.
        if has(name) || (*name == "service_paused" && has("service_sessions")) {
            park(tx, now).with_context(|| format!("closing {name}"))?;
        }
    }
    Ok(())
}

/// The only way for a copy to work again. What it holds is closed in the same
/// commit, or it stays blocked.
pub(crate) fn release(db: &Journal, reviewer: &str, floor: u64, now: u64) -> Result<()> {
    db.release_with(reviewer, floor, |tx| close(tx, now))
}

/// The highest number of an attempt, a handover or a sign-in in this copy.
pub(crate) fn highest(db: &Journal) -> Result<u64> {
    let last = db.highest()?;
    db.read_with(|tx| {
        if !tables(tx)?.iter().any(|name| name == "native_logins") {
            return Ok(last);
        }
        let login: u64 = tx.query_row(
            "SELECT coalesce(max(generation),0) FROM native_logins",
            [],
            |r| r.get(0),
        )?;
        Ok(last.max(login))
    })
}

#[cfg(test)]
pub(crate) mod tests;
