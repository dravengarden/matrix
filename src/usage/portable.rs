//! Named portable account usage: which released signed collector serves an
//! account scope, where it can run, and the Machine dispatch. The Controller
//! never runs it (no bootstrap fallback) and never sees a credential.

use super::{PluginUsageSpec, UsageService};
use crate::machine_control::{MachineControl, Reply, ReplyKind, RequestBinding};
use crate::machine_protocol::portable_usage::{
    PortableRenewalRequest, PortableSidecar, PortableTranslationRequest, PortableUsageRequest,
    RENEWAL_OUTCOMES, portable_usage_error_code, project_translation_reply,
};
use crate::machine_protocol::{
    MachineCommand, PluginHostOperation, PluginInstallationState, PluginInventory,
};
use serde_json::Value;

/// A little above the Machine's admission wait plus its collector timeout.
const REPLY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);

/// The signed collector serving one portable account scope.
pub struct PortableUsageHost {
    /// Presentation binding: usage account, product and parser.
    pub binding: PluginUsageSpec,
    /// Scope member whose host owns the collector.
    pub plugin_id: String,
    /// Connected Machines holding an exact released active generation of it,
    /// and whether that release's collector declares it never redeems a
    /// refresh token on request.
    pub candidates: Vec<(String, PluginInventory, bool)>,
}

fn portable_collector(host: &crate::plugin_runtime::ActivatedHostPlugin) -> bool {
    host.usage.as_ref().is_some_and(|usage| {
        !usage.collector_argv.is_empty()
            || (host.id == "antigravity"
                && host.refresh_free_collector
                && usage.collector.is_named_native())
    })
}

impl UsageService {
    /// Whether exactly this installed release's collector declares that its
    /// banked reset never redeems a refresh token.
    #[must_use]
    pub fn refresh_free_reset(&self, plugin: &PluginInventory) -> bool {
        let catalog = match &self.bindings {
            super::UsageBindingSource::Catalog(catalog) => catalog,
            #[cfg(any(test, feature = "test-support"))]
            super::UsageBindingSource::Static(_) => return false,
        };
        catalog.runtime().is_some_and(|runtime| {
            runtime
                .exact_host(
                    &plugin.plugin_id,
                    &plugin.plugin_version,
                    &plugin.generation_digest,
                )
                .is_some_and(|host| host.refresh_free_reset)
        })
    }

    /// Whether exactly this installed release's collector declares an idle
    /// renewal (`PortableRenewalRequest`).
    #[must_use]
    pub fn idle_renewal(&self, plugin: &PluginInventory) -> bool {
        let catalog = match &self.bindings {
            super::UsageBindingSource::Catalog(catalog) => catalog,
            #[cfg(any(test, feature = "test-support"))]
            super::UsageBindingSource::Static(_) => return false,
        };
        catalog.runtime().is_some_and(|runtime| {
            runtime
                .exact_host(
                    &plugin.plugin_id,
                    &plugin.plugin_version,
                    &plugin.generation_digest,
                )
                .is_some_and(|host| host.idle_renewal)
        })
    }

    /// Whether exactly this installed release's collector declares a
    /// refresh-free document translation turn (`PortableTranslationRequest`).
    #[must_use]
    pub fn refresh_free_translation(&self, plugin: &PluginInventory) -> bool {
        let catalog = match &self.bindings {
            super::UsageBindingSource::Catalog(catalog) => catalog,
            #[cfg(any(test, feature = "test-support"))]
            super::UsageBindingSource::Static(_) => return false,
        };
        catalog.runtime().is_some_and(|runtime| {
            runtime
                .exact_host(
                    &plugin.plugin_id,
                    &plugin.plugin_version,
                    &plugin.generation_digest,
                )
                .is_some_and(|host| host.refresh_free_collector && host.refresh_free_translation)
        })
    }

