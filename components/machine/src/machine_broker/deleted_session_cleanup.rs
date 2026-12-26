//! Reclaim deleted Session artifacts only after the process owner is collected.
use super::*;
use crate::session_workspace::reclaim::ReclaimTarget;

impl Broker {
    /// Replay only terminal IDs already committed to the admitted deletion
    /// journal. An absent broker declaration is never historical deletion proof.
    pub(super) fn resume_deleted_runtime_cleanup(self: &Arc<Self>) {
        if self.runtime_cleanup.is_none() {
            return;
        }
        let deleted = self
            .deletion_journal
            .lock()
            .as_ref()
            .filter(|journal| journal.writer_enabled())
            .map(|journal| journal.deleted().clone())
            .unwrap_or_default();
        if deleted.is_empty() {
            return;
        }
        let broker = Arc::clone(self);
        tokio::spawn(async move {
            for session_id in deleted {
                broker.cleanup_deleted_runtime(&session_id).await;
            }
        });
    }

    pub(super) fn cleanup_deleted_session(
        self: &Arc<Self>,
        session_id: &str,
        command_id: &str,
    ) -> tokio::task::JoinHandle<()> {
        let broker = Arc::clone(self);
        let session_id = session_id.to_owned();
        let command_id = command_id.to_owned();
        tokio::spawn(async move {
            // Independent nominations: a refused runtime entry must not block
            // ordinary worktree reclamation, and vice versa. Both use the
            // same per-session lifecycle gate.
            tokio::join!(
                broker.cleanup_deleted_runtime(&session_id),
                broker.cleanup_deleted_worktree(&session_id, &command_id, None)
            );
        })
    }

