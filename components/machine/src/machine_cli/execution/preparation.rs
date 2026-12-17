//! Target-owned validation of storage aliases; the durable binding is immutable.
use super::*;
use crate::execution_environment::PreparationV1;

pub(super) fn same_source(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right && left.is_dir(),
        _ => false,
    }
}

pub(super) fn accepts_source_alias(intent: &PreparationV1, binding: &BindingV1) -> bool {
    if intent.validate().is_err()
        || !same_source(&intent.source_path, &binding.workspace.source_path)
    {
        return false;
    }
    let mut resolved = intent.clone();
    resolved
        .source_path
        .clone_from(&binding.workspace.source_path);
    resolved.accepts(binding)
}

pub(super) fn owns_managed_child(
    manager: &Manager,
    child: &crate::execution_environment::ManagedChildV1,
    session: &crate::runtime_wire::StartSession,
) -> bool {
    if manager.service_id.is_none()
        || !child.accepts(&session.session_id, &manager.machine_id, &session.cwd)
    {
        return false;
    }
    let directory = manager.root.join("managed").join(&child.session_id);
    let workspace = directory.join("workspace");
    let marker = directory.join("snapshot.json");
    if Path::new(&child.cwd) != workspace
        || directory.canonicalize().ok().as_ref() != Some(&directory)
        || workspace.canonicalize().ok().as_ref() != Some(&workspace)
    {
        return false;
    }
    for path in [&directory, &marker] {
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return false;
        };
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.mode() & 0o077 != 0
            || (path == &directory && !metadata.is_dir())
            || (path == &marker && (!metadata.is_file() || metadata.len() > 16384))
        {
            return false;
        }
    }
    std::fs::read(marker)
        .ok()
        .and_then(|bytes| {
            serde_json::from_slice::<crate::execution_environment::ManagedChildV1>(&bytes).ok()
        })
        .as_ref()
        == Some(child)
}

