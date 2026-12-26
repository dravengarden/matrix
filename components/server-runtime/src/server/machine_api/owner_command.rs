//! Two transports, one Controller writer. Only the private Unix router receives
//! a host grant. The public route takes its identity from product authentication.
use super::*;
use crate::store::machine_commands::{self, Command};

pub fn routes() -> Router<Arc<AppState>> {
    let routes = Router::new();
    if machine_commands::ENABLED {
        routes.route(machine_commands::OWNER_PATH, post(owner))
    } else {
        routes
    }
}

pub(in crate::server) fn local_routes() -> Router<Arc<AppState>> {
    let routes = Router::new();
    if machine_commands::ENABLED {
        routes.route(machine_commands::LOCAL_PATH, post(emergency))
    } else {
        routes
    }
}

async fn owner(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Json(command): Json<Command>,
) -> Response {
    let owner = match supply_api::require_owner(authenticated.as_ref(), true) {
        Ok(owner) => owner,
        Err(response) => return *response,
    };
    let signed_in = authenticated.as_ref().is_some_and(|Extension(auth)| {
        auth.is_signed_in_person()
            || auth.device_identity.as_ref().is_some_and(|identity| {
                identity.principal_class == "human" && identity.user_id == owner
            })
    });
    if !signed_in {
        return StatusCode::FORBIDDEN.into_response();
    }
    apply(state, command).await
}

async fn emergency(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<crate::local_operator::Grant>>,
    Json(command): Json<Command>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let operation = match &command {
        Command::Enroll { .. } => "enroll",
        Command::Revoke { .. } => "revoke",
    };
    tracing::warn!(operation, "local emergency Machine command requested");
    let result = apply(state, command).await;
    tracing::warn!(operation,status=%result.status(),"local emergency Machine command finished");
    result
}

async fn apply(state: Arc<AppState>, command: Command) -> Response {
    let Some(store) = &state.store else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if store.backend_name() != "sqlite" {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match command {
        Command::Revoke { machine_id } => api_machine_revoke(State(state), Path(machine_id)).await,
        Command::Enroll {
            machine_id,
            display_name,
            ttl_seconds,
        } => {
            match store
                .create_machine_enrollment(&machine_id, &display_name, ttl_seconds)
                .await
            {
                Ok(token) => {
                    supply_api::no_store_json(StatusCode::OK, serde_json::json!({"token":token}))
                }
                Err(_) => (StatusCode::BAD_REQUEST, "Machine enrollment refused").into_response(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        admin::AdminRole, client_auth::DeviceAccessIdentity, product_auth::ProductPrincipal,
        prompt_origin::RequestCaller,
    };
    use base64::Engine as _;

    fn auth(role: AdminRole, caller: RequestCaller) -> Extension<AuthenticatedProductRequest> {
        Extension(AuthenticatedProductRequest {
            principal: ProductPrincipal {
                user_id: "person".into(),
                username: "person".into(),
                role,
            },
            caller,
            cookie_session: None,
            permissions: None,
            device_identity: Some(DeviceAccessIdentity {
                device_id: "device".into(),
                user_id: "person".into(),
                principal_class: "human".into(),
                client_kind: "cli".into(),
                scopes: vec![],
            }),
        })
    }

    #[tokio::test]
    async fn machine_owner_command_requires_signed_in_owner() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let run = |identity| {
            owner(
                State(fixture.state.clone()),
                identity,
                Json(Command::Enroll {
                    machine_id: "sample".into(),
                    display_name: "Sample".into(),
                    ttl_seconds: 60,
                }),
            )
        };
        assert_eq!(run(None).await.status(), StatusCode::UNAUTHORIZED);
        let mut unsigned = auth(AdminRole::Owner, RequestCaller::Person);
        unsigned.0.device_identity = None;
        for refused in [
            unsigned,
            auth(AdminRole::Operator, RequestCaller::Person),
            auth(AdminRole::Owner, RequestCaller::Automation),
        ] {
            assert_eq!(run(Some(refused)).await.status(), StatusCode::FORBIDDEN);
        }
        let response = run(Some(auth(AdminRole::Owner, RequestCaller::Person))).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let store = fixture.state.store.as_ref().unwrap();
        let key = base64::engine::general_purpose::STANDARD.encode([9; 32]);
        store
            .consume_machine_enrollment(
                body["token"].as_str().unwrap(),
                &format!("ssh-ed25519 {key}"),
                &key,
            )
            .await
            .unwrap();
        let revoke = |role| {
            owner(
                State(fixture.state.clone()),
                Some(auth(role, RequestCaller::Person)),
                Json(Command::Revoke {
                    machine_id: "sample".into(),
                }),
            )
        };
        assert_eq!(
            revoke(AdminRole::Operator).await.status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            revoke(AdminRole::Owner).await.status(),
            StatusCode::NO_CONTENT
        );
        assert!(
            store
                .list_machines()
                .await
                .unwrap()
                .iter()
                .any(|machine| machine.id == "sample" && machine.revoked)
        );
    }
}
