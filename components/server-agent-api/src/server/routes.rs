//! Widget HTTP routes owned by the Agent API crate.

use super::*;

pub fn product_routes(state: &AppState) -> Router<Arc<AppState>> {
    let workers = ci_worker_routes::routes().with_state(state.store.clone());
    widget_routes()
        .route("/api/cards/query", post(agent_api::query::catalog_query))
        .route(
            "/api/sessions/{id}/cards/query",
            post(agent_api::query::product_query),
        )
        .merge(ci_routes::routes().with_state(state.store.clone()))
        .merge(workers)
}

/// Interactive widget decision and full-DOM app message routes, and the
/// reads of HTML widget versions.
pub fn widget_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/sessions/{id}/widgets/{widget_id}/interactions",
            post(agent_api::api_widget_interaction),
        )
        .route(
            "/api/sessions/{id}/widgets/{widget_id}/apps/{node_id}/messages",
            post(agent_api::api_widget_app_message),
        )
    // HTML widget versions (docs/widgets.md): reads only.
}

/// Independent authenticated Machine HTTPS route for Antigravity post-edit
/// diagnostic pulls (Decision 2A / R4).
pub fn machine_post_edit_routes() -> Router<Arc<AppState>> {
    Router::new().route(
        crate::post_edit_inspect::POST_EDIT_INSPECT_PATH,
        post(agent_api::api_machine_post_edit_inspect),
    )
}
