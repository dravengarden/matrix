//! Named account selection and bounded Machine exchange. No credential enters
//! this module. The signed Machine collector stages the exact replica privately.
use super::*;
use account_vault::{State, Vault};
use machine_wire::{MachineEvent, ProviderAccountId, translation::*};
use tokio::sync::oneshot;

#[derive(Clone)]
pub(crate) struct Settings {
    pub owner: String,
    pub account_id: ProviderAccountId,
    pub label: String,
    pub model_name: String,
    pub daily_token_budget: u64,
    pub vault: Arc<Vault>,
    pub link: Arc<dyn Link>,
}

pub(crate) struct Place {
    pub connection: Option<machine_link::Connection>,
    pub machine: String,
    pub enrolment: String,
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    pub protocol: u16,
    pub refresh_free: bool,
}

/// Only an admitted shared account can supply these ordered candidates.
/// A pinned Machine supplies exactly one. Check holds and connection again
/// synchronously at enqueue, before returning the matching reply channel.
pub(crate) trait Link: Send + Sync {
    fn places(&self, owner: &str, account: &ProviderAccountId) -> Result<Vec<Place>, &'static str>;
    fn enqueue(
        &self,
        place: &Place,
        id: &str,
        request: &PortableTranslationRequest,
    ) -> Result<oneshot::Receiver<MachineEvent>, &'static str>;
}

pub(super) enum Failure {
    NotStarted(&'static str, String),
    Unconfirmed(&'static str, String),
}
type Batch = (BTreeMap<String, String>, u64);
impl Settings {
    fn failure(&self, code: &str) -> (&'static str, String) {
        match code {
            "portable_usage_authentication_required" | "portable_credentials_required" => (
                "sign_in_required",
                format!(
                    "Codex account “{}” must sign in again before it can translate",
                    self.label
                ),
            ),
            "account_blocked"
            | "account_binding_changed"
            | "account_disabled"
            | "account_unavailable"
            | "portable_usage_account_required"
            | "unavailable" => (
                "account_unavailable",
                "The translation account is unavailable; choose a Codex account in Settings".into(),
            ),
            "portable_usage_machine_unavailable" | "machine_connection_changed" => (
                "machine_unavailable",
                "The translation Machine is offline".into(),
            ),
            "machine_usage_update_required"
            | "broker_capability_missing"
            | "portable_translation_unsupported"
            | "portable_usage_collector_unavailable"
            | "portable_usage_refresh_unsupported" => (
                "machine_update_required",
                "No Machine can translate yet; update the Machine and its Codex Plugin".into(),
            ),
            "runtime_not_allowed" => (
                "machine_not_allowed",
                "Host policy does not allow Codex on the translation Machine".into(),
            ),
            _ => ("upstream", failure_text(code).into()),
        }
    }

    pub(super) async fn translate(
        &self,
        r: &Reader,
        blocks: &[BlockInput],
    ) -> Result<Batch, Failure> {
        let fail = |code| {
            let (reason, message) = self.failure(code);
            Failure::NotStarted(reason, message)
        };
        let uncertain = |code| {
            let (reason, message) = self.failure(code);
            Failure::Unconfirmed(reason, message)
        };
        let account = self
            .vault
            .existing(&self.account_id)
            .ok_or_else(|| fail("account_unavailable"))?;
        let status = account
            .status("codex")
            .filter(|s| s.state == State::Ready)
            .ok_or_else(|| fail("portable_credentials_required"))?;
        let places = self
            .link
            .places(&self.owner, &self.account_id)
            .map_err(fail)?;
        let mut last = "portable_usage_machine_unavailable".to_owned();
        for place in places.iter().take(2) {
            if !place.refresh_free || place.protocol < PORTABLE_TRANSLATION_PROTOCOL_VERSION {
                return Err(fail("portable_translation_unsupported"));
            }
            let request = PortableTranslationRequest {
                account_id: self.account_id.clone(),
                plugin_id: place.plugin_id.clone(),
                plugin_version: place.plugin_version.clone(),
                generation_digest: place.generation_digest.clone(),
                auth_generation: status.generation,
                model: r.model_name.clone(),
                effort: effort(r).into(),
                target_lang: r.target_lang.clone(),
                prompt_version: "v1".into(),
                blocks: blocks
                    .iter()
                    .map(|b| PortableTranslationBlock {
                        id: b.id.clone(),
                        en_markdown: b.en_markdown.clone(),
                    })
                    .collect(),
                expires_at_ms: now() as i64 + 100_000,
            };
            if !request.valid() {
                return Err(fail("invalid_batch"));
            }
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| fail("unknown"))?;
            let id = format!("translation-{:032x}", u128::from_be_bytes(bytes));
            let sent = account
                .with_ready("codex", status.generation, || {
                    let seen = account.delivery("codex", &place.machine);
                    if !seen.is_some_and(|d| {
                        d.delivery.generation == status.generation
                            && d.delivery.enrolment == place.enrolment
                    }) {
                        return Err("portable_usage_replica_pending");
                    }
                    Ok(())
                })
                .map_err(|_| fail("account_binding_changed"))?;
            // Release the preliminary vault read before taking the connection.
            // The real link repeats it at the write inside the account gate.
            last = match sent.and_then(|()| self.link.enqueue(place, &id, &request)) {
                Err(code) => code.into(),
                Ok(rx) => {
                    let Ok(Ok(MachineEvent::PluginHostResponse {
                        request_id,
                        accepted,
                        started,
                        payload,
                        detail,
                        ..
                    })) = tokio::time::timeout(Duration::from_secs(120), rx).await
                    else {
                        return Err(uncertain("portable_usage_temporarily_unavailable"));
                    };
                    if request_id != id {
                        return Err(uncertain("unknown"));
                    }
                    if accepted {
                        if !account.status("codex").is_some_and(|s| {
                            s.state == State::Ready && s.generation == status.generation
                        }) {
                            return Err(uncertain("account_binding_changed"));
                        }
                        let reply = payload
                            .and_then(|p| project_translation_reply(&request, &p))
                            .ok_or_else(|| uncertain("unknown"))?;
                        let texts: BTreeMap<String, String> =
                            serde_json::from_value(reply["translations"].clone())
                                .map_err(|_| uncertain("unknown"))?;
                        if texts
                            .values()
                            .any(|v| v.trim().is_empty() || v.len() > 65536)
                        {
                            return Err(uncertain("unknown"));
                        }
                        return Ok((texts, reply["tokens_used"].as_u64().unwrap_or(0)));
                    }
                    let code = detail.unwrap_or_default();
                    if started {
                        return Err(uncertain(&code));
                    }
                    code
                }
            };
            if !matches!(
                last.as_str(),
                "portable_usage_machine_unavailable"
                    | "machine_connection_changed"
                    | "account_busy"
                    | "portable_usage_busy"
                    | "portable_usage_replica_pending"
            ) {
                break;
            }
        }
        Err(fail(&last))
    }
}
pub fn failure_text(code: &str) -> &'static str {
    match code {
        "account_busy" | "portable_usage_busy" => "the account is busy on the Machine",
        "portable_usage_replica_pending" => "the account's credential is still being delivered",
        "portable_usage_throttled" => "the Provider is rate limiting this account",
        "portable_usage_temporarily_unavailable" => "the Machine did not answer in time",
        "portable_translation_cancelled" => "the account was signed out or stopped",
        "machine_usage_busy" => "the Machine is busy",
        _ => "the translation turn failed",
    }
}
