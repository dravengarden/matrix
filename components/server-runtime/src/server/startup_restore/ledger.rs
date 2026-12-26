//! Startup admission of the Home ledger.

use std::path::Path;

use anyhow::Context as _;
use serde::Deserialize;

use crate::core::Hub;
use crate::ledger_format::{self, LedgerState};
use crate::serve_args::ServeArgs;
use crate::store::Store;

/// The one field this check needs; opening the Home validates the rest.
#[derive(Deserialize)]
struct HomeConfig {
    state_dir: std::path::PathBuf,
}

/// Tell the Store where its preferences are. Before anything reads them.
pub async fn locate_domains(args: &ServeArgs, store: Option<&Store>) -> anyhow::Result<()> {
    let Some(store) = store else {
        return Ok(());
    };
    if let Some(floor) = &args.project_environment_reader_floor {
        store.use_project_environment_floor(floor.clone());
    }
    let (home, floor) = (home_directory(args)?, args.ledger_reader_floor.clone());
    store
        .locate_preferences(home, floor)
        .await
        .context("locating the preferences")
}

/// The state directory of the configured Home.
///
/// # Errors
/// When its configuration cannot be read.
pub fn home_directory(args: &ServeArgs) -> anyhow::Result<Option<std::path::PathBuf>> {
    let config = args.home_admission_config.as_deref();
    config.map(state_dir).transpose()
}

/// Tell the Store where the receipts of the Agent API, the experiments, the
/// catalog, the pinned documents, the notices with all that writes them, and the
/// library are. Before the Hub restores the sessions with their assignments, folders
/// and Trash marks: later it would have the old rows of the main Store, and store them
/// again. A ledger that cannot be read now makes them unavailable, not the start.
pub(in crate::server) async fn locate_moved(args: &ServeArgs, store: &Store) -> anyhow::Result<()> {
    let home = home_directory(args)?;
    store
        .locate_receipts(home.clone())
        .await
        .context("locating the Agent API receipts")?;
    store
        .locate_experiments(home.clone())
        .await
        .context("locating the experiments")?;
    store
        .locate_catalog(home.clone())
        .await
        .context("locating the catalog")?;
    store
        .locate_pins(home.clone())
        .await
        .context("locating the pinned documents")?;
    store
        .locate_notices(home.as_deref(), args.ledger_reader_floor.as_deref())
        .await
        .context("locating the notices and what writes them")?;
    match store.legacy_workflow_holds(None).await {
        Ok(ids) => {
            for workflow in ids {
                tracing::error!(%workflow,
                    "retired workflow needs verified cleanup before account removal or purge. See docs/configuration.md#retired-workflows");
            }
        }
        Err(error) => {
            tracing::error!(%error, "could not check for retired workflows awaiting cleanup")
        }
    }
    store
        .locate_library(home, args.ledger_reader_floor.clone())
        .await
        .context("locating the library")
}

/// Record whether the main Store was restored, before anything writes to it.
pub(super) async fn observe_origin(args: &ServeArgs, store: &Store) -> anyhow::Result<()> {
    let Some(config) = args.home_admission_config.as_deref() else {
        return Ok(());
    };
    store.observe_origin(state_dir(config)?).await
}

/// Tell the Store where moved transcripts are, and settle which ones moved.
/// Before the Hub restores the sessions. A ledger that cannot be read now makes
/// its sessions unavailable, not the start.
pub(super) async fn locate_transcripts(args: &ServeArgs, store: &Store) -> anyhow::Result<()> {
    let Some(config) = args.home_admission_config.as_deref() else {
        return Ok(());
    };
    store
        .locate_transcripts(state_dir(config)?)
        .await
        .context("locating the transcripts")?;
    if let Err(error) = store.settle_transcript_marks().await {
        tracing::error!(error = %format!("{error:#}"), "the marks of moved transcripts are not settled");
    }
    Ok(())
}

