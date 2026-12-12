//! HTTP and WebSocket routes for Provider accounts, controls, logins, revocation, and browsers.

use super::*;
use axum::extract::DefaultBodyLimit;

/// Named-account management, usage, revocation, login, controls, and browser routes.
pub fn accounts_routes() -> Router<Arc<AccountsState>> {
    Router::new()
        .route(
            "/api/provider-accounts",
            get(provider_accounts::read)
                .put(provider_accounts::update)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/usage",
            get(provider_accounts::usage::list),
        )
        .route(
            "/api/provider-accounts/{account_id}/usage",
            get(provider_accounts::usage::read).post(provider_accounts::usage::refresh),
        )
        .route(
            "/api/provider-accounts/{account_id}/usage/reset",
            post(provider_accounts::usage::reset::http_reset),
        )
        .route(
            "/api/provider-accounts/{account_id}/usage/reset/schedule",
            put(provider_accounts::usage::reset::schedule::http_schedule)
                .delete(provider_accounts::usage::reset::schedule::http_cancel),
        )
        .route(
            "/api/provider-accounts/{account_id}/revocation",
            get(provider_accounts::lifecycle::http_status)
                .post(provider_accounts::lifecycle::http_start)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/revocation/reconcile",
            post(provider_accounts::lifecycle::http_resume).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/login-operations/{operation}",
            get(provider_accounts::login::http_receipt)
                .delete(provider_accounts::login::http_cancel),
        )
        .route(
            "/api/provider-accounts/{account_id}/logins",
            get(provider_accounts::login::http_logins),
        )
        .route(
            "/api/provider-accounts/{account_id}/logins/{request}",
            get(provider_accounts::login::http_continue)
                .delete(provider_accounts::login::http_continue_cancel),
        )
        .route(
            "/api/provider-accounts/{account_id}/promote-native-login",
            post(provider_accounts::portable::promotion::http_promote)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/credentials",
            post(provider_accounts::portable::http_commit).layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/login",
            get(provider_accounts::login::options)
                .post(provider_accounts::login::start)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/controls",
            post(provider_accounts::controls::http::http_control)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .merge(provider_browser_routes())
        .merge(standalone_browser_routes())
}

/// Owner-operated Machine browsers for named accounts: state, lifecycle
/// commands and the viewer's display stream. No route couples a browser to
/// a Provider login.
fn provider_browser_routes() -> Router<Arc<AccountsState>> {
    Router::new()
        .route(
            "/api/provider-accounts/{account_id}/browser",
            get(provider_accounts::browser::http_state),
        )
        .route(
            "/api/provider-accounts/{account_id}/browser/open",
            post(provider_accounts::browser::http_open).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/browser/navigate",
            post(provider_accounts::browser::http_navigate).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/browser/resize",
            post(provider_accounts::browser::http_resize).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/browser/snapshot",
            post(provider_accounts::browser::http_snapshot).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/browser/hibernate",
            post(provider_accounts::browser::http_hibernate)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/browser/reset",
            post(provider_accounts::browser::http_reset).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/provider-accounts/{account_id}/browser/stream",
            get(provider_accounts::browser::viewer::upgrade),
        )
}

/// Standalone Machine browsers (chg-9c8gx3): owner-created browsers tied to
/// no Provider account. Every mutation and the viewer need a human caller.
fn standalone_browser_routes() -> Router<Arc<AccountsState>> {
    use super::standalone_browsers;
    Router::new()
        .route(
            "/api/browsers",
            get(standalone_browsers::http_list)
                .post(standalone_browsers::http_create)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/browsers/{browser_id}",
            axum::routing::patch(standalone_browsers::http_update)
                .delete(standalone_browsers::http_delete)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/browsers/{browser_id}/state",
            get(standalone_browsers::http_state),
        )
        .route(
            "/api/browsers/{browser_id}/open",
            post(standalone_browsers::http_open).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/browsers/{browser_id}/navigate",
            post(standalone_browsers::http_navigate).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/browsers/{browser_id}/resize",
            post(standalone_browsers::http_resize).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/browsers/{browser_id}/snapshot",
            post(standalone_browsers::http_snapshot).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/browsers/{browser_id}/hibernate",
            post(standalone_browsers::http_hibernate).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/browsers/{browser_id}/reset",
            post(standalone_browsers::http_reset).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/browsers/{browser_id}/stream",
            get(standalone_browsers::viewer::upgrade),
        )
}

/// Machine-side browser display stream WebSocket route.
pub fn machine_stream_routes() -> Router<Arc<AccountsState>> {
    Router::new().route(
        crate::machine_protocol::machine_browser::STREAM_PATH,
        any(provider_accounts::browser::machine_stream::upgrade),
    )
}

/// Session uncertain-effect acknowledgement route owned by account controls.
pub fn session_acknowledge_routes() -> Router<Arc<AccountsState>> {
    Router::new().route(
        "/api/sessions/{id}/uncertain-effect/acknowledge",
        post(provider_accounts::controls::http::http_acknowledge),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cowboy_server_auth::server::{AccountTestClient, account_caller_cases};
    use provider_accounts::browser::navigate_tests::{add_account, restricted_state};
    use serde_json::{Value, json};

    const ROOT: &str = "/api/provider-accounts";
    const STREAM: &str =
        "stream?machine_id=hawk&instance_id=b-1&incarnation=1&width=800&height=600&scale=1";

    async fn protected(
        client: &AccountTestClient,
        person: bool,
        method: &str,
        path: &str,
        body: Value,
    ) {
        let (status, value) = client.send(method, path, body).await;
        if person {
            assert_ne!(
                value["error"]["code"], "owner_only_preference",
                "{method} {path}"
            );
        } else {
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {value}");
            assert_eq!(value["error"]["code"], "owner_only_preference", "{path}");
        }
    }

    async fn protected_writes(
        state: &Arc<AccountsState>,
        id: &str,
        person: bool,
        auth: AuthenticatedProductRequest,
    ) {
        let dataset =
            serde_json::to_value(sync_dataset::descriptor(&state.service_id, &auth.principal))
                .unwrap()["dataset_id"]
                .clone();
        let client =
            AccountTestClient::new(accounts_routes().with_state(state.clone()), auth).await;
        let store = state.store.as_ref().unwrap();
        let revision = store.provider_accounts("owner").await.unwrap().revision;
        for rev in [revision - 1, revision] {
            for change in [
                json!({"type":"create","provider_id":"claude-code","label":"New"}),
                json!({"type":"set_default","provider_id":"claude-code","id":id}),
                json!({"type":"set_enabled","id":id,"enabled":true}),
                json!({"type":"set_browser_enabled","id":id,"enabled":true}),
                json!({"type":"create_browser_share","label":"share"}),
                json!({"type":"rename_browser_share","share_id":"s","label":"new"}),
                json!({"type":"delete_browser_share","share_id":"s"}),
                json!({"type":"set_browser_share","member":{"account_id":id},"share_id":"s"}),
                json!({"type":"set_browser_share","member":{"account_id":id},"share_id":null}),
            ] {
                let operation = if person {
                    format!("edit-{rev}-{}", change["type"].as_str().unwrap())
                } else {
                    "edit".to_owned()
                };
                protected(
                    &client, person, "PUT", ROOT,
                    json!({"dataset":dataset,"operation":operation,"expected_revision":rev,"change":change}),
                ).await;
            }
            for action in ["admit", "clear", "unblock", "logout"] {
                protected(
                    &client,
                    person,
                    "POST",
                    &format!("{ROOT}/{id}/controls"),
                    json!({"action":action,"expected_revision":rev,"confirm":true}),
                )
                .await;
            }
            protected(
                &client,
                person,
                "POST",
                &format!("{ROOT}/{id}/revocation"),
                json!({"dataset":dataset,"operation":"revoke","expected_revision":rev}),
            )
            .await;
        }
        for (path, body) in [
            (
                "login",
                json!({"operation":"login","method":"native","machine_id":"hawk","provider_version":"1","generation_digest":"digest"}),
            ),
            (
                "promote-native-login",
                json!({"operation":"promote","machine_id":"hawk"}),
            ),
            (
                "credentials",
                json!({"method":"key","secret":"fixture-only"}),
            ),
            (
                "browser/reset",
                json!({"machine_id":"hawk","expected_profile_revision":1,"expected_browser":"own"}),
            ),
            (
                "browser/reset",
                json!({"machine_id":"hawk","expected_profile_revision":1,"expected_browser":"own","retire_placement":true}),
            ),
        ] {
            protected(
                &client,
                person,
                "POST",
                &format!("{ROOT}/{id}/{path}"),
                body,
            )
            .await;
        }
        if !person {
            assert_eq!(
                store.provider_accounts("owner").await.unwrap().revision,
                revision
            );
            assert!(
                store
                    .provider_account_receipt("owner", "edit")
                    .await
                    .unwrap()
                    .is_none()
            );
            for (prefix, operation) in [("http-login", "login"), ("promote-native", "promote")] {
                let key = format!(
                    "{prefix}-{}",
                    crate::admin::hex_sha256(operation.as_bytes())
                );
                assert!(
                    store
                        .provider_login_receipt("owner", &key)
                        .await
                        .unwrap()
                        .is_none()
                );
            }
            assert!(state.provider_auth_executors.lock().is_empty());
        }
    }

    #[tokio::test]
    async fn claude_pin_survives_direct_http_writes() {
        for pins in [vec![], vec!["claude-code=ovh".into()]] {
            let dir = tempfile::tempdir().unwrap();
            let (state, store) = restricted_state(dir.path(), &pins).await;
            let id = add_account(&store, "create", "claude-code", "Claude").await;
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let _connection = state.machine_control.install(
                "hawk".into(),
                "epoch".into(),
                false,
                crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
                tx,
            );
            for (auth, person) in account_caller_cases() {
                if person {
                    continue;
                }
                protected_writes(&state, id.as_str(), person, auth).await;
                assert!(rx.try_recv().is_err());
                assert!(
                    store
                        .browser_placements("owner", &id)
                        .await
                        .unwrap()
                        .is_empty()
                );
                assert_eq!(
                    state.supervisor.runtime_allowed("claude-code", "ovh"),
                    !pins.is_empty()
                );
                assert!(!state.supervisor.runtime_allowed("claude-code", "hawk"));
            }
        }
    }

    async fn standalone(client: &AccountTestClient, person: bool) {
        let id = "brw-abc123";
        let instance = json!({"browser_id":id,"instance_id":"b-1","incarnation":1});
        for (method, path, body) in [
            (
                "POST",
                "",
                json!({"operation_id":"new","label":"Docs","machine_id":"hawk"}),
            ),
            (
                "PATCH",
                "/brw-abc123",
                json!({"operation_id":"edit","expected_revision":1,"label":"New"}),
            ),
            (
                "DELETE",
                "/brw-abc123",
                json!({"operation_id":"delete","expected_revision":1}),
            ),
            (
                "POST",
                "/brw-abc123/open",
                json!({"width":800,"height":600,"scale":1}),
            ),
            (
                "POST",
                "/brw-abc123/resize",
                json!({"width":800,"height":600,"machine_id":"hawk","instance":instance,"attachment_id":"a"}),
            ),
            (
                "POST",
                "/brw-abc123/navigate",
                json!({"url":"https://example.com","machine_id":"hawk","instance":instance}),
            ),
            (
                "POST",
                "/brw-abc123/snapshot",
                json!({"machine_id":"hawk","instance":instance}),
            ),
            (
                "POST",
                "/brw-abc123/hibernate",
                json!({"machine_id":"hawk","instance":instance}),
            ),
            (
                "POST",
                "/brw-abc123/reset",
                json!({"expected_profile_revision":1}),
            ),
            ("GET", &format!("/brw-abc123/{STREAM}"), Value::Null),
        ] {
            let (status, value) = client
                .send(method, &format!("/api/browsers{path}"), body)
                .await;
            assert_eq!(
                value["error"]["code"] == "human_required",
                !person,
                "{path}: {status} {value}"
            );
            if !person {
                assert_eq!(status, StatusCode::FORBIDDEN);
            }
        }
    }

    #[tokio::test]
    async fn account_http_caller_matrix() {
        for (auth, person) in account_caller_cases() {
            let dir = tempfile::tempdir().unwrap();
            let (state, store) =
                crate::server::standalone_browsers::lifecycle_tests::fixture_state(dir.path())
                    .await;
            let id = add_account(&store, "create", "claude-code", "Claude").await;
            let dataset =
                serde_json::to_value(sync_dataset::descriptor(&state.service_id, &auth.principal))
                    .unwrap()["dataset_id"]
                    .clone();
            let client =
                AccountTestClient::new(accounts_routes().with_state(state.clone()), auth.clone())
                    .await;
            standalone(&client, person).await;
            // An admitted account can be removed through the narrow action,
            // without granting a caller the general Service patch.
            let agy = add_account(&store, "agy", "antigravity", "AGY").await;
            let controls = format!("{ROOT}/{}/controls", agy.as_str());
            let human = account_caller_cases()
                .into_iter()
                .find(|(_, person)| *person)
                .unwrap()
                .0;
            let owner =
                AccountTestClient::new(accounts_routes().with_state(state.clone()), human).await;
            let (status, body) = owner
                .send("POST", &controls, json!({"action":"admit"}))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(provider_accounts::controls::admitted(&state, &agy));
            let (status, body) = client
                .send("POST", &controls, json!({"action":"unadmit"}))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(!provider_accounts::controls::admitted(&state, &agy));
            let base = format!("{ROOT}/{}", id.as_str());
            let instance = json!({"account_id":id,"instance_id":"b-1","incarnation":1});
            for path in [
                ROOT,
                "/api/browsers",
                "/api/browsers/brw-abc123/state",
                &format!("{ROOT}/usage"),
                &format!("{ROOT}/login-operations/op"),
            ] {
                let (status, value) = client.send("GET", path, Value::Null).await;
                assert_ne!(status, StatusCode::FORBIDDEN);
                assert!(!value.to_string().contains("fixture-only"));
            }
            for suffix in [
                "usage",
                "revocation",
                "logins",
                "logins/request",
                "login?machine_id=hawk",
                "browser",
                &format!("browser/{STREAM}"),
            ] {
                let (_, value) = client
                    .send("GET", &format!("{base}/{suffix}"), Value::Null)
                    .await;
                assert_ne!(value["error"]["code"], "owner_only_preference");
            }
            for (method, path, body) in [
                ("POST", "controls", json!({"action":"block","confirm":true})),
                ("POST", "controls", json!({"action":"stop_units"})),
                ("POST", "controls", json!({"action":"unadmit"})),
                ("POST", "usage", Value::Null),
                (
                    "POST",
                    "usage/reset",
                    json!({"confirm":"confirm","expected_credit_id":"credit"}),
                ),
                (
                    "PUT",
                    "usage/reset/schedule",
                    json!({"confirm":"confirm","fire_at_ms":1}),
                ),
                ("DELETE", "usage/reset/schedule", Value::Null),
                ("POST", "revocation/reconcile", json!({"dataset":dataset})),
                ("DELETE", "logins/request", Value::Null),
                (
                    "POST",
                    "browser/open",
                    json!({"width":800,"height":600,"scale":1}),
                ),
                (
                    "POST",
                    "browser/navigate",
                    json!({"url":"https://example.com","machine_id":"hawk","instance":instance}),
                ),
                (
                    "POST",
                    "browser/resize",
                    json!({"machine_id":"hawk","instance":instance,"width":800,"height":600,"attachment_id":"a"}),
                ),
                (
                    "POST",
                    "browser/snapshot",
                    json!({"machine_id":"hawk","instance":instance}),
                ),
                (
                    "POST",
                    "browser/hibernate",
                    json!({"machine_id":"hawk","instance":instance}),
                ),
            ] {
                let (_, value) = client.send(method, &format!("{base}/{path}"), body).await;
                assert_ne!(value["error"]["code"], "owner_only_preference", "{path}");
            }
            let (_, value) = client
                .send(
                    "DELETE",
                    &format!("{ROOT}/login-operations/op"),
                    Value::Null,
                )
                .await;
            assert_ne!(value["error"]["code"], "owner_only_preference");
            for change in [
                json!({"type":"rename","id":id,"label":"Renamed"}),
                json!({"type":"set_browser_enabled","id":id,"enabled":false}),
                json!({"type":"set_enabled","id":id,"enabled":false}),
            ] {
                let revision = store.provider_accounts("owner").await.unwrap().revision;
                let edit = json!({"dataset":dataset,"operation":change["type"],"expected_revision":revision,"change":change});
                let (status, value) = client.send("PUT", ROOT, edit).await;
                assert_eq!(status, StatusCode::OK, "{value}");
                assert_eq!(
                    store.provider_accounts("owner").await.unwrap().revision,
                    revision + 1
                );
            }
            protected_writes(&state, id.as_str(), person, auth).await;
        }
    }
}
