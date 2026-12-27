//! The create transaction pins the account in the registration. Neither a
//! later default nor a second route for the provider can change that choice.
use super::*;

impl Joined {
    pub(crate) fn directory(mut self, members: BTreeMap<String, (String, Self)>) -> Self {
        self.directory_root = true;
        self.members = Arc::new(members);
        self
    }
    pub(crate) fn selected(&self, scope: &str) -> Self {
        Self {
            selected: Some(scope.into()),
            ..self.clone()
        }
    }
    pub(crate) fn account_of(db: &Journal, session: &str) -> Result<Option<String>> {
        db.read_with(|tx| Ok(Self::registration_in(tx, session)?.and_then(|r| r.scope)))
    }
    pub(crate) fn owns(&self, session: &str) -> Result<bool> {
        if self.recovered.is_none() {
            return Ok(true);
        }
        Ok(self
            .find_registration(session)?
            .is_some_and(|r| r.scope.as_ref() == Some(&self.scope)))
    }
    pub(super) fn member(&self, reg: &Registration) -> Option<&Self> {
        let (provider, service) = self.members.get(reg.scope.as_ref()?)?;
        (provider == &reg.provider && self.selected.as_ref().is_none_or(|s| s == &service.scope))
            .then_some(service)
    }
    // A removed placement may still have history. Read that history using
    // its original scope and a closed gate, without inheriting a live route.
    pub(super) fn reader(&self, reg: &Registration) -> Self {
        if let Some(service) = self.member(reg) {
            return service.clone();
        }
        let mut closed = self.clone();
        if let Some(scope) = &reg.scope {
            closed.scope = scope.clone()
        }
        closed
    }
    pub(super) fn select_account(&self, req: &Request) -> Result<Self> {
        if self.members.is_empty() && !self.directory_root {
            return Ok(self.clone());
        }
        let session = match req {
            Request::ListSessions(_) => return Ok(self.clone()),
            Request::ReadReply(q) => &q.session,
            Request::Lookup(q) => &q.session,
            Request::History(q) => &q.session,
            Request::Reasons(q) => &q.session,
            _ => req.key().context("missing session")?.1,
        };
        if let Some(reg) = self.find_registration(session)? {
            ensure!(
                self.selected.is_none() || self.selected == reg.scope,
                "different account"
            );
            if req.key().is_none() {
                return Ok(self.reader(&reg));
            }
            return self.member(&reg).cloned().context("unavailable account");
        }
        if self.members.is_empty() {
            return Ok(self.clone());
        }
        if let Request::Create(c) = req {
            let mut choices = self.members.values().filter(|(p, s)| {
                p == &c.provider && self.selected.as_ref().is_none_or(|id| id == &s.scope)
            });
            let (_, service) = choices.next().context("unknown provider")?;
            ensure!(choices.next().is_none(), "ambiguous account");
            return Ok(service.clone());
        }
        // Retain normal missing-session and lookup replies.
        Ok(self.clone())
    }
    pub(crate) fn pin_legacy(tx: &rusqlite::Transaction<'_>, scope: &str) -> Result<()> {
        // Old registrations all belonged to the service's sole scope.
        // Change only that field and keep the original row IDs for pagination.
        tx.execute(
            "UPDATE service_sessions SET registration=CAST(json_set(CAST(registration AS TEXT),'$.scope',?) AS BLOB)
             WHERE json_type(CAST(registration AS TEXT),'$.scope') IS NULL", [scope])?;
        Ok(())
    }
}
