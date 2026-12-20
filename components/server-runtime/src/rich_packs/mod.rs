//! Trusted host adapters for P5–P8. Keep staged objects alive through the
//! corresponding K1 commit. Only the existing scheduler dispatches K2 work.
pub mod mutable_doc;
pub mod pack_bridge;
pub mod stream_broker;

#[cfg(test)]
mod tests;
