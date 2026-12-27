//! Process boundary. The join owns all session decisions.
mod config;
use crate::http::Caller;
use axum::http::request::Parts;
pub use config::Config;

/// Only the sign-in adapter may mint an identity.
pub trait SignIn: Send + Sync + 'static {
    fn caller(&self, request: &Parts) -> impl Future<Output = Option<Caller>> + Send;
}
pub struct Deny;
impl SignIn for Deny {
    async fn caller(&self, _: &Parts) -> Option<Caller> {
        None
    }
}
