//! Keeps running keepers' user MCP servers in line with the Device's settings.
use super::*;

impl Manager {
    pub(super) fn user_mcp_policy_with_revision(&self) -> (u64, bool, Vec<String>) {
        let (enabled, allowlist) = match &self.device_config {
            Some(handle) => {
                let current = handle.current();
                (
                    current.get(&crate::config::schema::DEVICE_EXECUTION_USER_MCP),
                    current.get(&crate::config::schema::DEVICE_EXECUTION_USER_MCP_ALLOWLIST),
                )
            }
            None => (true, Vec::new()),
        };
        let mut state = self.user_mcp_policy_state.lock();
        if state.1 != enabled || state.2 != allowlist {
            state.0 = state.0.saturating_add(1);
            state.1 = enabled;
            state.2 = allowlist.clone();
        }
        (state.0, enabled, allowlist)
    }

    /// Level-triggered 5-second reconciliation watcher: on Manager startup and
    /// every tick while `user_mcp == false` or `user_mcp_allowlist` is non-empty,
    /// stops disallowed user MCP servers across all unconfirmed active keepers
    /// with bounded concurrency (8), bypassing the regular 24-permit semaphore.
    pub fn start_user_mcp_reconciler(self: &Arc<Self>) {
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let mut confirmed: HashMap<String, u64> = HashMap::new();
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let (config_revision, enabled, allowlist) = manager.user_mcp_policy_with_revision();
                if enabled && allowlist.is_empty() {
                    continue;
                }
                manager
                    .reconcile_user_mcp_once(enabled, &allowlist, config_revision, &mut confirmed)
                    .await;
            }
        });
    }

    pub(super) async fn reconcile_user_mcp_once(
        &self,
        enabled: bool,
        allowlist: &[String],
        config_revision: u64,
        confirmed: &mut HashMap<String, u64>,
    ) {
        use futures::StreamExt as _;
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        let mut active_sessions = std::collections::HashSet::new();
        let mut pending = Vec::new();
        for entry in entries.flatten() {
            let Some(session_id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !keeper::valid_operation_id(&session_id) {
                continue;
            }
            let directory = entry.path();
            if directory.join("stopped.json").exists() || directory.join("closed.json").exists() {
                continue;
            }
            let contract_path = directory.join("contract.json");
            let Ok(contract) = read_contract(&contract_path) else {
                continue;
            };
            if contract.managed.is_some() || contract.session_id != session_id {
                continue;
            }
            active_sessions.insert(session_id.clone());
            if confirmed.get(&session_id).copied().unwrap_or(0) >= config_revision {
                continue;
            }
            pending.push((session_id, directory, contract));
        }
        confirmed.retain(|session_id, _| active_sessions.contains(session_id));
        if pending.is_empty() {
            return;
        }
        let keep_allowlist = if enabled {
            Some(allowlist.to_vec())
        } else {
            None
        };
        let results: Vec<(String, bool)> = futures::stream::iter(pending)
            .map(|(session_id, directory, contract)| {
                let keep = keep_allowlist.clone();
                async move {
                    let clean = self
                        .stop_user_mcp_for_keeper(&directory, &contract, keep, config_revision)
                        .await;
                    (session_id, clean)
                }
            })
            .buffer_unordered(8)
            .collect()
            .await;
        for (session_id, clean) in results {
            if clean {
                confirmed.insert(session_id, config_revision);
            }
        }
    }

    /// Direct keeper stop bypassing the 24-permit regular call semaphore.
    /// Returns `true` when the keeper confirmed zero remaining failures (or is
    /// gone / legacy pre-R2 returning `-32601`).
    pub(super) async fn stop_user_mcp_for_keeper(
        &self,
        directory: &Path,
        contract: &LaunchContract,
        keep_allowlist: Option<Vec<String>>,
        config_revision: u64,
    ) -> bool {
        let params = match keep_allowlist {
            Some(allowlist) => serde_json::json!({
                "keepAllowlist": allowlist,
                "managerId": self.manager_id,
                "configRevision": config_revision,
            }),
            None => serde_json::json!({
                "managerId": self.manager_id,
                "configRevision": config_revision,
            }),
        };
        let command = keeper::Command::Invoke {
            invocation: keeper::Invocation {
                operation_id: stop_operation_id(),
                method: crate::execution_host::user_mcp::USER_MCP_STOP_METHOD.to_owned(),
                params,
            },
            wait_ms: 5_000,
        };
        match tokio::time::timeout(
            Duration::from_secs(6),
            exchange(directory, contract, command),
        )
        .await
        {
            Ok(Ok(keeper::Response::Operation {
                outcome: keeper::Outcome::Completed { reply },
            })) => {
                if let Some(failed) = reply
                    .pointer("/result/failed")
                    .and_then(serde_json::Value::as_u64)
                {
                    failed == 0
                } else {
                    // Legacy pre-R2 keeper forwards unknown method to codex exec-server (-32601)
                    // or managed child returns user_mcp_unsupported; neither can host user MCP.
                    reply
                        .pointer("/error/code")
                        .and_then(serde_json::Value::as_i64)
                        == Some(-32601)
                        || reply
                            .pointer("/error/data/code")
                            .and_then(serde_json::Value::as_str)
                            == Some("user_mcp_unsupported")
                }
            }
            Ok(Ok(keeper::Response::Refused {
                reason: keeper::Refusal::EnvironmentLost,
            })) => true,
            Ok(Err(error)) if liveness::missing_endpoint(&error) => true,
            _ => false,
        }
    }
}
