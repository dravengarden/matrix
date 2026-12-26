//! Turns over HTTP, for the tests of this crate only. In a release the Controller
//! gives every command itself.
use super::*;
use crate::actor_ledger::{Source, is_reserved};

pub(super) fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/v1/home/actors/turn", post(turn))
        .route("/api/home-admission/v1/actors/turn", post(turn))
        .layer(DefaultBodyLimit::max(64 * 1024))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Priority {
    #[default]
    Foreground,
    Background,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TurnPayload {
    actor: String,
    /// The Pack component that runs the actor. Defaults to the first one.
    component_id: Option<String>,
    owner_scope: Option<String>,
    op_id: String,
    input: Value,
    #[serde(default)]
    priority: Priority,
}

const RESERVED: &str = "matrix.";

async fn turn(ingress: Ingress, body: Result<Json<TurnPayload>, JsonRejection>) -> Reply {
    let Json(payload) = body?;
    if payload.actor.trim().is_empty() || payload.op_id.trim().is_empty() {
        return Err(ApiError::INVALID);
    }
    // The host's own names, operations and input types cannot be claimed.
    let input_type = payload.input.get("type").and_then(Value::as_str);
    if is_reserved(&payload.actor)
        || payload.op_id.starts_with(RESERVED)
        || input_type.is_some_and(|t| t.starts_with(RESERVED))
    {
        return Err(ApiError::INVALID);
    }
    let origin = ingress.1.clone();
    let component = payload.component_id.clone();
    // Sample the writer epoch after authentication. Drop the ingress guard
    // before evaluation so a signed revocation can fence the pending commit.
    let (service, home_epoch, owner_scope) = ingress
        .run(move |home, origin| {
            // A legacy caller can assert the Home ID, never select a namespace.
            if payload
                .owner_scope
                .as_ref()
                .is_some_and(|scope| scope != &home.home_id)
            {
                return Err(ApiError(StatusCode::FORBIDDEN, "scope_mismatch"));
            }
            let d = home
                .service
                .diagnostics(origin, &home.clock)
                .map_err(ApiError::runtime)?
                .ok_or(ApiError::PACK_UNAVAILABLE)?;
            let active = match &component {
                None => d.active_generation.is_some(),
                Some(name) => d
                    .components
                    .iter()
                    .any(|c| c.component_id == *name && c.active_generation.is_some()),
            };
            if !active {
                return Err(ApiError::PACK_UNAVAILABLE);
            }
            Ok((home.service.clone(), d.epoch, home.home_id.clone()))
        })
        .await?;
    let receipt = service
        .run_turn(
            &Turn {
                actor: &payload.actor,
                component: payload.component_id.as_deref(),
                delivery: None,
                source: Source::Host,
                owner_scope: &owner_scope,
                op_id: &payload.op_id,
                origin: origin.borrowed(),
                home_epoch,
                created_at_ms: chrono::Utc::now().timestamp_millis(),
                priority: match payload.priority {
                    Priority::Foreground => TransitionPriority::Foreground,
                    Priority::Background => TransitionPriority::Background,
                },
                input: payload.input,
            },
            None,
        )
        .await
        .map_err(ApiError::turn)?
        .receipt;
    Ok(reply(
        StatusCode::OK,
        json!({
            "actor_id": payload.actor,
            "op_id": payload.op_id,
            "receipt_id": receipt.id,
            "revision": receipt.revision,
            "replayed": receipt.replay,
        }),
    ))
}
