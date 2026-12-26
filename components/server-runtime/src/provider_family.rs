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
