//! The native host classifies approved plugin versions. A catalog entry
//! alone carries no authority to run a provider.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    PiOpenAi,
    PiAnthropic,
    Codex,
    DeepSeek,
    Grok,
    Antigravity,
    Claude,
}

// Only a reviewed release for the end of the handover sets this feature.
const BEFORE_CUTOVER: bool = !cfg!(feature = "claude-open");
/// Lets a release check tell both builds apart without running them.
#[cfg(feature = "claude-open")]
#[used]
static OPENED: [u8; 27] = *b"matrix-provider-gate-opened";

pub(super) fn protected(id: &str) -> bool {
    machine_link::vendor(id) == Some(machine_link::Vendor::Anthropic)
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

    // Independent of the temporary cutover gate. A host-approved digest
    // can identify Claude even when the plugin uses a different name.
    pub(crate) fn person_only(&self, provider: &str, digest: Option<&str>) -> bool {
        !self.own_claude(provider, digest) && self.person_lifts(provider, digest)
    }

    /// Every Claude account, also one with a subscription of its own.
    fn person_lifts(&self, provider: &str, digest: Option<&str>) -> bool {
        matches!(
            provider,
            "grok" | "codex-deepseek" | "deepseek-harness" | "matrix-pi-deepseek"
        ) || provider == "matrix-pi-openai"
            || digest.is_some_and(|d| {
                matches!(
                    self.provider_kinds.get(d),
                    Some(ProviderKind::PiOpenAi | ProviderKind::PiAnthropic)
                )
            })
            || protected(provider)
            || digest.is_some_and(|d| self.provider_kinds.get(d) == Some(&ProviderKind::Claude))
    }

    pub(super) fn paid_api(&self, reg: &Registration) -> bool {
        matches!(
            self.provider_kinds.get(&reg.digest),
            Some(ProviderKind::DeepSeek | ProviderKind::PiOpenAi)
        )
    }

    /// No agent and no automation lifts a hold of such an account.
    pub(crate) fn person_lifts_account(&self, provider: &str) -> bool {
        let pin = self.catalog.pin(provider).ok();
        self.person_lifts(provider, pin.as_ref().map(|p| p.digest()))
    }

    pub fn person_only_account(&self, provider: &str) -> bool {
        let pin = self.catalog.pin(provider).ok();
        self.person_only(provider, pin.as_ref().map(|p| p.digest()))
    }

    // Set only by the host, for an account that never belonged to another
    // service. An imported account keeps every rule of its handover.
    pub(crate) fn with_own_subscription(mut self, checked: bool) -> Self {
        self.own_subscription = checked;
        self
    }

    /// The root answers for its accounts: one imported account closes all.
    pub(super) fn own_claude(&self, provider: &str, digest: Option<&str>) -> bool {
        provider == "claude-code"
            && digest.is_none_or(|d| self.provider_kinds.get(d) == Some(&ProviderKind::Claude))
            && if self.members.is_empty() {
                self.own_subscription
            } else {
                let mut all = (self.members.values())
                    .filter(|(name, _)| name == provider)
                    .map(|(_, service)| service.own_subscription)
                    .peekable();
                all.peek().is_some() && all.all(|own| own)
            }
    }

    pub(super) fn check_name(id: &str) -> Result<()> {
        ensure!(
            !id.eq_ignore_ascii_case(direct::PROVIDER)
                && (!protected(id) || (!BEFORE_CUTOVER && id == "claude-code")),
            "not accepted: provider not admitted"
        );
        Ok(())
    }

    pub(super) fn permits_launch(provider: &str, launch: &str) -> bool {
        provider == launch && Self::check_name(launch).is_ok()
    }

    // Set only by the host after checking the signed gateway package and the
    // named key account. A provider name, catalog entry or digest alone never suffices.
    pub(crate) fn with_gateway_account(mut self, checked: bool) -> Self {
        self.gateway_account = checked;
        self
    }
    pub(super) fn gateway_key(&self, reg: &Registration) -> bool {
        self.gateway_account
            && reg.provider == "claude-deepseek"
            && self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::DeepSeek)
    }
    pub(super) fn permits_session_launch(&self, reg: &Registration, launch: &str) -> bool {
        Self::permits_launch(&reg.provider, launch)
            || (reg.provider == launch && self.gateway_key(reg))
    }
    // Only a previously bound launch, never a new choice of executable.
    pub(crate) fn retained_gateway(&self, launch: &machine_wire::StartSession) -> bool {
        self.db
            .read_with(|tx| {
                Ok(Self::registration_in(tx, &launch.session_id)?
                    .is_some_and(|r| self.gateway_key(&r))
                    && machine::view(tx, &launch.session_id)?
                        .is_some_and(|v| !v.exited && &v.binding.launch == launch))
            })
            .unwrap_or(false)
    }
    pub(super) fn check_provider(&self, reg: &Registration) -> Result<()> {
        if self.gateway_key(reg) {
            return Ok(());
        }
        Self::check_name(&reg.provider)?;
        let kind = self.provider_kinds.get(&reg.digest);
        ensure!(
            (reg.provider == "matrix-pi-openai") == (kind == Some(&ProviderKind::PiOpenAi))
                && kind != Some(&ProviderKind::PiAnthropic)
                && match kind {
                    Some(ProviderKind::Claude) => !BEFORE_CUTOVER,
                    Some(_) => !protected(&reg.provider),
                    None => false,
                },
            "not accepted: provider not admitted"
        );
        Ok(())
    }

    /// The vault of the service keeps the credential of this account.
    pub(super) fn one_sign_in(&self) -> bool {
        self.vault
    }

    /// The name under which the authority keeps the account of this scope.
    pub(super) fn account_scope(&self) -> String {
        self.db.account(&self.scope)
    }

    /// Read the current confirmed login for this placement, including after
    /// a new login while the service is running.
    pub fn with_login_generation(
        mut self,
        current: impl Fn() -> Option<u64> + Send + Sync + 'static,
    ) -> Self {
        self.login_generation = Arc::new(current);
        self
    }

    /// True for an account of the vault, also while nobody is signed in.
    pub fn with_vault(mut self, vault: bool) -> Result<Self> {
        // While sharing, new receipts go to separate scopes. Only completed
        // local sign-ins before cutover identify the persistent Google home.
        if vault {
            self.native_numbers = Arc::new(self.db.read_with(|tx| {
                if !tx.table_exists(None, "native_logins")? {
                    return Ok(Default::default());
                }
                let mut rows = tx.prepare(
                    "SELECT generation FROM native_logins WHERE scope=? AND state='completed'",
                )?;
                Ok(rows
                    .query_map([&self.scope], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })?);
        }
        self.vault = vault;
        Ok(self)
    }

    /// Where one sign-in serves several Machines: the login that the account
    /// began with here. A session pinned to it, or to any sign-in since, goes
    /// on. Everywhere else only the current one does.
    pub fn with_first_login(
        mut self,
        first: impl Fn() -> Option<u64> + Send + Sync + 'static,
    ) -> Self {
        self.first_login = Arc::new(first);
        self
    }

    // Native Google numbers share one home. Shared numbers each own a
    // different home, including numbers between two periods of native use.
    pub(super) fn google_home(&self, digest: &str, number: Option<u64>) -> Option<u64> {
        (self.provider_kinds.get(digest) == Some(&ProviderKind::Antigravity))
            .then(|| self.last_native(number))
            .flatten()
    }

    /// The last native sign-in, if `number` is one of them.
    fn last_native(&self, number: Option<u64>) -> Option<u64> {
        (self.one_sign_in() && self.native_numbers.contains(&number?))
            .then(|| self.native_numbers.last().copied())
            .flatten()
    }

    pub(super) fn pins_login(&self, reg: &Registration) -> bool {
        self.one_sign_in()
            || self.provider_kinds.get(&reg.digest) != Some(&ProviderKind::Antigravity)
    }

    pub(super) fn plugin_vendor(&self, reg: &Registration) -> Option<machine_link::Vendor> {
        match self.provider_kinds.get(&reg.digest) {
            Some(ProviderKind::Claude | ProviderKind::PiAnthropic) => {
                Some(machine_link::Vendor::Anthropic)
            }
            Some(ProviderKind::Antigravity) => Some(machine_link::Vendor::Google),
            _ => None,
        }
    }
    pub(super) fn floor_reason(&self, reg: &Registration) -> Option<String> {
        if self.gateway_key(reg) {
            return None;
        }
        let named = machine_link::vendor(&reg.provider);
        let pinned = self.plugin_vendor(reg);
        if named.is_some() && pinned.is_some() && named != pinned {
            return Some("Provider vendor mismatch".into());
        }
        let vendor = named.or(pinned)?;
        match self.floor.get() {
            Some(check) => check(vendor).err(),
            None if self.recovered.is_some() => {
                Some("No Machine configured for the floor check".into())
            }
            None => None,
        }
    }

    pub(super) fn login_reason(
        &self,
        reg: &Registration,
        binding: &machine_link::Session,
    ) -> Option<&'static str> {
        if !self.pins_login(reg) {
            return None;
        }
        let original = binding.launch.provider_auth_generation;
        // The shared sign-in ends no native one. As in the old Matrix every
        // session of those goes on, each with its own number.
        let pinned = self.last_native(original).or(original);
        match (self.login_generation)() {
            current if current == pinned => None,
            Some(current)
                if pinned.is_some_and(|pinned| {
                    pinned < current && (self.first_login)().is_some_and(|first| first <= pinned)
                }) =>
            {
                None
            }
            None => {
                Some("The original login could not be verified. The conversation stays readable.")
            }
            Some(_) => Some(
                "The login changed. The old conversation stays readable. Start a new session to continue.",
            ),
        }
    }

    /// `first` goes on; so does this session if it began with a native sign-in
    /// and the last one of those goes on.
    pub(crate) fn first_for(&self, session: &str, first: u64) -> Result<u64> {
        if !self.vault {
            // Admission is scoped to the session just bound, not the account.
            // Keep the current credential as the ceiling. Only two completed
            // local Google logins can name the same persistent home.
            if first <= 1 {
                return Ok(first);
            }
            return self.db.read_with(|tx| {
                let Some(v) = machine::view(tx, session)? else {
                    return Ok(first);
                };
                let b = v.binding;
                if b.launch.provider == "antigravity"
                    && b.account == self.scope
                    && let Some(pin) = b.launch.provider_auth_generation
                    && pin < first
                    && self.completed_native(tx, pin)?
                    && self.completed_native(tx, first)?
                {
                    return Ok(pin);
                }
                Ok(first)
            });
        }
        if self.native_numbers.is_empty() {
            return Ok(first);
        }
        let own = self
            .db
            .read_with(|tx| machine::view(tx, session))?
            .and_then(|v| v.binding.launch.provider_auth_generation);
        Ok(match (own, self.last_native(own)) {
            (Some(own), Some(last)) if first <= last => first.min(own),
            _ => first,
        })
    }

    /// Where one sign-in serves several Machines, a session keeps the number it
    /// began with, and so its home with the conversation. A copy of a session
    /// begins in the home of its source.
    pub(super) fn kept_login(
        &self,
        tx: &rusqlite::Transaction<'_>,
        session: &str,
        reg: &Registration,
    ) -> Result<Option<u64>> {
        let google = self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Antigravity);
        if !self.vault && !google {
            return Ok(None);
        }
        let view = match machine::view(tx, session)? {
            Some(view) => Some(view),
            None => match fork::source(tx, session)? {
                Some(source) => machine::view(tx, &source)?,
                None => None,
            },
        };
        let Some(view) = view.filter(|v| self.login_reason(reg, &v.binding).is_none()) else {
            return Ok(None);
        };
        let pin = view.binding.launch.provider_auth_generation;
        if !self.vault {
            // Read inside the launch transaction. Native sign-ins can finish
            // long after startup, unlike the frozen list at shared cutover.
            let Some(number) = pin else { return Ok(None) };
            if !self.completed_native(tx, number)? {
                ensure!(
                    !self.shared_only(tx, number)?,
                    "shared Google sign-in unavailable"
                );
                return Ok(None);
            }
        }
        if google
            && view.binding.launch.session_id == session
            && let Some(original) = self.original_google(tx, &view)?
        {
            return Ok(Some(original));
        }
        Ok(pin)
    }

    // A pre-fix wake could replace a native number before the Machine
    // rejected adoption. Trust only this session's immediately preceding
    // exited worker. This selects a number for a subsequent authorized start;
    // it never resolves a failed attempt or dispatches its prompt.
    pub(super) fn original_google(
        &self,
        tx: &rusqlite::Transaction<'_>,
        view: &machine_link::View,
    ) -> Result<Option<u64>> {
        use rusqlite::OptionalExtension;
        let binding = &view.binding;
        let now = &binding.launch;
        let (Some(worker), Some(pin)) = (&view.previous_worker, now.provider_auth_generation)
        else {
            return Ok(None);
        };
        if binding.account != self.scope || now.provider != "antigravity" {
            return Ok(None);
        }
        let unbound = match &binding.worker {
            None => view.start_failure.as_ref().is_some_and(|(_, reason)| {
                reason == "session subscription cannot change through worker adoption"
            }),
            // A person's End seals an unbound attempt and clears the
            // diagnostic. Its synthetic worker never superseded the real one.
            Some(id) => {
                view.exited
                    && *id == format!("unbound-start-{}", binding.epoch)
                    && super::anyway::closed(tx, &now.session_id, id)?
            }
        };
        if !unbound || !self.completed_native(tx, pin)? {
            return Ok(None);
        }
        let Some(body) = tx
            .query_row(
                "SELECT body FROM service_past_workers WHERE session=? AND worker=?",
                (&now.session_id, worker),
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let past: machine_link::View = serde_json::from_slice(&body)?;
        let old = &past.binding.launch;
        let Some(number) = old.provider_auth_generation else {
            return Ok(None);
        };
        Ok((past.exited
            && past.binding.worker.as_ref() == Some(worker)
            && past.binding.epoch < binding.epoch
            && past.binding.account == binding.account
            && old.session_id == now.session_id
            && old.provider == now.provider
            && old.provider_account_id == now.provider_account_id
            && old.agent_no == now.agent_no
            && number < pin
            && self.completed_native(tx, number)?)
        .then_some(number))
    }

    // A shared place records a failed native floor before delivery. Never
    // move a shared thread below that floor into the native profile on back.
    fn shared_only(&self, tx: &rusqlite::Transaction<'_>, pin: u64) -> Result<bool> {
        Ok(tx.table_exists(None, "native_logins")? && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM native_logins WHERE scope=?1 AND generation>=?2
            AND state='failed' AND substr(request, -length(?3))=?3)
            AND NOT EXISTS(SELECT 1 FROM native_logins WHERE scope=?1 AND generation=?2 AND state='completed')",
            (&self.scope, pin, format!(":control-back-{}",self.scope)), |r| r.get(0))?)
    }

    fn completed_native(&self, tx: &rusqlite::Transaction<'_>, number: u64) -> Result<bool> {
        Ok(tx.table_exists(None, "native_logins")? && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM native_logins WHERE scope=? AND generation=? AND state='completed')",
            (&self.scope, number), |r| r.get(0))?)
    }

    /// This session began with a sign-in that lives on its Machine only.
    pub(super) fn pinned_native(&self, session: &str) -> Result<bool> {
        self.db.read_with(|tx| {
            let pinned =
                machine::view(tx, session)?.and_then(|v| v.binding.launch.provider_auth_generation);
            if pinned.is_none() || !tx.table_exists(None, "native_logins")? {
                return Ok(false);
            }
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM native_logins
                 WHERE scope=? AND generation=? AND state='completed')",
                (&self.scope, pinned),
                |r| r.get(0),
            )?)
        })
    }

    pub(super) fn login_block(
        &self,
        session: &str,
        reg: &Registration,
    ) -> Result<Option<&'static str>> {
        self.db.read_with(|tx| {
            let Some(v) = machine::view(tx, session)? else { return Ok(None) };
            if !self.vault && reg.provider == "antigravity"
                && let Some(pin) = v.binding.launch.provider_auth_generation
                && self.shared_only(tx, pin)?
            {
                return Ok(Some("This conversation needs its original shared Google sign-in. Its history stays readable."));
            }
            Ok(self.login_reason(reg, &v.binding))
        })
    }

    pub(super) fn check_answer_login(&self, session: &str, reg: &Registration) -> Result<()> {
        ensure!(
            self.login_block(session, reg)?.is_none(),
            "not accepted: The sign-in of this session ended or is not confirmed. Your answer was not sent. You can stop the turn."
        );
        Ok(())
    }

    pub(super) fn check_login(&self, session: &str, reg: &Registration) -> Result<()> {
        if let Some(reason) = self.login_block(session, reg)? {
            bail!("not accepted: {reason}");
        }
        Ok(())
    }
}

