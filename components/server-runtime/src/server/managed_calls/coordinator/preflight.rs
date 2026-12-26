//! Advisory input validation before the call ledger admits a worktree round.
//! Never rely on it as authority for the later snapshot.

use std::{sync::Arc, time::Duration};

use serde_json::{Value, json};

use super::{AppState, error, readiness};
use crate::core::SessionMeta;
use crate::machine_control::MachineControl;
use crate::machine_protocol::{MANAGED_PREFLIGHT_PROTOCOL_VERSION, execution};
use crate::managed_calls::lifecycle::{Placement, Record};
use crate::managed_calls::notice::input_hint;
use crate::managed_calls::service::{Choice, Ledger, NewCall};
use crate::managed_calls::{Conversation, Request, review};
use crate::server::managed_calls::leased;
use crate::store::eval_facts::capture::{
    self,
    observations::{Delegation, SessionContext},
};

const DEADLINE: Duration = Duration::from_secs(3);

enum Outcome {
    Passed,
    Refused(String),
    Skipped(&'static str),
    Timeout,
}

impl Outcome {
    fn report(self, context: PreflightContext<'_>) -> Result<(), Value> {
        let (outcome, detail) = match &self {
            Self::Passed => ("passed", ""),
            Self::Refused(detail) => ("refused", detail.as_str()),
            Self::Skipped(detail) => ("skipped", *detail),
            Self::Timeout => ("timeout", "deadline_exceeded"),
        };
        context.emit(outcome);
        tracing::info!(
            event_name = signal_codes::SignalCode::CowboyCallPreflight.as_str(),
            outcome,
            detail
        );
        if let Self::Refused(detail) = self {
            let mut refusal = error("invalid_input", "not_submitted");
            refusal["error"]["hint"] = json!(input_hint(&detail));
            refusal["error"]["detail"] = json!(detail);
            return Err(refusal);
        }
        Ok(())
    }
}

struct PreflightContext<'a> {
    parent: &'a SessionMeta,
    provider: &'a str,
    request: &'a Request,
    placement: &'a Placement,
    call_id: &'a str,
    preset: Option<&'a str>,
}

impl PreflightContext<'_> {
    fn emit(self, outcome: &str) {
        if !capture::enabled() {
            return;
        }
        let mut context = SessionContext::from_meta(self.parent).target_provider(self.provider);
        context.envelope.machine_id = Some(self.placement.machine_id.clone());
        context.workspace_id = Some(self.placement.workspace_id.clone());
        let observation = Delegation {
            purpose: Some(self.request.purpose),
            preset: self.preset,
            risk: self.request.labels.get(review::RISK).map(String::as_str),
            state: match outcome {
                "passed" => Some("queued"),
                "refused" => Some("refused"),
                _ => None,
            },
            error_code: match outcome {
                "refused" => Some("invalid_input"),
                "timeout" => Some("deadline_exceeded"),
                _ => None,
            },
            ..Delegation::default()
        }
        .observe(
            "preflight",
            Some(self.call_id),
            chrono::Utc::now().timestamp_millis(),
            context,
        );
        if let Some(observation) = observation {
            observation.emit();
        }
    }
}

