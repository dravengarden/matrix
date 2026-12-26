/// Agents of one family (`claude-code`, `claude-deepseek`; `codex`,
/// `codex-deepseek`) review alike: a call within it is a call to oneself.
///
/// "Self" is a relation to the session's Provider now, never a stored fact:
/// settings name concrete agents, so a fork onto another family keeps what it
/// may call while the agent that counts as itself changes.
pub fn same_family(left: &str, right: &str) -> bool {
    fn family(agent: &str) -> &str {
        ["claude", "codex"]
            .into_iter()
            .find(|family| agent == *family || agent.starts_with(&format!("{family}-")))
            .unwrap_or(agent)
    }
    family(left) == family(right)
}

pub fn family(model: &str) -> Option<&'static str> {
    // Signed presets may carry a context suffix such as `opus[1m]`.
    let model = model.split_once('[').map_or(model, |(base, _)| base);
    if model == "opus" || model.starts_with("claude-opus-") {
        Some("opus")
    } else if model == "fable" || model.starts_with("claude-fable-") {
        Some("fable")
    } else if model.starts_with("gpt-") && model.ends_with("-astra") {
        Some("astra")
    } else if model.starts_with("gpt-") && model.ends_with("-sol") {
        Some("sol")
    } else if model.starts_with("gemini-") && model.ends_with("-neon") {
        Some("gemini-neon")
    } else if model == "gemini-helium"
        || (model.starts_with("gemini-") && model.ends_with("-helium"))
    {
        Some("gemini-helium")
    } else if model.starts_with("gemini-") && model.ends_with("-hydrogen") {
        Some("gemini-hydrogen")
    } else {
        None
    }
}

/// Only known executed models on the signed review adapters qualify.
pub(crate) fn vendor(provider: &str, model: &str) -> Option<&'static str> {
    match (provider, family(model)?) {
        ("codex", "astra" | "sol") => Some("openai"),
        ("claude-code", "opus" | "fable") | ("antigravity", "opus") => Some("anthropic"),
        ("antigravity", "gemini-neon" | "gemini-helium" | "gemini-hydrogen") => Some("google"),
        _ => None,
    }
}