    /// The first scope member (in `members` order) whose released host
    /// declares a usage collector. Source-bundled bootstrap hosts never
    /// qualify: they would run on the Controller.
    #[must_use]
    pub fn portable_usage_host(&self, members: &[String]) -> Option<PortableUsageHost> {
        let catalog = match &self.bindings {
            super::UsageBindingSource::Catalog(catalog) => catalog,
            #[cfg(any(test, feature = "test-support"))]
            super::UsageBindingSource::Static(_) => return None,
        };
        let runtime = catalog.runtime()?;
        let installed = self.machine_control.connected_plugin_inventory();
        members.iter().find_map(|member| {
            let presentation = runtime
                .default_host(member)
                .filter(|host| portable_collector(host))
                .and_then(|host| host.usage.clone())?;
            let hosts: Vec<_> = runtime
                .exact_usage_hosts(&presentation.account)
                .into_iter()
                .filter(|host| &host.id == member && portable_collector(host))
                .collect();
            let candidates = installed
                .iter()
                .filter(|installed| installed.plugin.state == PluginInstallationState::Active)
                .filter_map(|installed| {
                    let host = hosts.iter().find(|host| {
                        host.id == installed.plugin.plugin_id
                            && host.plugin_version.as_deref()
                                == Some(installed.plugin.plugin_version.as_str())
                            && host.artifact_digest.as_deref()
                                == Some(installed.plugin.generation_digest.as_str())
                    })?;
                    Some((
                        installed.machine_id.clone(),
                        installed.plugin.clone(),
                        host.refresh_free_collector,
                    ))
                })
                .collect();
            Some(PortableUsageHost {
                binding: presentation,
                plugin_id: member.clone(),
                candidates,
            })
        })
    }

    /// The sidecar Plugin generations the exact `collector` release starts on
    /// `machine_id`: for each sidecar adapter slot its signed usage binding
    /// declares, the scope member installed there whose exact release fills
    /// that slot. `None` when a declared slot has no such member. Nothing is
    /// taken from the catalog's presentation default.
    #[must_use]
    pub fn exact_sidecars(
        &self,
        machine_id: &str,
        collector: &PluginInventory,
        members: &[String],
    ) -> Option<Vec<PortableSidecar>> {
        let catalog = match &self.bindings {
            super::UsageBindingSource::Catalog(catalog) => catalog,
            #[cfg(any(test, feature = "test-support"))]
            super::UsageBindingSource::Static(_) => return None,
        };
        let runtime = catalog.runtime()?;
        let usage = runtime
            .exact_host(
                &collector.plugin_id,
                &collector.plugin_version,
                &collector.generation_digest,
            )?
            .usage
            .clone()?;
        let installed = self.machine_control.connected_plugin_inventory();
        let mut sidecars = Vec::new();
        for slot in usage
            .collector_sidecars
            .iter()
            .map(|sidecar| sidecar.adapter_slot.as_str())
            .collect::<std::collections::BTreeSet<_>>()
        {
            let found = installed.iter().find_map(|candidate| {
                let plugin = &candidate.plugin;
                (candidate.machine_id == machine_id
                    && plugin.state == PluginInstallationState::Active
                    && members.contains(&plugin.plugin_id))
                .then(|| {
                    runtime.exact_host(
                        &plugin.plugin_id,
                        &plugin.plugin_version,
                        &plugin.generation_digest,
                    )
                })
                .flatten()
                .filter(|host| host.adapter_slot.as_deref() == Some(slot))
                .map(|_| PortableSidecar {
                    plugin_id: plugin.plugin_id.clone(),
                    generation_digest: plugin.generation_digest.clone(),
                })
            })?;
            sidecars.push(found);
        }
        Some(sidecars)
    }

    /// The usage binding of exactly this installed release: what its signed
    /// collector supports (resets, claim policy), never the presentation
    /// default of a newer or older release.
    #[must_use]
    pub fn exact_usage_binding(&self, plugin: &PluginInventory) -> Option<PluginUsageSpec> {
        let catalog = match &self.bindings {
            super::UsageBindingSource::Catalog(catalog) => catalog,
            #[cfg(any(test, feature = "test-support"))]
            super::UsageBindingSource::Static(_) => return None,
        };
        catalog
            .runtime()?
            .exact_host(
                &plugin.plugin_id,
                &plugin.plugin_version,
                &plugin.generation_digest,
            )?
            .usage
            .clone()
    }
}