async fn probe(control: &MachineControl, placement: &Placement, request: &Request) -> Outcome {
    if super::super::release::requested(request) {
        return Outcome::Skipped("release");
    }
    if request.purpose.is_image() {
        return Outcome::Skipped("image");
    }
    if !request.context.sessions.is_empty() {
        return Outcome::Skipped("history");
    }
    let Some((connection, protocol)) = control.connection_protocol(&placement.machine_id) else {
        return Outcome::Skipped("machine_unavailable");
    };
    if protocol < MANAGED_PREFLIGHT_PROTOCOL_VERSION {
        return Outcome::Skipped("older_machine");
    }
    // Use the execution placement, not the parent's Provider runtime. The
    // bound request also fences the negotiated protocol against reconnects.
    let check = control.execution_request_bound(
        &connection,
        None,
        execution::Request {
            service_id: placement.service_id.clone(),
            machine_id: placement.machine_id.clone(),
            action: execution::Action::PreflightManagedRound {
                preflight: Box::new(execution::ManagedRoundPreflight {
                    cwd: placement.cwd.clone(),
                    root: request.context.root.clone(),
                    base: request.labels.get(review::BASE).cloned(),
                    files: request.context.files.clone(),
                    review: request.purpose.is_review(),
                }),
            },
        },
    );
    match tokio::time::timeout(DEADLINE, check).await {
        Ok(Ok(execution::Response::ManagedRoundPreflight { refused: None })) => Outcome::Passed,
        Ok(Ok(execution::Response::ManagedRoundPreflight {
            refused: Some(detail),
        })) => Outcome::Refused(detail),
        Ok(Ok(_)) => Outcome::Skipped("unexpected_response"),
        Ok(Err(_)) => Outcome::Skipped("transport_error"),
        Err(_) => Outcome::Timeout,
    }
}

#[derive(Debug)]
pub(super) enum AdmitError {
    Preflight(Value),
    Ledger(anyhow::Error),
}

/// Continuation admission holds the child lifecycle fence while it
/// rechecks the child and inserts, so retirement cannot interleave.
pub(super) async fn admission_fence<'a>(
    state: &'a AppState,
    conversation: &Conversation,
) -> Result<Option<tokio::sync::MutexGuard<'a, ()>>, Value> {
    match conversation {
        Conversation::Continue { child_session_id } => {
            let fence = state.managed_calls.child_lifecycle.lock().await;
            if !readiness::child_continuable_under_fence(state, child_session_id) {
                return Err(error("conversation_unavailable", "not_submitted"));
            }
            Ok(Some(fence))
        }
        Conversation::Fresh {} => Ok(None),
    }
}

/// The final admission boundary: only a confirmed input refusal prevents the
/// insert. Older, unavailable or slow Machines retain the original behavior.
async fn admit(
    control: &MachineControl,
    parent: &SessionMeta,
    ledger: &Ledger,
    provider: &str,
    request: &Request,
    (call_id, child_id): (&str, &str),
    choice: &Choice,
) -> Result<Record, AdmitError> {
    check(
        control,
        parent,
        ledger,
        (provider, call_id),
        request,
        choice,
    )
    .await?;
    ledger
        .admit(provider, request, call_id, child_id, choice)
        .await
        .map_err(AdmitError::Ledger)
}

/// [`admit`], with the leases of the sessions that actors have.
pub(super) async fn admit_in(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    ledger: &Ledger,
    provider: &str,
    request: &Request,
    (call_id, child_id): (&str, &str),
    choice: &Choice,
) -> Result<Record, AdmitError> {
    let control = &state.machine_control;
    let ids = (call_id, child_id);
    if !leased::concerns(state, &parent.id, request) {
        return admit(control, parent, ledger, provider, request, ids, choice).await;
    }
    check(
        control,
        parent,
        ledger,
        (provider, call_id),
        request,
        choice,
    )
    .await?;
    let admitted = async {
        let new = ledger.new_call(provider, request, call_id, child_id, choice);
        let new = match new.await? {
            NewCall::Known(original) => return Ok(original),
            NewCall::New(new) => new,
        };
        let turn = choice.owner_turn;
        if let Some(record) = leased::admit(state, &new, request, turn).await? {
            return Ok(record);
        }
        ledger
            .admit(provider, request, call_id, child_id, choice)
            .await
    };
    admitted.await.map_err(AdmitError::Ledger)
}

async fn check(
    control: &MachineControl,
    parent: &SessionMeta,
    ledger: &Ledger,
    (provider, call_id): (&str, &str),
    request: &Request,
    choice: &Choice,
) -> Result<(), AdmitError> {
    let placement = ledger.placement();
    probe(control, placement, request)
        .await
        .report(PreflightContext {
            parent,
            provider,
            request,
            placement,
            call_id,
            preset: choice.preset.as_deref(),
        })
        .map_err(AdmitError::Preflight)
}

#[cfg(test)]
mod tests;
