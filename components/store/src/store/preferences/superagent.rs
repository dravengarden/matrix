//! Bindings of the supervisor. Its audit is in the Agent API receipts.
use crate::store::Store;
use anyhow::Result;
use serde_json::{Value, json};

#[cfg(test)]
#[path = "superagent_tests.rs"]
mod tests;

impl Store {
    /// Project bindings only: routine MCP authorization never loads Markdown.
    pub async fn superagent_projects(&self, owner: &str) -> Result<Value> {
        let part = super::source::Part::SuperagentProjects;
        let value = self.preference_document(owner, "superagent", part).await?;
        match value {
            None => Ok(json!({})),
            Some(Some(value)) => Ok(serde_json::from_str(&value)?),
            Some(None) => anyhow::bail!("invalid superagent bindings"),
        }
    }
    pub async fn superagent_owners(&self) -> Result<Vec<String>> {
        self.preference_owners("superagent").await
    }
}
