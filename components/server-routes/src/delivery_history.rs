//! Read-only contract. No router mounts this endpoint.
pub use matrix_server_runtime::server::delivery_history::{Denial, Page, Query};

pub const METHOD: axum::http::Method = axum::http::Method::GET;
pub const PATH: &str = "/api/delivery-history";
pub type Response = Result<Page, Denial>;
