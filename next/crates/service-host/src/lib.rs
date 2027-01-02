//! One process: its settings, sign-in, Machines and routes. It puts the areas together.
#[cfg(test)]
use service_core::problem;
use service_core::{
    account_client, account_contract, execution, generated, http, join, request, tables,
};
use service_wire::{PATH, id, preferences};
pub mod host;
