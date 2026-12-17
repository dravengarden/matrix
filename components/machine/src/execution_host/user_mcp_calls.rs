//! The keeper's methods for the user's own MCP servers.
use super::*;

impl Host {
    pub(super) fn handle_list_user_mcp(&self, invocation: &wire::Invocation) -> Value {
        if self.read_only || self.neutral_user_mcp_cwd.is_none() {
            return user_mcp::error_reply(
                "user_mcp_unsupported",
                "user MCP servers are not supported in read-only environments",
            );
        }
        let (gate, _) = match user_mcp::extract_manager_gate(&invocation.params) {
            Ok(parsed) => parsed,
            Err(reply) => return reply,
        };
        let catalog = user_mcp::resolve_catalog(
            &self.environment,
            &self.state_dir,
            &self.source_path,
            &self.cwd,
            &gate.allowlist,
            &self.user_mcp_key,
        );
        let servers: Vec<Value> = catalog
            .servers
            .into_iter()
            .map(|server| {
                json!({
                    "name": server.name,
                    "scope": server.scope,
                    "fingerprint": server.fingerprint,
                })
            })
            .collect();
        let omitted: Vec<Value> = catalog
            .omitted
            .into_iter()
            .map(|entry| {
                json!({
                    "name": entry.name,
                    "reason": entry.reason,
                })
            })
            .collect();
        json!({"result": {"servers": servers, "omitted": omitted}})
    }

    pub(super) async fn handle_start_user_mcp(
        &self,
        invocation: &wire::Invocation,
        wait_ms: u64,
    ) -> Result<Response, Refusal> {
        let (gate, clean_invocation) = match self.prepare_start_user_mcp(invocation) {
            Ok(parsed) => parsed,
            Err(reply) => {
                return Ok(Response::Operation {
                    outcome: Outcome::Completed { reply },
                });
            }
        };
        if let Some(receiver) = self.observe_existing_user_mcp(&clean_invocation)? {
            return Ok(Response::Operation {
                outcome: wait_outcome(receiver, wait_ms).await,
            });
        }
        let Some(configured_cwd) = &self.neutral_user_mcp_cwd else {
            return Ok(Response::Operation {
                outcome: Outcome::Completed {
                    reply: user_mcp::error_reply(
                        "user_mcp_unsupported",
                        "user MCP neutral working directory unavailable",
                    ),
                },
            });
        };
        let neutral_cwd = if self.view.is_none() && configured_cwd.exists() {
            configured_cwd.clone()
        } else {
            match neutral_cwd(self.view.as_ref(), &self.scope.incarnation) {
                Ok(recreated) => recreated,
                Err(error) => {
                    tracing::warn!(
                        reason = "neutral_cwd_unavailable",
                        cause = %format!("{error:#}"),
                        "user MCP neutral cwd recreation failed"
                    );
                    return Ok(Response::Operation {
                        outcome: Outcome::Completed {
                            reply: user_mcp::error_reply(
                                "user_mcp_unsupported",
                                "user MCP neutral working directory unavailable",
                            ),
                        },
                    });
                }
            }
        };
        let (name, process_id, fingerprint) =
            match parse_start_user_mcp_args(&clean_invocation.params) {
                Ok(args) => args,
                Err(reply) => {
                    return Ok(Response::Operation {
                        outcome: Outcome::Completed { reply },
                    });
                }
            };
        let epoch = match self.snapshot_user_mcp_epoch(&process_id) {
            Ok(epoch) => epoch,
            Err(reply) => {
                return Ok(Response::Operation {
                    outcome: Outcome::Completed { reply },
                });
            }
        };
        let native_params = match self.resolve_user_mcp_start(
            &gate.allowlist,
            &name,
            &process_id,
            &fingerprint,
            &neutral_cwd,
        ) {
            Ok(params) => params,
            Err(reply) => {
                return Ok(Response::Operation {
                    outcome: Outcome::Completed { reply },
                });
            }
        };
        let receiver = match self.admit_user_mcp_start(
            &clean_invocation,
            epoch,
            gate.manager_id.as_deref(),
            gate.config_revision,
            name,
            process_id,
            native_params,
        )? {
            Ok(receiver) => receiver,
            Err(reply) => {
                return Ok(Response::Operation {
                    outcome: Outcome::Completed { reply },
                });
            }
        };
        Ok(Response::Operation {
            outcome: wait_outcome(receiver, wait_ms).await,
        })
    }