/// Run the account's collector on `machine_id` in the account's replica
/// scope at `auth_generation`. Errors are closed reason codes.
pub async fn collect(
    machine_control: &MachineControl,
    machine_id: &str,
    plugin: &PluginInventory,
    request: PortableUsageRequest,
) -> Result<Value, &'static str> {
    begin_collect(machine_control, machine_id, plugin, request)?.await
}

/// Enqueue a collection (synchronously, so a caller can hold an admission
/// lock across exactly the enqueue); the future awaits its reply.
pub fn begin_collect<'a>(
    machine_control: &'a MachineControl,
    machine_id: &str,
    plugin: &PluginInventory,
    request: PortableUsageRequest,
) -> Result<impl Future<Output = Result<Value, &'static str>> + 'a, &'static str> {
    machine_control.check_account_admission(machine_id, &request.plugin_id, &request.account_id)?;
    let binding = machine_control
        .bind_plugin_host(machine_id, plugin, PluginHostOperation::CollectUsage)
        .map_err(|_| "portable_usage_machine_unavailable")?;
    let request_id = format!("portable-usage-{}", uuid::Uuid::new_v4());
    let (reply, pending) = machine_control
        .begin_request(
            machine_id,
            &request_id,
            MachineCommand::CollectPortableUsage {
                request_id: request_id.clone(),
                request: Box::new(request),
            },
            ReplyKind::PluginHost,
            Some(RequestBinding::Plugin(&binding)),
        )
        .map_err(|error| dispatch_error(&error))?;
    Ok(async move {
        let _pending = pending;
        match tokio::time::timeout(REPLY_TIMEOUT, reply).await {
            Ok(Ok(Reply::PluginHost {
                accepted: true,
                payload: Some(value),
                ..
            })) if !value.is_null() => Ok(value),
            Ok(Ok(Reply::PluginHost {
                detail: Some(code), ..
            })) => Err(portable_usage_error_code(&code)),
            Ok(Err(_)) => Err("portable_usage_machine_unavailable"),
            Err(_) => Err("portable_usage_temporarily_unavailable"),
            Ok(Ok(_)) => Err("portable_usage_collector_failed"),
        }
    })
}

/// A renewal that did not report an outcome: whether it may have started
/// (a lost or late reply may follow a started renewal), and its closed code.
pub type RenewalFailure = (bool, &'static str);

/// Enqueue an idle renewal (synchronously, like [`begin_collect`]); the
/// future awaits its closed outcome (`renewed` or `unchanged`). A refusal is
/// unsent only with the Machine's explicit `started: false`.
/// A renewal's closed outcome, and the closed code of a billing read that
/// failed after the CLI rotated the credential (only a throttle is kept).
pub type RenewalOutcome = (&'static str, Option<&'static str>);

pub fn begin_renewal<'a>(
    machine_control: &'a MachineControl,
    machine_id: &str,
    plugin: &PluginInventory,
    request: PortableRenewalRequest,
) -> Result<impl Future<Output = Result<RenewalOutcome, RenewalFailure>> + 'a, &'static str> {
    machine_control.check_account_admission(machine_id, &request.plugin_id, &request.account_id)?;
    let binding = machine_control
        .bind_plugin_host(machine_id, plugin, PluginHostOperation::RenewCredential)
        .map_err(|_| "portable_usage_machine_unavailable")?;
    let request_id = format!("portable-renewal-{}", uuid::Uuid::new_v4());
    let (reply, pending) = machine_control
        .begin_request(
            machine_id,
            &request_id,
            MachineCommand::RenewPortableCredential {
                request_id: request_id.clone(),
                request: Box::new(request),
            },
            ReplyKind::PluginHost,
            Some(RequestBinding::Plugin(&binding)),
        )
        .map_err(|error| dispatch_error(&error))?;
    Ok(async move {
        let _pending = pending;
        match tokio::time::timeout(REPLY_TIMEOUT, reply).await {
            Ok(Ok(Reply::PluginHost {
                accepted: true,
                payload: Some(value),
                ..
            })) => RENEWAL_OUTCOMES
                .into_iter()
                .find(|outcome| value["outcome"].as_str() == Some(outcome))
                .map(|outcome| {
                    let throttled = value["billing"] == "portable_usage_throttled";
                    (outcome, throttled.then_some("portable_usage_throttled"))
                })
                .ok_or((true, "portable_usage_collector_failed")),
            Ok(Ok(Reply::PluginHost {
                accepted: false,
                started,
                detail: Some(code),
                ..
            })) => Err((started, portable_usage_error_code(&code))),
            Ok(Err(_)) => Err((true, "portable_usage_machine_unavailable")),
            Err(_) => Err((true, "portable_usage_temporarily_unavailable")),
            Ok(Ok(_)) => Err((true, "portable_usage_collector_failed")),
        }
    })
}