impl Manager {
    pub(super) async fn handle_managed_input(
        &self,
        action: Action,
        workspaces: &[MachineWorkspace],
    ) -> Response {
        use crate::managed_calls::snapshot;
        if self.service_id.is_none() || self.machine_id == "local" {
            return Response::Refused {
                reason: Refusal::InvalidRequest,
            };
        }
        let roots = self.worktrees.clone();
        let sources: Vec<PathBuf> = workspaces
            .iter()
            .map(|workspace| PathBuf::from(&workspace.canonical_path))
            .collect();
        let round = match action {
            Action::PreflightManagedRound { preflight } => {
                return match snapshot::preflight(*preflight, roots, sources).await {
                    Ok(()) => Response::ManagedRoundPreflight { refused: None },
                    // An infrastructure failure is not invalid input.
                    Err("git_unavailable" | "snapshot_timeout") => Response::Refused {
                        reason: Refusal::Unavailable,
                    },
                    Err(code) => Response::ManagedRoundPreflight {
                        refused: Some(code.into()),
                    },
                };
            }
            Action::DeliverManagedArtifact { delivery } => {
                return match snapshot::deliver(&self.managed_root(), &self.machine_id, &delivery) {
                    Ok(path) => Response::ManagedArtifact { path },
                    Err(code) => Response::ManagedRoundRefused { code: code.into() },
                };
            }
            Action::PrepareManagedRound { round } if round.validate() => round,
            _ => {
                return Response::Refused {
                    reason: Refusal::InvalidRequest,
                };
            }
        };
        if std::fs::create_dir_all(&self.root)
            .and_then(|()| {
                std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700))
            })
            .is_err()
        {
            return Response::ManagedRoundRefused {
                code: "preparation_failed".into(),
            };
        }
        let managed = self.managed_root();
        match snapshot::prepare(&managed, &self.machine_id, &round, &roots, &sources).await {
            Ok(prepared) => Response::ManagedRound { prepared },
            Err(code) => Response::ManagedRoundRefused { code: code.into() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn legacy_physical_source_preparation_reuses_the_same_keeper() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let alias = root.path().join("alias");
        std::fs::create_dir(&source).unwrap();
        std::os::unix::fs::symlink(&source, &alias).unwrap();
        let executor = keeper::Executor {
            command: "/unused-executor".into(),
            sha256: "a".repeat(64),
            version: "1.0.0".into(),
        };
        let manager = Manager::new(
            Some(format!("svc-{}", "1".repeat(32))),
            "target".into(),
            root.path(),
            Some(Configuration {
                schema: 1,
                host_command: "/unused-keeper".into(),
                executor: executor.clone(),
                agent_cli: Some(keeper::Executor {
                    command: "/nix/store/new-generation/bin/cowboy".into(),
                    sha256: "b".repeat(64),
                    version: "2.0.0".into(),
                }),
                retention: None,
                sandbox: None,
            }),
            false,
        )
        .unwrap();
        let mut binding = crate::execution_environment::fixture().decode().unwrap();
        binding.environment.machine_id = "target".into();
        binding.environment.incarnation = random_id();
        binding.workspace.source_path = source.display().to_string();
        let workspaces = vec![MachineWorkspace {
            id: binding.workspace.id.clone(),
            display_name: "Fixture".into(),
            canonical_path: alias.display().to_string(),
        }];
        let directory = manager.root.join("session");
        std::fs::create_dir_all(&directory).unwrap();
        let contract = LaunchContract {
            schema: 1,
            session_id: "session".into(),
            binding: binding.clone(),
            executor,
            agent_cli: None,
            capability: "fixture".into(),
            environment: BTreeMap::new(),
            call_context: None,
            managed: None,
        };
        let path = directory.join("contract.json");
        let original = serde_json::to_vec(&contract).unwrap();
        std::fs::write(&path, &original).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let socket = control_socket(&directory, &binding).unwrap();
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let scope = Scope::from_binding(&binding);
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: keeper::Request = serde_json::from_str(&line).unwrap();
            assert!(matches!(request.command, keeper::Command::Describe));
            assert_eq!(request.scope, scope);
            let response = keeper::Response::Ready {
                scope,
                initialization: serde_json::json!({}),
                event_cursor: 0,
            };
            stream
                .get_mut()
                .write_all(format!("{}\n", serde_json::to_string(&response).unwrap()).as_bytes())
                .await
                .unwrap();
        });
        assert_eq!(
            manager
                .prepare(
                    "session",
                    &binding.workspace.id,
                    binding.runtime.clone(),
                    None,
                    None,
                    &workspaces
                )
                .await
                .unwrap(),
            binding
        );
        peer.await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(root.path(), &alias).unwrap();
        assert_eq!(
            manager
                .prepare(
                    "session",
                    &binding.workspace.id,
                    binding.runtime.clone(),
                    None,
                    None,
                    &workspaces
                )
                .await,
            Err(Refusal::IdentityMismatch)
        );
        std::fs::remove_file(socket.parent().unwrap()).unwrap();
    }

    #[test]
    fn storage_alias_preserves_all_other_preparation_fences() {
        let root = tempfile::tempdir().unwrap();
        let physical = root.path().join("physical");
        let alias = root.path().join("alias");
        std::fs::create_dir(&physical).unwrap();
        std::os::unix::fs::symlink(&physical, &alias).unwrap();
        let mut binding = crate::execution_environment::fixture().decode().unwrap();
        binding.workspace.source_path = physical.display().to_string();
        let intent = PreparationV1 {
            schema: 1,
            phase: "preparing".into(),
            runtime: binding.runtime.clone(),
            machine_id: binding.environment.machine_id.clone(),
            workspace_id: binding.workspace.id.clone(),
            source_path: alias.display().to_string(),
            executor_digest: binding.environment.executor_digest.clone(),
        };
        assert!(!intent.accepts(&binding));
        assert!(accepts_source_alias(&intent, &binding));
        let mut changed = binding.clone();
        changed.runtime.cwd.push_str("/other");
        assert!(!accepts_source_alias(&intent, &changed));
        changed = binding.clone();
        changed.environment.executor_digest = format!("sha256:{}", "f".repeat(64));
        assert!(!accepts_source_alias(&intent, &changed));
        changed = binding.clone();
        changed.workspace.id.push_str("-other");
        assert!(!accepts_source_alias(&intent, &changed));
        std::fs::remove_file(&alias).unwrap();
        assert!(!accepts_source_alias(&intent, &binding));
        std::os::unix::fs::symlink(root.path(), &alias).unwrap();
        assert!(!accepts_source_alias(&intent, &binding));
    }
}