    fn prepare_start_user_mcp(
        &self,
        invocation: &wire::Invocation,
    ) -> Result<(user_mcp::ManagerGate, wire::Invocation), Value> {
        if self.read_only {
            return Err(user_mcp::error_reply(
                "user_mcp_unsupported",
                "user MCP servers are not supported in read-only environments",
            ));
        }
        let (gate, clean_params) = user_mcp::extract_manager_gate(&invocation.params)?;
        Ok((
            gate,
            wire::Invocation {
                operation_id: invocation.operation_id.clone(),
                method: invocation.method.clone(),
                params: clean_params,
            },
        ))
    }

    fn observe_existing_user_mcp(
        &self,
        clean_invocation: &wire::Invocation,
    ) -> Result<Option<watch::Receiver<Outcome>>, Refusal> {
        let mut ledger = self.ledger.lock();
        if ledger.observe(&clean_invocation.operation_id).is_some() {
            match ledger.admit(clean_invocation)? {
                Admission::Existing(receiver) | Admission::New { receiver, .. } => {
                    Ok(Some(receiver))
                }
            }
        } else if ledger.lost {
            Err(Refusal::EnvironmentLost)
        } else {
            Ok(None)
        }
    }

    fn snapshot_user_mcp_epoch(&self, process_id: &str) -> Result<u64, Value> {
        let um = self.user_mcp.lock();
        if um.is_tombstoned(process_id) {
            return Err(user_mcp::error_reply(
                "user_mcp_stopped",
                "user MCP process was stopped",
            ));
        }
        Ok(um.stop_epoch)
    }

    fn resolve_user_mcp_start(
        &self,
        allowlist: &[String],
        name: &str,
        process_id: &str,
        fingerprint: &str,
        neutral_cwd: &Path,
    ) -> Result<Value, Value> {
        let catalog = user_mcp::resolve_catalog(
            &self.environment,
            &self.state_dir,
            &self.source_path,
            &self.cwd,
            allowlist,
            &self.user_mcp_key,
        );
        let Some(server) = catalog.servers.iter().find(|entry| entry.name == name) else {
            let code = catalog
                .omitted
                .iter()
                .find(|entry| entry.name == name)
                .map_or("user_mcp_config_drift", |entry| match entry.reason {
                    "not_allowed" => "user_mcp_not_allowed",
                    "unresolved_variable" => "unresolved_variable",
                    "unsupported_transport" => "unsupported_transport",
                    _ => "user_mcp_invalid",
                });
            return Err(user_mcp::error_reply(code, "user MCP server unavailable"));
        };
        if server.fingerprint != fingerprint {
            return Err(user_mcp::error_reply(
                "user_mcp_config_drift",
                "user MCP server configuration changed since discovery",
            ));
        }
        user_mcp::build_native_start_params(process_id, server, neutral_cwd).map_err(|cause| {
            tracing::warn!(
                reason = "user_mcp_invalid",
                cause,
                "user MCP launch refused"
            );
            user_mcp::error_reply("user_mcp_invalid", "invalid user MCP launch parameters")
        })
    }

