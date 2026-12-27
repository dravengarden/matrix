//! The native host classifies approved plugin versions. A catalog entry
//! alone carries no authority to run a provider.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Codex,
    Antigravity,
    Claude,
}

// Remove the temporary restriction only at cutover.
const BEFORE_CUTOVER: bool = true;

fn protected(id: &str) -> bool {
    matches!(
        id.to_ascii_lowercase().as_str(),
        "claude" | "claude-code" | "claude-deepseek" | "matrix-pi-anthropic" | "anthropic"
    )
}

impl Joined {
    /// Kinds from the host-approved provider contracts, keyed by the exact
    /// plugin digest. Keep entries for versions pinned by existing sessions.
    pub fn with_provider_kinds(
        mut self,
        kinds: impl IntoIterator<Item = (String, ProviderKind)>,
    ) -> Self {
        self.provider_kinds = Arc::new(kinds.into_iter().collect());
        self
    }

    pub(super) fn check_name(id: &str) -> Result<()> {
        ensure!(
            !BEFORE_CUTOVER || !protected(id),
            "not accepted: provider not admitted"
        );
        Ok(())
    }

    pub(super) fn check_provider(&self, reg: &Registration) -> Result<()> {
        Self::check_name(&reg.provider)?;
        let kind = self.provider_kinds.get(&reg.digest);
        ensure!(
            kind.is_some() && (!BEFORE_CUTOVER || kind != Some(&ProviderKind::Claude)),
            "not accepted: provider not admitted"
        );
        Ok(())
    }
}
