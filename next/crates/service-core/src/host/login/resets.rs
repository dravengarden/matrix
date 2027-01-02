//! One banked reset of a Codex account, for one confirmation of a person. The
//! Machine runs the reset of the installed signed package with the credential
//! of the account, which it may not renew. Nothing here starts one by itself
//! or sends one twice. What may have reached the provider is never "failed".
use super::*;
use serde_json::{Value, json};
use tokio::sync::oneshot;

/// After this the Machine starts nothing of it. The answer may take longer.
const EXPIRES: u64 = 30_000;
/// More than a provider grants. The rest of a longer list is not shown.
const MOST: usize = 128;

pub(in crate::host) struct Order {
    /// The grant that the person confirmed.
    pub credit: String,
    pub key: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::host) enum Spent {
    Reset,
    AlreadyUsed,
    /// Surely nothing was spent, with one fixed code.
    Unsent(&'static str),
    Unknown,
}

#[derive(Default)]
pub(super) struct Resets {
    /// What the last reading of this sign-in said is left.
    left: Option<(u64, Value)>,
    open: Option<(String, String, oneshot::Sender<Spent>)>,
}

/// A grant is opaque and bounded, as its reader makes it.
pub(in crate::host) fn credit(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':'))
}

/// Only what the page needs to name a grant and count them.
fn left(payload: &Value) -> Option<Value> {
    let all = &payload["rate_limits"]["rateLimitResetCredits"];
    let credits: Vec<Value> = all["credits"]
        .as_array()?
        .iter()
        .filter(|c| c["id"].as_str().is_some_and(credit))
        .take(MOST)
        .map(|c| {
            let time = |name: &str| c[name].as_f64();
            json!({"id":c["id"],"status":c["status"].as_str().filter(|s| s.len() <= 32),
                "expiresAt":time("expiresAt"),"grantedAt":time("grantedAt")})
        })
        .collect();
    let nearest = all["nearestCreditId"].as_str().filter(|id| credit(id));
    Some(json!({"availableCount":all["availableCount"].as_u64(),
        "nearestCreditId":nearest,"credits":credits}))
}

/// Exactly as the old service read the closed answer of the Machine.
fn outcome(
    accepted: bool,
    started: bool,
    payload: Option<&Value>,
    detail: Option<&str>,
    credit: &str,
) -> Spent {
    if !accepted {
        // Only these codes come from before the start of the reset.
        return match detail {
            Some("native_usage_authentication_required") if !started => {
                Spent::Unsent("reset_authentication_required")
            }
            Some("account_busy" | "native_usage_busy" | "portable_usage_busy") if !started => {
                Spent::Unsent("account_busy")
            }
            Some("portable_usage_replica_pending" | "native_usage_profile_changed") if !started => {
                Spent::Unsent("account_binding_changed")
            }
            Some("native_reset_expired" | "native_usage_admission_expired") if !started => {
                Spent::Unsent("reset_expired")
            }
            Some("native_reset_unsupported" | "portable_usage_refresh_unsupported") if !started => {
                Spent::Unsent("account_reset_unsupported")
            }
            Some(
                "containment_unavailable"
                | "broker_capability_missing"
                | "account_exit_unconfirmed"
                | "native_reset_request_invalid"
                | "native_reset_preflight_failed"
                | "native_usage_installation_changed"
                | "native_usage_collector_unavailable"
                | "native_usage_home_unsupported"
                | "machine_usage_update_required"
                | "machine_connection_changed"
                | "portable_usage_account_required"
                | "portable_usage_collector_unavailable"
                | "portable_reset_identity_required",
            ) if !started => Spent::Unsent("reset_refused"),
            _ => Spent::Unknown,
        };
    }
    let Some(reply) = payload else {
        return Spent::Unknown;
    };
    match (reply.get("error"), reply["outcome"].as_str()) {
        (None, Some(said)) if reply["credit_id"] == credit => match said {
            "reset" => Spent::Reset,
            "already_used" => Spent::AlreadyUsed,
            _ => Spent::Unknown,
        },
        (Some(error), None) if error["call_may_have_reached_provider"] == false => {
            match error["code"].as_str() {
                Some("reset_authentication_required") => {
                    Spent::Unsent("reset_authentication_required")
                }
                Some("reset_credit_changed") => Spent::Unsent("reset_credit_changed"),
                Some("reset_unavailable") => Spent::Unsent("reset_unavailable"),
                Some("reset_refused") => Spent::Unsent("reset_refused"),
                _ => Spent::Unknown,
            }
        }
        _ => Spent::Unknown,
    }
}

