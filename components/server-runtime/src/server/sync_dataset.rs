//! Thin `AppState` route binding over `matrix_server_auth::server::sync_dataset`.

use super::*;
pub use matrix_server_auth::server::sync_dataset::{
    SUBPROTOCOL, dataset_response, descriptor, matches, offers_protocol, socket_check,
};

pub async fn get_dataset(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
) -> Response {
    dataset_response(&state.service_id, &authenticated.principal)
}
