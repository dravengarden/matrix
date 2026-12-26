//! Bounded checkout inventory and routing into the broker's terminal cleanup.
use super::*;
use crate::machine_protocol::execution::{CLEANUP_PAGE, CleanupOperation, WorktreeCandidate};
use crate::session_workspace::{
    CleanupWorkspace, capture_cleanup_workspace, reclaim::ReclaimTarget,
};

#[derive(Default)]
pub(super) struct Inventory {
    cursor: parking_lot::Mutex<Option<Cursor>>,
    pending: Arc<parking_lot::Mutex<std::collections::HashSet<String>>>,
}

type Cursor = Box<dyn Iterator<Item = std::io::Result<std::fs::DirEntry>> + Send>;

struct Observation {
    candidate: WorktreeCandidate,
    workspace: CleanupWorkspace,
    source: ReclaimTarget,
}

impl Manager {
    fn observe_checkout(&self, id: &str) -> Result<Observation> {
        ensure!(keeper::valid_operation_id(id), "invalid session");
        let root = self.worktrees.for_cleanup(id)?;
        let checkout = root.join(id);
        let workspace = capture_cleanup_workspace(root, id, &checkout)?;
        if checkout.canonicalize()? != checkout {
            workspace.log_retention("check_failed");
            anyhow::bail!("noncanonical checkout");
        }
        let journaled = self
            .broker_state
            .as_ref()
            .context("no broker")?
            .terminal(id)?;
        let dir = self.root.join(id);
        let (runtime, incarnation, source) = match dir.symlink_metadata() {
            Ok(metadata) => {
                ensure!(metadata.is_dir(), "invalid execution directory");
                let contract = read_contract(&dir.join("contract.json"))?;
                let binding = contract.binding;
                ensure!(
                    contract.session_id == id
                        && binding.environment.machine_id == self.machine_id
                        && binding.managed.is_none()
                        && binding.workspace.is_isolated_for(id)
                        && Path::new(&binding.workspace.cwd).starts_with(&checkout)
                        && Path::new(&binding.workspace.cwd).canonicalize()?
                            == Path::new(&binding.workspace.cwd),
                    "foreign execution workspace"
                );
                // closed.json is only intent. stopped.json is written after
                // the keeper has exited and binds this exact incarnation.
                validate_close_marker(&dir.join("stopped.json"), &binding)
                    .map_err(|reason| anyhow::anyhow!("execution stop unconfirmed: {reason:?}"))?;
                (
                    binding.runtime.machine_id,
                    Some(binding.environment.incarnation),
                    Some(PathBuf::from(binding.workspace.source_path)),
                )
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (self.machine_id.clone(), None, None)
            }
            Err(error) => return Err(error.into()),
        };
        let source = workspace
            .observe_source(source)
            .inspect_err(|_| workspace.log_retention("check_failed"))?;
        let candidate = WorktreeCandidate {
            session_id: id.to_owned(),
            runtime,
            incarnation: incarnation.unwrap_or_else(|| source.incarnation().to_owned()),
            journaled,
            root_identity: serde_json::to_string(&workspace.root_identity()?)?,
        };
        Ok(Observation {
            candidate,
            workspace,
            source,
        })
    }

    fn checkout_page(&self) -> Vec<String> {
        let mut cursor = self.cleanup.cursor.lock();
        let entries = cursor.get_or_insert_with(|| {
            let roots: Vec<_> = self.worktrees.all().map(Path::to_owned).collect();
            Box::new(
                roots
                    .into_iter()
                    .filter_map(|root| std::fs::read_dir(root).ok())
                    .flatten(),
            )
        });
        let mut ids = Vec::new();
        for _ in 0..CLEANUP_PAGE {
            let Some(entry) = entries.next() else {
                *cursor = None;
                break;
            };
            if let Ok(entry) = entry
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
                && let Ok(id) = entry.file_name().into_string()
            {
                ids.push(id);
            }
        }
        ids
    }

