//! Local-only observations. No collector, credential lookup or reset lane.
use super::*;
pub(super) fn supported(provider: &str) -> bool {
    matches!(
        provider,
        "matrix-pi-anthropic" | "matrix-pi-openai" | "matrix-pi-gemini"
    )
}

pub(super) async fn attach(
    value: &mut Value,
    store: &Store,
    owner: &str,
    provider: &str,
    id: &ProviderAccountId,
) {
    match store
        .passive_usage(owner, provider, id.as_str(), now_ms())
        .await
    {
        Ok(observations) => value["passive"] = observations,
        Err(error) => {
            tracing::warn!(%error,provider,"passive usage read failed");
            value["reason"] = json!("passive_usage_unavailable");
            value["message"] = json!("Could not load observed turns.");
        }
    }
}
