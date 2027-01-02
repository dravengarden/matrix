//! Stable service API. Only this outer layer assembles the agent gateway.
pub use service_core::{MAX_RESPONSE, PATH, account, account_contract, generated, problem};
#[cfg(feature = "server")]
pub use service_core::{execution, fake, http};
#[cfg(feature = "server")]
pub mod join {
    pub use service_core::join::{
        AccountRefusal, Joined, MachineJournal, MachineRoute, PrivatePlacement, ProviderKind,
        Reservation, StartGate, account_policy, account_refusal, finish_deletions, return_check,
    };
    pub mod calls {
        pub use service_core::join::calls::{Limits, Moved, invoke};
    }
}
#[cfg(feature = "server")]
pub mod host {
    #[cfg(feature = "claude-open")]
    pub use service_core::host::protect;
    pub use service_core::host::{
        Config, carry, check_backup, check_signed_out, credential, initialize, release_restored,
        restore, runtime,
    };

    pub async fn serve(cfg: Config) -> anyhow::Result<()> {
        service_core::host::serve(cfg, service_mcp::host::mcp::handle).await
    }
    #[cfg(feature = "test-fixture")]
    pub async fn recorded_routes(cfg: &Config) -> anyhow::Result<Vec<(String, String)>> {
        service_core::host::recorded_routes(cfg, service_mcp::host::mcp::handle).await
    }
}