    pub(super) fn worktree_cleanup(&self, operation: CleanupOperation) -> Response {
        let refused = Response::Refused {
            reason: Refusal::Unavailable,
        };
        let Some(broker) = self.broker_state.clone() else {
            return refused;
        };
        match operation {
            CleanupOperation::Terminal { session_id } => match broker.terminal(&session_id) {
                Ok(deleted) => Response::Terminal { deleted },
                Err(_) => refused,
            },
            CleanupOperation::Inspect { session_id } => {
                let ids = session_id.map_or_else(|| self.checkout_page(), |id| vec![id]);
                let candidates = ids
                    .into_iter()
                    .filter_map(|id| self.observe_checkout(&id).ok().map(|item| item.candidate))
                    .collect();
                Response::Worktrees { candidates }
            }
            CleanupOperation::Reclaim { candidate } => {
                let id = candidate.session_id.clone();
                let Ok(current) = self.observe_checkout(&id) else {
                    return refused;
                };
                if current.candidate != candidate {
                    current.workspace.log_retention("check_failed");
                    return refused;
                }
                let pending = Arc::clone(&self.cleanup.pending);
                {
                    let mut jobs = pending.lock();
                    if jobs.len() >= CLEANUP_PAGE {
                        return refused;
                    }
                    if !jobs.insert(id.clone()) {
                        return Response::CleanupAccepted;
                    }
                }
                // Queue at most one bounded page and keep heavy Git and
                // artifact I/O off the execution request's reply deadline.
                static LIMIT: Semaphore = Semaphore::const_new(2);
                tokio::spawn(async move {
                    let _permit = LIMIT.acquire().await;
                    if let Err(error) = broker
                        .reclaim_worktree(&id, current.workspace, current.source)
                        .await
                    {
                        tracing::warn!(session = %id, %error, "worktree cleanup refused");
                    }
                    pending.lock().remove(&id);
                });
                Response::CleanupAccepted
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_broker::DurableStateView;
    use crate::session_workspace::{PrepareWorkspaceRequest, prepare};

    fn git(path: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .current_dir(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    async fn fixture(
        state: &Path,
        id: &str,
    ) -> (
        Manager,
        DurableStateView,
        impl Sized,
        crate::session_workspace::PreparedWorkspace,
    ) {
        let (view, owner) = DurableStateView::cleanup_fixture(state);
        let manager = Manager::new(Some("svc-1".into()), "hawk".into(), state, None, false)
            .unwrap()
            .with_broker_state(view.clone());
        let source = state.join("source");
        git(state, &["init", "-b", "main", "source"]);
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
        );
        git(state, &["clone", "--bare", "source", "remote"]);
        git(
            &source,
            &[
                "remote",
                "add",
                "origin",
                state.join("remote").to_str().unwrap(),
            ],
        );
        let prepared = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: id.into(),
                ..Default::default()
            },
            manager.worktrees.primary(),
        )
        .await
        .unwrap();
        (manager, view, owner, prepared)
    }

    async fn drain(manager: &Manager) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !manager.cleanup.pending.lock().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn deleted_session_worktree_web_without_binding_requires_absent_marker() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap();
        let id = "sess-web";
        let (manager, view, _owner, prepared) = fixture(&state, id).await;
        let path = PathBuf::from(prepared.path);
        let candidate = manager.observe_checkout(id).unwrap().candidate;
        assert_eq!(candidate.runtime, "hawk");
        assert_eq!(candidate.incarnation, "@unattested-web");
        let marker = state
            .join("source/.git/worktrees")
            .join(id)
            .join("cowboy-colocated.json");
        let reclaim = || {
            manager.worktree_cleanup(CleanupOperation::Reclaim {
                candidate: candidate.clone(),
            })
        };
        std::fs::write(&marker, "{").unwrap();
        assert!(manager.observe_checkout(id).is_err());
        assert!(matches!(reclaim(), Response::Refused { .. }));
        let attestation = |session: &str| {
            serde_json::json!({"schema":1,"session_id":session,
            "preparation_id":"prep-1", "worktree_incarnation":"a".repeat(32)})
            .to_string()
        };
        std::fs::write(&marker, attestation("sess-other")).unwrap();
        assert!(manager.observe_checkout(id).is_err());
        std::fs::write(&marker, attestation(id)).unwrap();
        assert_eq!(
            manager.observe_checkout(id).unwrap().candidate.incarnation,
            "a".repeat(32)
        );
        assert!(matches!(reclaim(), Response::Refused { .. }));
        assert!(!view.terminal(id).unwrap());
        std::fs::remove_file(marker).unwrap();
        assert_eq!(reclaim(), Response::CleanupAccepted);
        drain(&manager).await;
        assert!(view.terminal(id).unwrap());
        assert!(!path.exists());
    }

    /// The Machine cannot tell a stop of a living session from its deletion. It offers
    /// the checkout as deleted, so the Controller needs a proof of its own.
    #[tokio::test]
    async fn a_plain_stop_offers_the_worktree_as_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap();
        let id = "sess-stopped";
        let (manager, view, _owner, prepared) = fixture(&state, id).await;
        let work = PathBuf::from(prepared.path).join("work");
        std::fs::write(&work, "not committed").unwrap();
        assert!(!manager.observe_checkout(id).unwrap().candidate.journaled);
        view.stop_from_controller(id, "reset-1").await;
        assert!(!manager.observe_checkout(id).unwrap().candidate.journaled);
        view.stop_from_controller(id, "stop-1").await;
        assert!(manager.observe_checkout(id).unwrap().candidate.journaled);
        assert_eq!(std::fs::read_to_string(work).unwrap(), "not committed");
    }

