//! Public HTTP contract shared by the transport and its clients.
pub use service_wire::{MAX_RESPONSE, PATH, account, account_contract, problem};

pub mod generated {
    pub use service_wire::generated::*;
    #[cfg(feature = "server")]
    pub(crate) use service_wire::valid_json;
}

#[cfg(feature = "server")]
pub use service_wire::{MAX_COUNT, account_client, id, preferences, text, valid_item};
#[cfg(feature = "server")]
pub mod access;
#[cfg(feature = "server")]
pub mod execution;
#[cfg(feature = "server")]
pub mod fake;
#[cfg(feature = "server")]
pub mod http;
#[cfg(feature = "server")]
pub mod join;
#[cfg(feature = "server")]
mod presentation;
#[cfg(feature = "server")]
pub mod request;
#[cfg(feature = "server")]
pub mod tables;

#[cfg(all(test, feature = "server"))]
mod client_form;