    /// Single atomic critical section (strict lock order: `user_mcp` -> `ledger`).
    /// Idempotency (`ledger.observe`) is checked FIRST so a concurrent duplicate
    /// invocation never hits `active_processes.contains_key` and returns a
    /// misleading deterministic error while the process is actually starting.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn admit_user_mcp_start(
        &self,
        clean_invocation: &wire::Invocation,
        epoch: u64,
        gate_manager_id: Option<&str>,
        gate_config_revision: Option<u64>,
        name: String,
        process_id: String,
        native_params: Value,
    ) -> Result<Result<watch::Receiver<Outcome>, Value>, Refusal> {
        let mut um = self.user_mcp.lock();
        let mut ledger = self.ledger.lock();
        if ledger.observe(&clean_invocation.operation_id).is_some() || ledger.lost {
            return match ledger.admit(clean_invocation)? {
                Admission::Existing(receiver) | Admission::New { receiver, .. } => Ok(Ok(receiver)),
            };
        }
        if um.stop_epoch != epoch
            || um.is_tombstoned(&process_id)
            || um.is_fenced_by_revision(gate_manager_id, gate_config_revision)
        {
            return Ok(Err(user_mcp::error_reply(
                "user_mcp_stopped",
                "user MCP start fenced by concurrent stop",
            )));
        }
        if let Some(latest) = &um.latest_allowlist
            && !latest.iter().any(|allowed| allowed == &name)
        {
            return Ok(Err(user_mcp::error_reply(
                "user_mcp_not_allowed",
                "user MCP server excluded by updated allowlist",
            )));
        }
        if um.active_processes.len() >= user_mcp::MAX_ACTIVE_USER_SERVERS
            || um.active_processes.contains_key(&process_id)
        {
            return Ok(Err(user_mcp::error_reply(
                "user_mcp_capacity",
                "user MCP server capacity reached",
            )));
        }
        let Ok(permit) = self.writer.try_reserve() else {
            return Err(Refusal::Capacity);
        };
        let admission = ledger.admit(clean_invocation)?;
        let receiver = match admission {
            Admission::Existing(receiver) => receiver,
            Admission::New { id, receiver } => {
                let native_params = self
                    .start_in_tree(&process_id, id, &native_params)
                    .unwrap_or(native_params);
                um.register_pending(process_id, name, id);
                permit.send(json!({
                    "id": id,
                    "method": "process/start",
                    "params": native_params,
                }));
                receiver
            }
        };
        Ok(Ok(receiver))
    }

    pub(super) async fn handle_stop_user_mcp(
        &self,
        invocation: &wire::Invocation,
    ) -> Result<Response, Refusal> {
        if self.read_only {
            return Ok(Response::Operation {
                outcome: Outcome::Completed {
                    reply: user_mcp::error_reply(
                        "user_mcp_unsupported",
                        "user MCP servers are not supported in read-only environments",
                    ),
                },
            });
        }
        let args = match parse_stop_user_mcp_args(&invocation.params) {
            Ok(parsed) => parsed,
            Err(reply) => {
                return Ok(Response::Operation {
                    outcome: Outcome::Completed { reply },
                });
            }
        };
        let targets = self.select_user_mcp_stop_targets(args);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut stopped = 0_u32;
        let mut failed = 0_u32;
        for target in targets {
            if self
                .stop_one_user_mcp_target(&target.pid, target.pending_start, target.ended, deadline)
                .await
            {
                stopped += 1;
            } else {
                failed += 1;
            }
        }
        Ok(Response::Operation {
            outcome: Outcome::Completed {
                reply: json!({"result": {"stopped": stopped, "failed": failed}}),
            },
        })
    }

    fn select_user_mcp_stop_targets(&self, args: StopUserMcpArgs) -> Vec<StopUserMcpTarget> {
        let mut um = self.user_mcp.lock();
        if let Some(pid) = args.target_pid {
            um.record_tombstone(&pid);
            return um
                .active_processes
                .get(&pid)
                .map(|entry| {
                    vec![StopUserMcpTarget {
                        pid,
                        pending_start: pending_rx(&entry.start_state),
                        ended: entry.ended.subscribe(),
                    }]
                })
                .unwrap_or_default();
        }
        um.stop_epoch = um.stop_epoch.saturating_add(1);
        if let (Some(manager_id), Some(rev)) = (args.manager_id.as_deref(), args.config_revision) {
            um.record_stop_revision(manager_id, rev);
        }
        um.latest_allowlist = args.keep_allowlist.clone();
        let selected: Vec<StopUserMcpTarget> = um
            .active_processes
            .iter()
            .filter(|(_, entry)| {
                args.keep_allowlist.as_ref().is_none_or(|allowlist| {
                    !allowlist
                        .iter()
                        .any(|allowed| allowed == &entry.server_name)
                })
            })
            .map(|(pid, entry)| StopUserMcpTarget {
                pid: pid.clone(),
                pending_start: pending_rx(&entry.start_state),
                ended: entry.ended.subscribe(),
            })
            .collect();
        for target in &selected {
            um.record_tombstone(&target.pid);
        }
        selected
    }

    /// Rule E1 confirmation: wait for a `Pending` start reply before terminating;
    /// accept `unknown process id` ONLY after a confirmed start; confirm real
    /// process exit (`running == false` or `process/exited`/`process/closed`)
    /// before removing the entry or reporting clean.
    async fn stop_one_user_mcp_target(
        &self,
        pid: &str,
        maybe_pending: Option<watch::Receiver<Option<bool>>>,
        mut ended_rx: watch::Receiver<bool>,
        deadline: tokio::time::Instant,
    ) -> bool {
        if let Some(mut rx) = maybe_pending {
            let outcome = tokio::time::timeout_at(deadline, async {
                loop {
                    if let Some(started) = *rx.borrow_and_update() {
                        return Some(started);
                    }
                    if rx.changed().await.is_err() {
                        return *rx.borrow_and_update();
                    }
                }
            })
            .await;
            match outcome {
                Ok(Some(false)) => {
                    self.user_mcp.lock().remove_confirmed_or_failed(pid);
                    return true;
                }
                Ok(Some(true)) => {}
                _ => return false,
            }
        }
        if *ended_rx.borrow_and_update() {
            self.user_mcp.lock().remove_confirmed_or_failed(pid);
            return true;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        let op_id = self.user_mcp.lock().next_stop_operation_id();
        let term_invocation = wire::Invocation {
            operation_id: op_id,
            method: "process/terminate".into(),
            params: json!({"processId": pid}),
        };
        let Ok(Admission::Existing(receiver) | Admission::New { receiver, .. }) =
            self.admit(&term_invocation, &term_invocation.params)
        else {
            return false;
        };
        let wait_ms = u64::try_from(remaining.as_millis())
            .unwrap_or(5_000)
            .min(wire::MAX_WAIT_MS);
        let Outcome::Completed { reply } = wait_outcome(receiver, wait_ms).await else {
            return false;
        };
        let unknown_msg = format!("unknown process id {pid}");
        let immediately_gone = reply.pointer("/result/running") == Some(&Value::Bool(false))
            || reply.pointer("/error/message").and_then(Value::as_str)
                == Some(unknown_msg.as_str());
        if immediately_gone {
            self.user_mcp.lock().remove_confirmed_or_failed(pid);
            return true;
        }
        if reply.get("result").is_none() {
            return false;
        }
        // `process/terminate` returned `result` (e.g. `{"running": true}`):
        // wait within the remaining budget for `process/exited` / `process/closed`
        // (via `on_process_ended`) before marking clean.
        let exited = tokio::time::timeout_at(deadline, async {
            loop {
                if *ended_rx.borrow_and_update() {
                    return true;
                }
                if ended_rx.changed().await.is_err() {
                    return *ended_rx.borrow_and_update();
                }
            }
        })
        .await
        .unwrap_or(false);
        if exited {
            self.user_mcp.lock().remove_confirmed_or_failed(pid);
        }
        exited
    }
}