impl Joined {
    // Called under the link lock. Never call the link (including its floor
    // reader) here. The call transaction separately checks authority fences.
    pub(crate) fn permits_calls(&self, binding: &machine_link::Session) -> Result<bool> {
        let id = &binding.launch.session_id;
        let reg = self.registration(id)?;
        self.check_provider(&reg)?;
        Ok(!self.db.needs_review()
            && !self.dedicated_relay()
            && reg.owner.signed_in()
            && reg.provider == binding.launch.provider
            && !self.person_only(&reg.provider, Some(&reg.digest))
            && matches!((self.gate)(id), StartGate::Open)
            && self.login_reason(&reg, binding).is_none()
            && !self.held(id)?
            && !self.blocked(id)?
            && !self.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
                    (id, binding.epoch),
                    |row| row.get::<_, bool>(0),
                )?)
            })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    impl Joined {
        pub(crate) fn check_gateway_prompt(self, current: &str, older: &str) -> Result<()> {
            let service = self.with_provider_kinds([
                (current.into(), ProviderKind::DeepSeek),
                (older.into(), ProviderKind::DeepSeek),
                ("subscription".into(), ProviderKind::Claude),
            ]);
            let mut reg = Registration {
                delegation: None,
                scope: None,
                owner: Principal::Person("owner".into()),
                provider: "claude-deepseek".into(),
                digest: current.into(),
                creation: "create".into(),
                idle_restart: false,
            };
            let prompt: Request = serde_json::from_value(
                serde_json::json!({"tag":"prompt","session":"n-paid","operation":"first","text":"hello"}),
            )?;
            for digest in [current, older] {
                reg.digest = digest.into();
                service.check_provider(&reg)?;
                assert!(service.person_only(&reg.provider, Some(digest)));
                assert!(service.permits_session_launch(&reg, &reg.provider));
                assert!(!service.permits_session_launch(&reg, "claude-code"));
                assert!(service.floor_reason(&reg).is_none());
                assert!(!service.only_person(&reg));
                service.check_person_send("n-paid", &reg, &prompt)?;
            }
            for digest in ["subscription", "unknown"] {
                reg.digest = digest.into();
                assert!(service.check_provider(&reg).is_err());
                assert!(!service.permits_session_launch(&reg, &reg.provider));
            }
            Ok(())
        }
    }

    #[test]
    fn matching_registration_cannot_admit_a_protected_launch() {
        assert!(Joined::permits_launch("fixture", "fixture"));
        assert_eq!(
            Joined::permits_launch("claude-code", "claude-code"),
            cfg!(feature = "claude-open")
        );
        for name in [
            "claude-code.anthropic",
            "claude-code.anthropic.subscription",
            "matrix-pi.anthropic",
            "matrix-pi-anthropic",
        ] {
            assert!(!Joined::permits_launch(name, name));
        }
    }
}