impl Login {
    pub(super) fn saw_resets(&self, login: Option<u64>, payload: Option<&Value>, at: u64) {
        let seen = login.zip(payload.and_then(left)).map(|(login, mut all)| {
            all["read_ms"] = at.into();
            (login, all)
        });
        self.resets.lock().unwrap().left = seen;
    }
    /// The grants of the present sign-in. Kept in memory only: after a start
    /// the next reading brings them.
    pub(in crate::host) fn resets(&self) -> Option<Value> {
        let login = self.usage_login()?;
        let resets = self.resets.lock().unwrap();
        let (of, all) = resets.left.as_ref()?;
        (*of == login).then(|| all.clone())
    }
    pub(in crate::host) fn forget_resets(&self) {
        self.resets.lock().unwrap().left = None;
    }

    /// Whether this sign-in can spend a reset, or the code that says why not.
    pub(in crate::host) fn can_reset(&self) -> Result<(), &'static str> {
        if self.shared_codex().is_none() {
            return Err("account_reset_unsupported");
        }
        if self.usage_login().is_none() {
            return Err("account_binding_changed");
        }
        Ok(())
    }

    /// An error means that nothing left this service.
    pub(in crate::host) fn spend_reset(
        &self,
        order: &Order,
        send: &SendFrame,
    ) -> Result<oneshot::Receiver<Spent>> {
        ensure!(self.can_reset().is_ok(), "no reset for this sign-in");
        let generation = self.usage_replica().context("replica unavailable")?;
        let mut resets = self.resets.lock().unwrap();
        ensure!(
            resets
                .open
                .as_ref()
                .is_none_or(|(.., answer)| answer.is_closed()),
            "a reset is open"
        );
        let b = &self.binding;
        let id = nonce()?;
        let request = machine_wire::PortableResetRequest {
            account_id: b.account_id.clone(),
            plugin_id: b.provider.clone(),
            plugin_version: b.provider_version.clone(),
            generation_digest: b.generation_digest.clone(),
            auth_generation: generation,
            reset: machine_wire::ResetRequest {
                provider: "openai".into(),
                idempotency_key: order.key.clone(),
                expected_credit_id: order.credit.clone(),
            },
            expires_at_ms: i64::try_from(now() + EXPIRES)?,
        };
        let (answer, result) = oneshot::channel();
        // Listen first: the answer may come before `send` returns.
        resets.open = Some((id.clone(), order.credit.clone(), answer));
        drop(resets);
        if !send(Out::ConsumePortableReset {
            request_id: id,
            request: Box::new(request),
        }) {
            self.resets.lock().unwrap().open = None;
            anyhow::bail!("not sent");
        }
        Ok(result)
    }

    #[cfg(test)]
    pub(super) fn drop_reset(&self) {
        self.resets.lock().unwrap().open = None;
    }

    /// True when the event answered the reset of this account.
    pub(super) fn reset_event(&self, event: &Event) -> bool {
        let Event::PluginHostResponse {
            request_id,
            accepted,
            started,
            payload,
            detail,
            ..
        } = event
        else {
            return false;
        };
        let mut resets = self.resets.lock().unwrap();
        if resets.open.as_ref().is_none_or(|(id, ..)| id != request_id) {
            return false;
        }
        let (_, credit, answer) = resets.open.take().unwrap();
        let _ = answer.send(outcome(
            *accepted,
            *started,
            payload.as_ref(),
            detail.as_deref(),
            &credit,
        ));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_closed_answer_from_before_the_start_says_that_nothing_was_spent() {
        let ok = |reply: Value| outcome(true, true, Some(&reply), None, "c-1");
        assert_eq!(
            ok(json!({"outcome":"reset","credit_id":"c-1"})),
            Spent::Reset
        );
        assert_eq!(
            ok(json!({"outcome":"already_used","credit_id":"c-1"})),
            Spent::AlreadyUsed
        );
        for odd in [
            json!({"outcome":"reset","credit_id":"c-2"}),
            json!({"outcome":"reset","credit_id":"c-1","error":{}}),
            json!({"outcome":"done","credit_id":"c-1"}),
            json!({"error":{"code":"reset_refused","call_may_have_reached_provider":true}}),
            json!({"error":{"code":"new","call_may_have_reached_provider":false}}),
            json!({}),
        ] {
            assert_eq!(ok(odd.clone()), Spent::Unknown, "{odd}");
        }
        assert_eq!(
            ok(
                json!({"error":{"code":"reset_credit_changed","call_may_have_reached_provider":false}})
            ),
            Spent::Unsent("reset_credit_changed")
        );
        let no = |started, code| outcome(false, started, None, Some(code), "c-1");
        assert_eq!(
            no(false, "native_reset_expired"),
            Spent::Unsent("reset_expired")
        );
        assert_eq!(no(true, "native_reset_expired"), Spent::Unknown);
        assert_eq!(no(false, "native_reset_outcome_unknown"), Spent::Unknown);
    }
}
