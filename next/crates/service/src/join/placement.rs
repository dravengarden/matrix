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
    pub(crate) fn account_of(
        db: &Journal,
        session: &str,
        original: &str,
    ) -> Result<Option<String>> {
        db.read_with(|tx| {
            Ok(Self::registration_in(tx, session)?
                .map(|r| r.account().unwrap_or(original).to_owned()))
        })
    }
    pub(crate) fn owns(&self, session: &str) -> Result<bool> {
        if self.recovered.is_none() {
            return Ok(true);
        }
        Ok(self
            .find_registration(session)?
            .is_some_and(|r| r.account().unwrap_or(&self.original) == self.scope))
    }
    pub(super) fn member(&self, reg: &Registration) -> Option<&Self> {
        let (provider, service) = self.members.get(reg.account().unwrap_or(&self.original))?;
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
        if let Some(scope) = reg.account() {
            closed.scope = scope.to_owned()
        }
        closed
    }
    pub(super) fn select_account(&self, req: &Request) -> Result<Self> {
        if self.members.is_empty() && !self.directory_root {
            return Ok(self.clone());
        }
        let session = match req {
            Request::ListSessions(_) => return Ok(self.clone()),
            Request::Info(q) => &q.session,
            Request::ReadReply(q) => &q.session,
            Request::Lookup(q) => &q.session,
            Request::History(q) => &q.session,
            Request::Reasons(q) => &q.session,
            Request::Drafts(q) => &q.session,
            _ => req.key().context("missing session")?.1,
        };
        if let Some(reg) = self.find_registration(session)? {
            ensure!(
                self.selected
                    .as_ref()
                    .is_none_or(|selected| selected == reg.account().unwrap_or(&self.original)),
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
        if let Request::Fork(q) = req
            && let Some(target) = &q.target
            && target.linked == Some(true)
        {
            let account = target.account.as_ref().context("missing account")?;
            let (provider, service) = self.members.get(account).context("unavailable account")?;
            ensure!(
                self.selected.as_ref().is_none_or(|id| id == account)
                    && Some(provider) == target.provider.as_ref(),
                "different account"
            );
            return Ok(service.clone());
        }
        // A copy runs where its source does, whoever answers for that.
        if let Request::Fork(q) = req
            && let Some(source) = self.find_registration(&q.source)?
        {
            return self.member(&source).cloned().context("unavailable account");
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
}
