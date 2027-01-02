//! Stable service API. Only this outer layer assembles the agent gateway.
pub use service_core::{MAX_RESPONSE, PATH, account, account_contract, generated, problem};
#[cfg(feature = "server")]
pub use service_core::{execution, fake, http};
#[cfg(feature = "server")]
pub mod join {
    pub use service_core::join::{
        AccountRefusal, Joined, MachineJournal, MachineRoute, PrivatePlacement, ProviderKind,
        Reservation, StartGate, account_policy, account_refusal,
    };
    pub mod return_check {
        pub use service_core::join::return_check::{records, schema};
        pub use service_host::host::check_return as check;
    }
    pub mod calls {
        pub use service_core::join::calls::{Limits, Moved, invoke};
    }
}
#[cfg(feature = "server")]
pub mod host {
    #[cfg(feature = "claude-open")]
    pub use service_core::access::protect;
    pub use service_host::host::{
        Config, check_backup, check_signed_out, credential, initialize, release_restored, restore,
    };

    pub async fn serve(cfg: Config) -> anyhow::Result<()> {
        service_host::host::serve(cfg, service_mcp::host::mcp::handle).await
    }
    #[cfg(feature = "test-fixture")]
    pub async fn recorded_routes(cfg: &Config) -> anyhow::Result<Vec<(String, String)>> {
        service_host::host::recorded_routes(cfg, service_mcp::host::mcp::handle).await
    }
}