    #[tokio::test]
    async fn deleted_session_worktree_split_refuses_symlinked_parent_before_effects() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap();
        let id = "sess-link";
        let (manager, view, _owner, prepared) = fixture(&state, id).await;
        let checkout = PathBuf::from(&prepared.path);
        let (dir, mut contract) =
            super::super::user_mcp_manager_tests::write_test_contract(&manager.root, id);
        contract.binding.workspace.cwd = prepared.path;
        contract.binding.workspace.source_path = prepared.source_path;
        std::fs::write(
            dir.join("contract.json"),
            serde_json::to_vec(&contract).unwrap(),
        )
        .unwrap();
        write_close_marker(&dir, "stopped.json", &contract.binding).unwrap();
        let target = checkout.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        std::fs::write(target.join(".rustc_info.json"), "{}").unwrap();
        std::fs::write(target.join("artifact"), "keep").unwrap();
        let observed = manager.observe_checkout(id).unwrap();
        let waiting = manager.observe_checkout(id).unwrap();
        let root = manager.worktrees.primary();
        let moved = state.join("moved");
        std::fs::rename(root, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, root).unwrap();
        assert!(manager.observe_checkout(id).is_err());
        assert!(matches!(
            manager.worktree_cleanup(CleanupOperation::Reclaim {
                candidate: observed.candidate
            }),
            Response::Refused { .. }
        ));
        // Also simulate the substitution after the second observation,
        // while the queued job is waiting for its lifecycle gate.
        assert!(
            view.reclaim_worktree(id, observed.workspace, observed.source)
                .await
                .is_err()
        );
        assert!(!view.terminal(id).unwrap());
        // If the journal was already committed before the substitution,
        // the post-exit guard must still preserve the marked target.
        view.assert_changed_source_refused_after_exit(id, &waiting.workspace, &waiting.source)
            .await;
        assert_eq!(
            std::fs::read_to_string(target.join("artifact")).unwrap(),
            "keep"
        );
    }

    #[tokio::test]
    async fn deleted_session_worktree_split_reclaims_stopped_checkout_once() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap();
        let id = "sess-backlog";
        let (manager, view, _owner, prepared) = fixture(&state, id).await;
        let source = state.join("source");
        let checkout = PathBuf::from(&prepared.path);
        let (dir, mut contract) =
            super::super::user_mcp_manager_tests::write_test_contract(&manager.root, id);
        contract.binding.workspace.cwd = prepared.path;
        contract.binding.workspace.source_path = prepared.source_path;
        std::fs::write(
            dir.join("contract.json"),
            serde_json::to_vec(&contract).unwrap(),
        )
        .unwrap();
        let send = |operation| {
            manager.request(
                Request {
                    service_id: "svc-1".into(),
                    machine_id: "hawk".into(),
                    action: Action::WorktreeCleanup { operation },
                },
                &[],
            )
        };
        let inspect = || send(CleanupOperation::Inspect { session_id: None });
        write_close_marker(&dir, "closed.json", &contract.binding).unwrap();
        assert!(
            matches!(inspect().await,Response::Worktrees {candidates} if candidates.is_empty())
        );
        write_close_marker(&dir, "stopped.json", &contract.binding).unwrap();
        let Response::Worktrees { mut candidates } = inspect().await else {
            panic!()
        };
        let candidate = candidates.pop().unwrap();
        assert_eq!(candidate.runtime, "ovh");
        let reclaim = || {
            send(CleanupOperation::Reclaim {
                candidate: candidate.clone(),
            })
        };
        let moved = state.join("moved");
        std::fs::rename(&checkout, &moved).unwrap();
        std::fs::create_dir(&checkout).unwrap();
        assert!(matches!(reclaim().await, Response::Refused { .. }));
        std::fs::remove_dir(&checkout).unwrap();
        std::fs::rename(&moved, &checkout).unwrap();
        assert_eq!(reclaim().await, Response::CleanupAccepted);
        drain(&manager).await;
        assert!(view.terminal(id).unwrap());
        assert!(!checkout.exists());
        assert!(source.join(".git").exists());
        assert!(
            matches!(inspect().await,Response::Worktrees {candidates} if candidates.is_empty())
        );
        assert!(matches!(reclaim().await, Response::Refused { .. }));
    }
}