/// Find out which sessions left the main Store for an actor, before anything
/// reads a session row. A ledger that cannot be read now makes its sessions
/// unavailable, not the start.
pub(super) async fn settle_session_marks(args: &ServeArgs, store: &Store) -> anyhow::Result<()> {
    let floor = args.ledger_reader_floor.as_deref();
    store
        .settle_session_marks(home_directory(args)?, floor)
        .await
        .context("finding the sessions that moved to an actor")
}

/// Tell the Hub which sessions have their transcript in the ledger, before it
/// takes any output of them. A cold session learns the rest with its history.
pub(super) async fn keep_moved_output(store: &Store, hub: &Hub) -> anyhow::Result<()> {
    let held = match store.keep_after_all(None).await {
        Ok(()) => store.take_held_notes().await,
        Err(error) => Err(error),
    };
    let held = held.unwrap_or_else(|error| {
        tracing::warn!(error = %format!("{error:#}"), "nobody knows which sessions were held before");
        Default::default()
    });
    let moved = store.moved_sessions().await;
    for id in moved.context("listing the moved sessions")? {
        if hub.is_absent(&id) {
            continue;
        }
        hub.keep_output_in_ledger(&id);
        if held.contains(&id) {
            hub.output_failed_before(&id);
        }
        hub.restore_pause(&id);
        let clears = store.pending_clear(&id).await;
        if clears.context("asking for a pending Clear")?.is_some() {
            hub.restore_clear(&id);
        }
        if hub.session_is_cold(&id) {
            continue;
        }
        match store.worker_positions(&id).await {
            Ok(positions) => hub.learn_durable_output(&id, positions),
            Err(error) => {
                hub.hold_output(&id, &format!("{error:#}"));
                hub.output_failed_before(&id);
            }
        }
    }
    Ok(())
}

/// Tell the Store where the incidents and the acknowledgements are. Before the
/// rows of moved sessions are applied, which writes incidents.
pub(in crate::server) async fn locate_records(
    args: &ServeArgs,
    store: &Store,
) -> anyhow::Result<()> {
    let home = args.home_admission_config.as_deref().map(state_dir);
    let home = home.transpose()?;
    store
        .locate_incidents(home.clone())
        .await
        .context("locating the incidents")?;
    store
        .locate_acknowledgements(home)
        .await
        .context("locating the task acknowledgements")
}

pub(super) struct LedgerCheck {
    pub report: serde_json::Value,
    /// Why this release must not start with the ledger.
    pub refusal: Option<String>,
}

fn state_dir(config: &Path) -> anyhow::Result<std::path::PathBuf> {
    let bytes = std::fs::read(config)
        .with_context(|| format!("reading the Home configuration {}", config.display()))?;
    let config: HomeConfig =
        serde_json::from_slice(&bytes).context("decoding the Home configuration")?;
    Ok(config.state_dir)
}

/// `None` without a configured Home. A ledger written for a newer release is
/// always refused. One that cannot be read, or is gone, is refused only once
/// the host has recorded a reader floor: before that nothing depends on it.
pub(super) fn check(args: &ServeArgs) -> Option<LedgerCheck> {
    let config = args.home_admission_config.as_deref()?;
    let depended_on = args
        .ledger_reader_floor
        .as_deref()
        .is_some_and(ledger_format::floor_recorded);
    let (state, initialized) = match state_dir(config) {
        Ok(dir) => (
            ledger_format::inspect(&dir),
            dir.join("home-epoch.json").exists(),
        ),
        Err(error) => (LedgerState::Unreadable(format!("{error:#}")), false),
    };
    let (status, required, problem) = match state {
        LedgerState::Missing if initialized => (
            "missing",
            None,
            Some("the Home was in use but its ledger is gone".to_owned()),
        ),
        LedgerState::Missing => ("absent", None, None),
        LedgerState::Unused => ("unused", None, None),
        LedgerState::InUse(required) => ("in_use", Some(required), None),
        LedgerState::TooNew(reason) => ("too_new", None, Some(reason)),
        LedgerState::Unreadable(reason) => ("unreadable", None, Some(reason)),
    };
    let refused = problem.is_some() && (depended_on || status == "too_new");
    Some(LedgerCheck {
        report: serde_json::json!({
            "status": status,
            "reader": ledger_format::READER,
            "writer": ledger_format::WRITER,
            "required_reader": required,
            "problem": problem,
        }),
        refusal: problem.filter(|_| refused),
    })
}