/// The Controller's wait for a translation reply: a little above the
/// Machine's admission wait plus its 90 s translation command timeout.
pub const TRANSLATION_REPLY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// A translation that did not return a bounded reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranslationFailure {
    /// Whether the turn may have run. False only when nothing was sent or the
    /// Machine itself answered `started: false`: a lost, late or unreadable
    /// reply may follow a started turn.
    pub started: bool,
    /// The closed code.
    pub code: &'static str,
}

impl TranslationFailure {
    /// A refusal before the command left the Controller.
    #[must_use]
    pub const fn unsent(code: &'static str) -> Self {
        Self {
            started: false,
            code,
        }
    }

    const fn may_have_run(code: &'static str) -> Self {
        Self {
            started: true,
            code,
        }
    }
}

/// Enqueue one document translation batch (synchronously, like
/// [`begin_collect`], so a caller can hold the account lock across exactly the
/// enqueue); the future awaits the bounded reply
/// `{"translations": {id: markdown}, "tokens_used": n}`, which is untrusted
/// input to the Controller's deterministic validator.
pub fn begin_translate<'a>(
    machine_control: &'a MachineControl,
    machine_id: &str,
    plugin: &PluginInventory,
    request: PortableTranslationRequest,
) -> Result<impl Future<Output = Result<Value, TranslationFailure>> + 'a, &'static str> {
    machine_control.check_account_admission(machine_id, &request.plugin_id, &request.account_id)?;
    let binding = machine_control
        .bind_plugin_host(machine_id, plugin, PluginHostOperation::TranslateBlocks)
        .map_err(|error| {
            tracing::debug!(%machine_id, detail = %error.detail, "translation host binding unavailable");
            "portable_usage_machine_unavailable"
        })?;
    let request_id = format!("portable-translation-{}", uuid::Uuid::new_v4());
    let bounds = request.clone();
    let (reply, pending) = machine_control
        .begin_request(
            machine_id,
            &request_id,
            MachineCommand::TranslatePortableBlocks {
                request_id: request_id.clone(),
                request: Box::new(request),
            },
            ReplyKind::PluginHost,
            Some(RequestBinding::Plugin(&binding)),
        )
        .map_err(|error| dispatch_error(&error))?;
    Ok(async move {
        let _pending = pending;
        match tokio::time::timeout(TRANSLATION_REPLY_TIMEOUT, reply).await {
            Ok(Ok(Reply::PluginHost {
                accepted: true,
                payload: Some(value),
                ..
            })) => project_translation_reply(&bounds, &value).ok_or(
                TranslationFailure::may_have_run("portable_translation_failed"),
            ),
            Ok(Ok(Reply::PluginHost {
                accepted: false,
                started,
                detail: Some(code),
                ..
            })) => Err(TranslationFailure {
                started,
                code: portable_usage_error_code(&code),
            }),
            Ok(Err(_)) => Err(TranslationFailure::may_have_run(
                "portable_usage_machine_unavailable",
            )),
            Err(_) => Err(TranslationFailure::may_have_run(
                "portable_usage_temporarily_unavailable",
            )),
            Ok(Ok(_)) => Err(TranslationFailure::may_have_run(
                "portable_translation_failed",
            )),
        }
    })
}

