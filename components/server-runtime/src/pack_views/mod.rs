//! Stateless, scoped computation. No live registration. The caller supplies a
//! verified module and descriptor, never an artifact chosen by a request.
#![cfg(target_os = "linux")]

mod contract;
pub(crate) mod reader;
pub use reader::{Comparisons, Counts};
mod wire;
mod worker;

use crate::product_auth::ProductPrincipal;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::{sync::Semaphore, time::timeout};

const DEADLINE: Duration = Duration::from_secs(10);
const BODY: usize = 1024 * 1024;
const ROWS: usize = 4096;

/// The only outward failure. Never reflect a Pack error, fact or query to the client.
#[derive(Default)]
pub struct Unavailable {
    cause: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl Unavailable {
    fn caused_by(cause: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self {
            cause: Some(cause.into()),
        }
    }
}

impl std::fmt::Debug for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unavailable")
    }
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("view unavailable")
    }
}

impl std::error::Error for Unavailable {
    // Only trusted host diagnostics may follow this chain.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_deref().map(|cause| cause as _)
    }
}

/// Trusted Rust readers project public fields and attach the actual owner
/// from storage. Never serialize the row itself, only the checked projection.
pub struct Fact {
    owner: String,
    fields: Value,
}

impl Fact {
    pub fn new(owner: String, fields: Value) -> Self {
        Self { owner, fields }
    }
}

/// One admitted version. A different component never waits on this capacity.
pub struct View {
    contract: contract::Contract,
    worker: worker::Worker,
    slots: std::sync::Arc<Semaphore>,
}

impl View {
    /// The caller checks the release and capability ceiling before preparation.
    /// No configuration, release key or module is discovered by this API.
    pub async fn prepare(
        binary: &Path,
        module: String,
        descriptor: &[u8],
        memory_mb: u32,
    ) -> Result<Self, Unavailable> {
        let contract = contract::Contract::parse(descriptor)?;
        let worker = timeout(DEADLINE, worker::Worker::prepare(binary, module, memory_mb))
            .await
            .map_err(Unavailable::caused_by)??;
        Ok(Self {
            contract,
            worker,
            slots: std::sync::Arc::new(Semaphore::new(2)),
        })
    }

    /// A stopped or unregistered component has no current version. The read
    /// is a bounded host query, not an operation the worker can invoke.
    pub async fn answer(
        active: Option<&Self>,
        principal: &ProductPrincipal,
        read: impl AsyncFnOnce(&str) -> Result<Vec<Fact>, Unavailable>,
    ) -> Result<Value, Unavailable> {
        let view = active.ok_or_else(Unavailable::default)?;
        let user = principal.user_id.as_str();
        if user.trim().is_empty() {
            return Err(Unavailable::default());
        }
        let _slot = view.slots.try_acquire().map_err(Unavailable::caused_by)?;
        timeout(DEADLINE, async {
            let rows = read(user).await?;
            let body = view
                .contract
                .command(user, rows, chrono::Utc::now().timestamp_millis())?;
            let bytes = view.worker.run(&body).await?;
            view.contract.answer(&bytes)
        })
        .await
        .map_err(Unavailable::caused_by)?
    }
}

impl contract::Contract {
    fn command(&self, user: &str, rows: Vec<Fact>, now: i64) -> Result<Vec<u8>, Unavailable> {
        let mut facts = Vec::new();
        for row in rows.into_iter().filter(|row| row.owner == user) {
            if facts.len() == ROWS {
                return Err(Unavailable::default());
            }
            facts.push(row.fields);
        }
        let mut command = json!({"nowMs":now});
        command["facts"] = Value::Array(facts);
        self.check("Command", &command)?;
        let mut body = vec![0; BODY];
        let mut buffer = body.as_mut_slice();
        serde_json::to_writer(&mut buffer, &command).map_err(Unavailable::caused_by)?;
        let written = BODY - buffer.len();
        body.truncate(written);
        Ok(body)
    }
}

#[cfg(test)]
mod tests;