/// Start exactly one target executor. The Machine must supply an owned pinned
/// component; using another Plugin's installed private CLI is not a launch path.
fn pending_rx(state: &user_mcp::StartState) -> Option<watch::Receiver<Option<bool>>> {
    match state {
        user_mcp::StartState::Pending(tx) => Some(tx.subscribe()),
        user_mcp::StartState::Confirmed => None,
    }
}

fn parse_start_user_mcp_args(params: &Value) -> Result<(String, String, String), Value> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| user_mcp::valid_server_name(name))
        .map(str::to_owned)
        .ok_or_else(|| user_mcp::error_reply("user_mcp_invalid", "invalid user MCP server name"))?;
    let process_id = params
        .get("processId")
        .and_then(Value::as_str)
        .filter(|id| user_mcp::valid_user_mcp_process_id(id))
        .map(str::to_owned)
        .ok_or_else(|| user_mcp::error_reply("user_mcp_invalid", "invalid user MCP processId"))?;
    let fingerprint = params
        .get("fingerprint")
        .and_then(Value::as_str)
        .filter(|fp| fp.len() == 64 && fp.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .map(str::to_owned)
        .ok_or_else(|| user_mcp::error_reply("user_mcp_invalid", "invalid user MCP fingerprint"))?;
    Ok((name, process_id, fingerprint))
}

struct StopUserMcpArgs {
    target_pid: Option<String>,
    keep_allowlist: Option<Vec<String>>,
    manager_id: Option<String>,
    config_revision: Option<u64>,
}

struct StopUserMcpTarget {
    pid: String,
    pending_start: Option<watch::Receiver<Option<bool>>>,
    ended: watch::Receiver<bool>,
}

fn parse_stop_user_mcp_args(params: &Value) -> Result<StopUserMcpArgs, Value> {
    let target_pid = match params.get("processId") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if user_mcp::valid_user_mcp_process_id(id) => Some(id.clone()),
        _ => {
            return Err(user_mcp::error_reply(
                "user_mcp_invalid",
                "invalid processId in stopUserMcp",
            ));
        }
    };
    let keep_allowlist = match params.get("keepAllowlist") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) if items.len() <= 32 => {
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                let Some(name) = item
                    .as_str()
                    .filter(|s| crate::config::valid_mcp_server_name(s))
                else {
                    return Err(user_mcp::error_reply(
                        "user_mcp_invalid",
                        "invalid server name in keepAllowlist",
                    ));
                };
                list.push(name.to_owned());
            }
            Some(list)
        }
        _ => {
            return Err(user_mcp::error_reply(
                "user_mcp_invalid",
                "invalid keepAllowlist in stopUserMcp",
            ));
        }
    };
    let manager_id = match params.get("managerId") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if wire::valid_operation_id(id) => Some(id.clone()),
        _ => {
            return Err(user_mcp::error_reply(
                "user_mcp_invalid",
                "invalid managerId in stopUserMcp",
            ));
        }
    };
    let config_revision = match params.get("configRevision") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64() {
            Some(rev) => Some(rev),
            None => {
                return Err(user_mcp::error_reply(
                    "user_mcp_invalid",
                    "invalid configRevision in stopUserMcp",
                ));
            }
        },
    };
    Ok(StopUserMcpArgs {
        target_pid,
        keep_allowlist,
        manager_id,
        config_revision,
    })
}