/// The same decision at an actual start, before anything is migrated or
/// written. Only a newer ledger stops here: the Home recovers what a crash
/// left behind, and refuses what it cannot open itself. `reader` is the newest
/// format that this release reads.
pub(super) fn refuse_newer(args: &ServeArgs, reader: u32) -> anyhow::Result<()> {
    let Some(config) = args.home_admission_config.as_deref() else {
        return Ok(());
    };
    if let Ok(dir) = state_dir(config)
        && let LedgerState::TooNew(reason) = ledger_format::inspect_as(&dir, reader)
    {
        anyhow::bail!("this release cannot read the Home ledger: {reason}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};

    #[test]
    fn a_ledger_problem_refuses_only_when_it_matters() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let config = root.path().join("home.json");
        std::fs::write(
            &config,
            serde_json::json!({"schema": "any", "state_dir": home}).to_string(),
        )
        .unwrap();
        let floor = root.path().join("floor.json");
        let mut args = ServeArgs::test_plugin_check(root.path());
        assert!(check(&args).is_none());
        args.home_admission_config = Some(config.clone());
        args.ledger_reader_floor = Some(floor.clone());
        let status = |args: &ServeArgs| {
            let check = check(args).unwrap();
            let status = check.report["status"].as_str().unwrap().to_owned();
            (status, check.refusal.is_some())
        };
        let ledger = home.join("home.sqlite3");

        // Without a floor, damage is reported but changes no decision.
        assert_eq!(status(&args), ("absent".into(), false));
        std::fs::write(home.join("home-epoch.json"), "{}").unwrap();
        assert_eq!(status(&args), ("missing".into(), false));
        std::fs::write(&ledger, b"damaged".repeat(1000)).unwrap();
        assert_eq!(status(&args), ("unreadable".into(), false));
        // Also a damaged floor says that something depends on the ledger.
        std::fs::write(&floor, "{").unwrap();
        assert_eq!(status(&args), ("unreadable".into(), true));
        std::fs::remove_file(&ledger).unwrap();
        assert_eq!(status(&args), ("missing".into(), true));
        std::fs::write(&config, "{").unwrap();
        assert_eq!(status(&args), ("unreadable".into(), true));
        refuse_newer(&args, ledger_format::READER).unwrap();
    }

    #[test]
    fn a_newer_ledger_is_refused_with_or_without_a_floor() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("home.json");
        std::fs::write(
            &config,
            serde_json::json!({"state_dir": root.path()}).to_string(),
        )
        .unwrap();
        drop(
            HomeWriter::open(
                root.path(),
                10,
                1024,
                Startup::Live,
                RecoveryEvidence {
                    deleted: &[],
                    revoked: &[],
                },
            )
            .unwrap(),
        );
        // Raise `user_version`, which SQLite keeps at offset 60 of its header.
        let path = root.path().join("home.sqlite3");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[60..64].copy_from_slice(&u32::MAX.wrapping_shr(1).to_be_bytes());
        std::fs::write(&path, bytes).unwrap();
        let mut args = ServeArgs::test_plugin_check(root.path());
        refuse_newer(&args, ledger_format::READER).unwrap();
        args.home_admission_config = Some(config);
        assert!(check(&args).unwrap().refusal.is_some());
        assert!(refuse_newer(&args, ledger_format::READER).is_err());
    }
}