    async fn cleanup_deleted_runtime(&self, session_id: &str) {
        let Some(cleanup) = self.runtime_cleanup.as_ref() else {
            return;
        };
        let (attempt_limit, mut delay) = *self.cleanup_retry.lock();
        for attempt in 1..=attempt_limit {
            let gate = self.session_lifecycle_gate(session_id);
            let guard = gate.lock().await;
            match self.cleanup_deleted_runtime_pass(cleanup, session_id).await {
                Ok(()) => return,
                Err(error) => tracing::warn!(
                    session = %session_id, %error, attempt,
                    "deleted session runtime cleanup refused"
                ),
            }
            drop(guard);
            if attempt < attempt_limit {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(60));
            }
        }
    }

    /// Caller holds the lifecycle gate throughout observation, owner-exit
    /// confirmation and reclamation. Runtime entries have no worktree
    /// nomination: their cwd is deliberately outside worktree roots.
    async fn cleanup_deleted_runtime_pass(
        &self,
        cleanup: &runtime_cleanup::RuntimeCleanup,
        session_id: &str,
    ) -> Result<()> {
        let terminal = {
            // Match the broker's canonical lock order, and do not keep any
            // registry lock across filesystem I/O or worker exit.
            let cancelled = self.cancelled_sessions.lock();
            let deleted = self.permanently_deleted_sessions.lock();
            cancelled.contains(session_id)
                && deleted.contains(session_id)
                && !self.sessions.lock().contains_key(session_id)
        };
        if !terminal {
            return Ok(());
        }
        self.check_deletion_journal()?;
        let Some(runtime) = cleanup.entry(session_id)? else {
            return Ok(());
        };
        if self.args.spawn_mode != SpawnMode::SystemdUser
            && !self.has_deleted_session_owner_exit_proof()
        {
            return Ok(());
        }
        let deadline = tokio::time::Instant::now() + self.args.worker_ready_timeout;
        while self.launching.lock().contains(session_id) {
            if tokio::time::Instant::now() >= deadline {
                anyhow::bail!("worker launch did not settle before runtime cleanup");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // A broker socket disconnect is not process-exit proof.
        self.confirm_deleted_session_owner_exit(session_id).await?;
        self.workers.lock().remove(session_id);
        crate::machine_floor::p10_runtime::remove_worker_lease(session_id);
        self.check_deletion_journal()?;
        let cleanup = cleanup.clone();
        let session_id = session_id.to_owned();
        tokio::task::spawn_blocking(move || {
            // Re-observe after waiting for exit. Refuse a changed root or
            // directory rather than following an ancestor link.
            if let Some(current) = cleanup.entry(&session_id)? {
                runtime.verify_same(&current)?;
                current.remove(&session_id)?;
                tracing::info!(session = %session_id, "reclaimed deleted session runtime entry");
            }
            Ok::<(), anyhow::Error>(())
        })
        .await
        .context("joining runtime entry cleanup")??;
        Ok(())
    }

    /// The owner wait can outlive a checkout or an ancestor. Revalidate
    /// before the first destructive effect, including Cargo cleanup.
    async fn reclaim_after_exit(
        self: &Arc<Self>,
        id: &str,
        workspace: &crate::session_workspace::CleanupWorkspace,
        reclaim: Option<&ReclaimTarget>,
    ) -> Result<Option<Vec<PathBuf>>> {
        if let Some(target) = reclaim {
            self.require_cleanup_writer(id, true)?;
            if workspace.verify_source(target).await.is_err() {
                workspace.log_retention("check_failed");
                self.retire_cleanup_continuation(id).await;
                return Ok(None);
            }
        }
        let removed = crate::session_workspace::cleanup_build_artifacts(workspace).await?;
        if let Some(target) = reclaim {
            self.require_cleanup_writer(id, true)?;
            workspace.reclaim_source(target).await;
        }
        Ok(Some(removed))
    }

    async fn cleanup_deleted_worktree(
        self: &Arc<Self>,
        session_id: &str,
        command_id: &str,
        reclaim: Option<&ReclaimTarget>,
    ) {
        let broker = self;
        let (attempt_limit, first_delay) = *broker.cleanup_retry.lock();
        let mut retry_delay = first_delay;
        let mut failures = 0_usize;
        loop {
            let gate = broker.session_lifecycle_gate(session_id);
            let _guard = gate.lock().await;
            let outcome: Result<Option<Vec<PathBuf>>> = async {
                let Some(workspace) = broker
                    .deleted_session_workspaces
                    .lock()
                    .get(session_id)
                    .cloned()
                else {
                    return Ok(None);
                };
                if workspace.command_id != command_id {
                    return Ok(None);
                }
                if broker.args.spawn_mode != SpawnMode::SystemdUser
                    && !broker.has_deleted_session_owner_exit_proof()
                {
                    broker.deleted_session_workspaces.lock().remove(session_id);
                    tracing::warn!(
                        session = %session_id,
                        "preserving deleted session build artifacts because direct mode has no process-exit proof"
                    );
                    return Ok(None);
                }
                if !broker.cancelled_sessions.lock().contains(session_id)
                    || broker.sessions.lock().contains_key(session_id)
                {
                    broker.deleted_session_workspaces.lock().remove(session_id);
                    tracing::debug!(
                        session = %session_id,
                        "cancelled session became live; preserving build artifacts"
                    );
                    return Ok(None);
                }

                let deadline =
                    tokio::time::Instant::now() + broker.args.worker_ready_timeout;
                while broker.launching.lock().contains(session_id) {
                    if tokio::time::Instant::now() >= deadline {
                        anyhow::bail!("worker launch did not settle before cleanup");
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }

                // Production workers are transient user-systemd units. The
                // unit disappearing is the owner-exit proof; a broker socket
                // disconnect alone is deliberately insufficient.
                broker
                    .confirm_deleted_session_owner_exit(session_id)
                    .await?;
                broker.workers.lock().remove(session_id);
                crate::machine_floor::p10_runtime::remove_worker_lease(session_id);
                let removed = broker.reclaim_after_exit(session_id, &workspace.workspace, reclaim).await?;
                if broker
                    .deleted_session_workspaces
                    .lock()
                    .get(session_id)
                    .is_some_and(|current| current.command_id == command_id)
                {
                    broker.deleted_session_workspaces.lock().remove(session_id);
                }
                Ok(removed)
            }
            .await;

            match outcome {
                Ok(None) => return,
                Ok(Some(removed)) if removed.is_empty() => {
                    tracing::debug!(session = %session_id, "deleted session had no marked Cargo targets");
                    broker.retire_cleanup_continuation(session_id).await;
                    return;
                }
                Ok(Some(removed)) => {
                    tracing::info!(
                        session = %session_id,
                        targets = removed.len(),
                        "reclaimed deleted session Cargo targets"
                    );
                    broker.retire_cleanup_continuation(session_id).await;
                    return;
                }
                Err(error)
                    if error
                        .downcast_ref::<crate::session_workspace::CleanupRootChanged>()
                        .is_some()
                        || error
                            .downcast_ref::<crate::session_workspace::CleanupTargetChanged>()
                            .is_some() =>
                {
                    broker.deleted_session_workspaces.lock().remove(session_id);
                    tracing::warn!(session = %session_id, %error,
                        "preserving artifacts after observed cleanup directory or marker change; retiring cleanup");
                    broker.retire_cleanup_continuation(session_id).await;
                    return;
                }
                Err(error) => {
                    failures += 1;
                    let nominated = broker
                        .cleanup_continuations
                        .lock()
                        .as_ref()
                        .is_some_and(|store| store.contains(session_id));
                    if failures >= attempt_limit && (nominated || reclaim.is_some()) {
                        // Release the root, target and marker handles. The
                        // durable nomination observes the root again and
                        // rescans after the next Machine restart.
                        let mut workspaces = broker.deleted_session_workspaces.lock();
                        if workspaces
                            .get(session_id)
                            .is_some_and(|current| current.command_id == command_id)
                        {
                            workspaces.remove(session_id);
                        }
                        drop(workspaces);
                        tracing::warn!(
                            session = %session_id,
                            %error,
                            attempts = failures,
                            "deleted session cleanup keeps failing; releasing its handles and leaving the durable continuation for the next Machine restart"
                        );
                        return;
                    }
                    tracing::warn!(
                        session = %session_id,
                        %error,
                        delay_seconds = retry_delay.as_secs(),
                        "deleted session build-artifact cleanup failed closed; retrying"
                    );
                }
            }
            drop(_guard);
            tokio::time::sleep(retry_delay).await;
            retry_delay = (retry_delay * 2).min(Duration::from_secs(60));
        }
    }
}

impl Broker {
    fn require_cleanup_writer(&self, id: &str, committed: bool) -> Result<()> {
        let journal = self.deletion_journal.lock();
        let journal = journal.as_ref().context("no deletion journal")?;
        journal.check()?;
        anyhow::ensure!(
            journal.writer_enabled() && (!committed || journal.deleted().contains(id)),
            "terminal writer proof unavailable"
        );
        Ok(())
    }
}

impl DurableStateView {
    pub(crate) fn terminal(&self, id: &str) -> Result<bool> {
        let broker = self
            .0
            .lock()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .context("broker unavailable")?;
        let guard = broker.deletion_journal.lock();
        let Some(journal) = guard.as_ref() else {
            return Ok(false);
        };
        journal.check()?;
        Ok(journal.deleted().contains(id))
    }

    /// Only the Controller-authorized operation enters here. A plain stop or
    /// a resumed advisory nomination still reclaims build artifacts only.
    pub(crate) async fn reclaim_worktree(
        &self,
        id: &str,
        workspace: crate::session_workspace::CleanupWorkspace,
        target: ReclaimTarget,
    ) -> Result<()> {
        let broker = self
            .0
            .lock()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .context("broker unavailable")?;
        let gate = broker.session_lifecycle_gate(id);
        let guard = gate.lock().await;
        broker.require_cleanup_writer(id, false)?;
        // Do not nest registry guards. A colocated stop may still be
        // collecting its worker, which the shared cleanup waits for below.
        let terminal = broker.permanently_deleted_sessions.lock().contains(id);
        let declared = broker.sessions.lock().contains_key(id);
        let launching = broker.launching.lock().contains(id);
        let attached = broker.workers.lock().contains_key(id);
        anyhow::ensure!(
            !declared && (terminal || (!launching && !attached)),
            "session still owned"
        );
        let root = workspace.root_identity()?;
        anyhow::ensure!(
            !broker
                .cleanup_continuations
                .lock()
                .as_ref()
                .is_some_and(|store| store.conflicts(id, root)),
            "prior cleanup observed a different worktree"
        );
        workspace
            .verify_source(&target)
            .await
            .inspect_err(|_| workspace.log_retention("check_failed"))?;
        broker.record_deletion(id).await?;
        broker.require_cleanup_writer(id, true)?;
        let command_id = format!("reclaim-{id}");
        broker.record_cleanup_continuation(id, root).await;
        broker.deleted_session_workspaces.lock().insert(
            id.to_owned(),
            DeletedWorkspace {
                workspace,
                command_id: command_id.clone(),
            },
        );
        drop(guard);
        broker
            .cleanup_deleted_worktree(id, &command_id, Some(&target))
            .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, symlink};

    fn owner() -> deletions::Owner {
        deletions::Owner {
            machine_id: "runtime-machine".into(),
            service_id: Some(format!("svc-{}", "1".repeat(32))),
        }
    }

    fn broker(state: &Path, collected: bool) -> Arc<Broker> {
        let mut broker = Broker::new(MachineBrokerArgs {
            socket: state.join("unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".into(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: super::super::tests::test_provider_store(),
            worktree_root: state.join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: Some(state.to_owned()),
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        broker.runtime_cleanup = runtime_cleanup::RuntimeCleanup::new(state, &owner());
        broker
            .deleted_session_owner_collected
            .store(collected, Ordering::Release);
        broker.cleanup_retry.lock().0 = 1;
        Arc::new(broker)
    }

    impl DurableStateView {
        pub(crate) async fn assert_changed_source_refused_after_exit(
            &self,
            id: &str,
            workspace: &crate::session_workspace::CleanupWorkspace,
            target: &ReclaimTarget,
        ) {
            let broker = self.0.lock().as_ref().unwrap().upgrade().unwrap();
            let gate = broker.session_lifecycle_gate(id);
            let _guard = gate.lock().await;
            broker.record_deletion(id).await.unwrap();
            assert!(
                broker
                    .reclaim_after_exit(id, workspace, Some(target))
                    .await
                    .unwrap()
                    .is_none()
            );
        }

        /// The Controller's plain stop, as it arrives.
        pub(crate) async fn stop_from_controller(&self, id: &str, command: &str) {
            let broker = self.0.lock().as_ref().unwrap().upgrade().unwrap();
            super::super::handle_core_command(
                &broker,
                CoreCommand::StopSession {
                    session_id: id.into(),
                    command_id: command.into(),
                },
            )
            .await;
        }

        pub(crate) fn cleanup_fixture(state: &Path) -> (Self, impl Sized) {
            let broker = broker(state, true);
            broker.attach_deletion_journal(
                deletions::Journal::open(&state.join("deletions"), owner(), true).unwrap(),
            );
            let view = Self::default();
            view.attach(&broker);
            (view, broker)
        }
    }

    fn runtime_root(state: &Path) -> PathBuf {
        execution_namespace_root(
            &state.canonicalize().unwrap(),
            owner().service_id.as_deref(),
        )
        .join("runtime")
    }

    fn entry(state: &Path, session_id: &str) -> PathBuf {
        let root = runtime_root(state);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .unwrap();
        let directory = root.join(session_id);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let marker = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.join("entry.json"))
            .unwrap();
        serde_json::to_writer(
            marker,
            &serde_json::json!({
                "schema": 1, "service_id": owner().service_id, "session_id": session_id,
                "runtime": {"machine_id": owner().machine_id, "cwd": directory},
            }),
        )
        .unwrap();
        std::fs::create_dir(directory.join(".cowboy-claude-test")).unwrap();
        std::fs::write(directory.join(".cowboy-claude-test/config.json"), "{}").unwrap();
        directory
    }

    async fn cleanup(broker: &Arc<Broker>, id: &str) {
        tokio::time::timeout(
            Duration::from_secs(3),
            broker.cleanup_deleted_session(id, "delete"),
        )
        .await
        .unwrap()
        .unwrap();
    }

    fn terminal(broker: &Broker, id: &str) {
        broker.cancelled_sessions.lock().insert(id.to_owned());
        broker
            .permanently_deleted_sessions
            .lock()
            .insert(id.to_owned());
    }

    #[tokio::test]
    async fn execution_runtime_cleanup_after_permanent_stop_and_confirmed_owner_exit() {
        let state = tempfile::tempdir().unwrap();
        let id = "sess-delete";
        let directory = entry(state.path(), id);
        let other = entry(state.path(), "sess-other");
        let broker = broker(state.path(), false);
        // A real owner-stop, not a reset, commits the terminal fence. No
        // worktree nomination exists for this split runtime directory.
        broker.sessions.lock().insert(
            id.into(),
            serde_json::from_value(serde_json::json!({
                "session_id": id, "provider": "codex", "generation": "gen-1", "cwd": directory,
            }))
            .unwrap(),
        );
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: id.into(),
                command_id: "delete".into(),
            },
        )
        .await;
        assert!(broker.permanently_deleted_sessions.lock().contains(id));
        cleanup(&broker, id).await;
        assert!(directory.is_dir(), "no confirmed owner exit");
        broker
            .deleted_session_owner_collected
            .store(true, Ordering::Release);
        symlink(&other, directory.join("external")).unwrap();
        cleanup(&broker, id).await;
        assert!(!directory.exists());
        assert!(other.join(".cowboy-claude-test/config.json").is_file());
        cleanup(&broker, id).await; // idempotent
        let gate = broker.session_lifecycle_gate(id);
        let _guard = gate.lock().await;
        broker
            .cleanup_deleted_runtime_pass(broker.runtime_cleanup.as_ref().unwrap(), id)
            .await
            .unwrap();
        assert!(other.is_dir());
    }

    #[tokio::test]
    async fn execution_runtime_cleanup_replays_only_durably_deleted_ids() {
        let state = tempfile::tempdir().unwrap();
        let deleted = entry(state.path(), "sess-deleted");
        let preserved = entry(state.path(), "sess-hibernated");
        let path = state.path().join("deletions");
        let mut journal = deletions::Journal::open(&path, owner(), true).unwrap();
        journal.mark_deleted("sess-deleted").unwrap();
        let broker = broker(state.path(), true);
        broker.attach_deletion_journal(journal);
        broker.resume_deleted_runtime_cleanup();
        tokio::time::timeout(Duration::from_secs(3), async {
            while deleted.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(preserved.join("entry.json").is_file());
    }

    #[tokio::test]
    async fn execution_runtime_cleanup_waits_for_launch_to_settle() {
        let state = tempfile::tempdir().unwrap();
        let id = "sess-launching";
        let directory = entry(state.path(), id);
        let broker = broker(state.path(), true);
        terminal(&broker, id);
        broker.launching.lock().insert(id.into());
        let task = broker.cleanup_deleted_session(id, "delete");
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(directory.is_dir());
        assert!(!task.is_finished());
        broker.launching.lock().remove(id);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        assert!(!directory.exists());
    }

    #[tokio::test]
    async fn execution_runtime_cleanup_refuses_root_and_session_links_and_unsafe_ids() {
        let state = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let id = "sess-deleted";
        let directory = entry(state.path(), id);
        let root = runtime_root(state.path());
        let broker = broker(state.path(), true);
        terminal(&broker, id);
        let external = outside.path().join(id);
        std::fs::rename(&directory, &external).unwrap();
        symlink(&external, &directory).unwrap();
        assert!(broker.runtime_cleanup.as_ref().unwrap().entry(id).is_err());
        cleanup(&broker, id).await;
        assert!(directory.symlink_metadata().unwrap().is_symlink());
        assert!(external.join(".cowboy-claude-test/config.json").is_file());
        std::fs::remove_file(&directory).unwrap();
        std::fs::rename(&external, &directory).unwrap();
        let moved = root.with_extension("moved");
        std::fs::rename(&root, &moved).unwrap();
        symlink(&moved, &root).unwrap();
        assert!(broker.runtime_cleanup.as_ref().unwrap().entry(id).is_err());
        cleanup(&broker, id).await;
        assert!(moved.join(id).is_dir());
        terminal(&broker, "../runtime.moved/sess-deleted");
        assert!(
            broker
                .runtime_cleanup
                .as_ref()
                .unwrap()
                .entry("../runtime.moved/sess-deleted")
                .is_err()
        );
        cleanup(&broker, "../runtime.moved/sess-deleted").await;
        assert!(moved.join(id).join("entry.json").is_file());
    }

    #[tokio::test]
    async fn execution_runtime_cleanup_keeps_live_reset_and_unmarked_entries() {
        let state = tempfile::tempdir().unwrap();
        let broker = broker(state.path(), true);
        for id in [
            "sess-live",
            "sess-reset",
            "sess-unreferenced",
            "sess-invalid-marker",
        ] {
            let directory = entry(state.path(), id);
            if id == "sess-live" {
                terminal(&broker, id);
                broker.sessions.lock().insert(id.into(), serde_json::from_value(serde_json::json!({
                    "session_id": id, "provider": "codex", "generation": "gen-1", "cwd": directory,
                })).unwrap());
            } else if id == "sess-reset" {
                broker.cancelled_sessions.lock().insert(id.into());
            } else if id == "sess-invalid-marker" {
                terminal(&broker, id);
                std::fs::write(directory.join("entry.json"), "{}").unwrap();
            }
            cleanup(&broker, id).await;
            assert!(
                directory.join(".cowboy-claude-test/config.json").is_file(),
                "{id}"
            );
        }
    }
}