/// Closed codes for refusals before the command left the Controller.
#[must_use]
pub fn dispatch_error(error: &str) -> &'static str {
    if matches!(
        error,
        "broker_capability_missing" | "account_busy" | "containment_unavailable"
    ) {
        return crate::machine_protocol::portable_usage::portable_usage_error_code(error);
    }
    match error {
        "Machine pending request budget exceeded" => "machine_usage_busy",
        "Machine is not connected" | "Machine disconnected" => "portable_usage_machine_unavailable",
        "Machine operation connection is no longer current" => "machine_connection_changed",
        _ if error.starts_with("Machine negotiated protocol") => "machine_usage_update_required",
        _ => "portable_usage_dispatch_failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_refusals_are_closed() {
        for (error, code) in [
            (
                "Machine negotiated protocol 48, but this command requires 50",
                "machine_usage_update_required",
            ),
            (
                "Machine is not connected",
                "portable_usage_machine_unavailable",
            ),
            (
                "Machine pending request budget exceeded",
                "machine_usage_busy",
            ),
            (
                "Plugin host installation changed before dispatch",
                "portable_usage_dispatch_failed",
            ),
        ] {
            assert_eq!(dispatch_error(error), code);
        }
    }

    fn plugin() -> PluginInventory {
        serde_json::from_value(serde_json::json!({
            "plugin_id": "codex", "plugin_version": "1.0.0",
            "generation_digest": "sha256:x", "contract_fingerprint": "c", "state": "active",
            "auth_generation": 1,
        }))
        .unwrap()
    }

    fn request() -> PortableUsageRequest {
        serde_json::from_value(serde_json::json!({
            "account_id": "11111111-1111-4111-8111-111111111111", "plugin_id": "codex",
            "plugin_version": "1.0.0", "generation_digest": "sha256:x",
            "auth_generation": 3, "payload": {"operation": "collect"},
        }))
        .unwrap()
    }

    fn connect(
        control: &MachineControl,
        protocol: u16,
    ) -> (
        crate::machine_control::ConnectionToken,
        tokio::sync::mpsc::UnboundedReceiver<MachineCommand>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let connection = control.install("ovh".into(), "epoch".into(), false, protocol, tx);
        control.record_remote(
            &connection,
            crate::machine_protocol::MachineEvent::PluginInventory {
                plugins: vec![plugin()],
                observed_at_ms: 1,
            },
        );
        (connection, rx)
    }

    #[tokio::test]
    async fn an_old_or_absent_machine_is_refused_before_the_command_leaves() {
        let control = MachineControl::default();
        assert_eq!(
            collect(&control, "ovh", &plugin(), request()).await,
            Err("portable_usage_machine_unavailable")
        );
        let (_connection, mut commands) = connect(
            &control,
            crate::machine_protocol::ACCOUNT_FENCE_PROTOCOL_VERSION,
        );
        assert_eq!(
            collect(&control, "ovh", &plugin(), request()).await,
            Err("machine_usage_update_required")
        );
        assert!(commands.try_recv().is_err());
    }

    #[tokio::test]
    async fn the_account_scoped_request_is_sent_and_only_closed_codes_return() {
        let control = std::sync::Arc::new(MachineControl::default());
        for (reply, expected) in [
            (
                (true, Some(serde_json::json!({"status": "available"})), None),
                Ok(serde_json::json!({"status": "available"})),
            ),
            (
                (false, None, Some("portable_usage_replica_pending")),
                Err("portable_usage_replica_pending"),
            ),
            (
                (false, None, Some("collector stderr with /home/x/auth.json")),
                Err("portable_usage_collector_failed"),
            ),
        ] {
            let (connection, mut commands) = connect(
                &control,
                crate::machine_protocol::PORTABLE_USAGE_PROTOCOL_VERSION,
            );
            let requester = std::sync::Arc::clone(&control);
            let pending =
                tokio::spawn(async move { collect(&requester, "ovh", &plugin(), request()).await });
            let Some(MachineCommand::CollectPortableUsage {
                request_id,
                request: sent,
            }) = commands.recv().await
            else {
                panic!("portable usage command expected");
            };
            assert_eq!(*sent, request());
            let (accepted, payload, detail) = reply;
            control.record_remote(
                &connection,
                crate::machine_protocol::MachineEvent::PluginHostResponse {
                    busy: None,
                    request_id,
                    accepted,
                    started: true,
                    payload,
                    detail: detail.map(str::to_owned),
                },
            );
            assert_eq!(pending.await.unwrap(), expected);
        }
        let command = MachineCommand::CollectPortableUsage {
            request_id: "r".into(),
            request: Box::new(request()),
        };
        assert_eq!(
            command.minimum_protocol(),
            crate::machine_protocol::PORTABLE_USAGE_PROTOCOL_VERSION
        );
    }

    fn translation() -> PortableTranslationRequest {
        serde_json::from_value(serde_json::json!({
            "account_id": "11111111-1111-4111-8111-111111111111", "plugin_id": "codex",
            "plugin_version": "1.0.0", "generation_digest": "sha256:x", "auth_generation": 3,
            "model": "gpt-6-luna", "effort": "low", "target_lang": "zh-CN",
            "prompt_version": "v1", "blocks": [{"id": "b0", "en_markdown": "Hello."}],
            "expires_at_ms": 4_102_444_800_000_i64,
        }))
        .unwrap()
    }

    /// Send one translation to a fake Machine and answer it with the event
    /// `reply` builds; `None` drops the connection instead.
    async fn translated(
        reply: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, TranslationFailure> {
        let control = MachineControl::default();
        let (connection, mut commands) = connect(
            &control,
            crate::machine_protocol::portable_usage::PORTABLE_TRANSLATION_PROTOCOL_VERSION,
        );
        let pending = begin_translate(&control, "ovh", &plugin(), translation()).unwrap();
        let Some(MachineCommand::TranslatePortableBlocks { request_id, .. }) =
            commands.recv().await
        else {
            panic!("translation command expected");
        };
        if let Some(mut event) = reply {
            event["event"] = "plugin_host_response".into();
            event["request_id"] = request_id.into();
            control.record_remote(&connection, serde_json::from_value(event).unwrap());
        } else {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            // A new connection retires the old one with its pending request.
            control.install("ovh".into(), "next".into(), false, 75, tx);
        }
        pending.await
    }

    #[tokio::test]
    async fn a_translation_failure_keeps_whether_the_turn_may_have_run() {
        for code in ["account_busy", "portable_usage_replica_pending"] {
            for started in [false, true] {
                let failure = translated(Some(serde_json::json!({
                    "accepted": false, "started": started, "detail": code,
                })))
                .await;
                assert_eq!(failure, Err(TranslationFailure { started, code }));
            }
        }
        // No `started`, no code, no readable reply or no reply at all: the
        // turn may have run.
        for (reply, code) in [
            (
                Some(serde_json::json!({"accepted": false, "detail": "account_busy"})),
                "account_busy",
            ),
            (
                Some(serde_json::json!({"accepted": false, "started": false})),
                "portable_translation_failed",
            ),
            (
                Some(serde_json::json!({"accepted": true, "started": true, "payload": {}})),
                "portable_translation_failed",
            ),
            (None, "portable_usage_machine_unavailable"),
        ] {
            assert_eq!(
                translated(reply).await,
                Err(TranslationFailure {
                    started: true,
                    code
                })
            );
        }
        let reply = translated(Some(serde_json::json!({
            "accepted": true, "started": true,
            "payload": {"translations": {"b0": "你好。"}, "tokens_used": 7},
        })))
        .await
        .unwrap();
        assert_eq!(reply["translations"]["b0"], "你好。");
    }

    #[tokio::test(start_paused = true)]
    async fn a_translation_that_is_not_answered_in_time_may_have_run() {
        let control = MachineControl::default();
        let (_connection, _commands) = connect(
            &control,
            crate::machine_protocol::portable_usage::PORTABLE_TRANSLATION_PROTOCOL_VERSION,
        );
        let pending = begin_translate(&control, "ovh", &plugin(), translation()).unwrap();
        assert_eq!(
            pending.await,
            Err(TranslationFailure {
                started: true,
                code: "portable_usage_temporarily_unavailable"
            })
        );
    }
}
