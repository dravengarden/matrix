//! A copy of a session, and a change of the agent that continues one: what the
//! page offers under the same names, with the rights of the calling session.
use super::{
    create::{No, Ready, may_choose, session_id},
    edits::INVALID_COPY,
    *,
};

/// What the copy runs with instead of what its source has.
#[derive(Default, Clone)]
pub struct Options {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Joined {
    /// The number of a session that this operation makes.
    pub fn copy_id(id: &str) -> String {
        session_id(id)
    }

    /// A copy on the same agent, up to its newest finished answer or this one.
    pub fn native_copy(
        &self,
        source: &str,
        id: &str,
        (message, newest): (Option<String>, bool),
        options: &Options,
    ) -> Result<Fork> {
        let reg = self.registration(source)?;
        let message = self.db.read_with(|tx| {
            for (name, value) in [
                ("model", &options.model),
                ("reasoning_effort", &options.effort),
            ] {
                if let Some(value) = value {
                    may_choose(tx, &reg.provider, source, name, &json!(value))?;
                }
            }
            if !newest {
                return Ok(message);
            }
            let point = fork::point(tx, source, None, None)?;
            let (message, ..) =
                point.context("not accepted: wait for the first answer of this session")?;
            Ok(Some(message.context(
                "not accepted: the newest answer has no name; give message_id",
            )?))
        })?;
        let chosen = options.model.is_some() || options.effort.is_some();
        Ok(Fork {
            tag: ForkTag::Fork,
            operation: id.into(),
            session: session_id(id),
            source: source.into(),
            message,
            target: chosen.then(|| ForkTarget {
                agent: None,
                before: None,
                provider: None,
                account: None,
                project: None,
                linked: None,
                inherit: None,
                model: options.model.clone(),
                effort: options.effort.clone(),
            }),
        })
    }

    /// A copy without a model takes the one of its source. What only a person
    /// chooses for Claude does not come along when a session makes the copy.
    pub(in crate::join) fn copies_allowed_model(&self, q: &Fork, provider: &str) -> Result<()> {
        if provider != "claude-code" || q.target.as_ref().is_some_and(|t| t.model.is_some()) {
            return Ok(());
        }
        let options = self
            .db
            .read_with(|tx| options::desired(tx, &q.source, false, "service_options"))?;
        create::admitted(provider, options.get("model").and_then(Value::as_str), None)
    }

    /// An earlier copy of this source which begins at the same answer.
    pub fn same_copy(&self, earlier: &str, wish: &Fork) -> Result<bool> {
        self.db.read_with(|tx| {
            let known: Option<(String, u64)> = tx
                .query_row(
                    "SELECT source,before FROM service_forks WHERE session=?",
                    [earlier],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let point = fork::point(tx, &wish.source, wish.message.as_deref(), None)?;
            Ok(known.is_some_and(|(source, before)| {
                source == wish.source && point.is_some_and(|(_, now, _)| now == before)
            }))
        })
    }

    /// Where the prepared session goes, as the target of a linked copy.
    pub fn linked_target(
        ready: &Ready,
        before: Option<u64>,
        inherit: Option<bool>,
        options: &Options,
    ) -> Result<(ForkTarget, String)> {
        let (new, account, machine) = ready.parts();
        let model = options.model.clone().or_else(|| new.model.clone());
        let effort = options.effort.clone().or_else(|| new.effort.clone());
        create::admitted(&new.provider, model.as_deref(), effort.as_deref())?;
        let target = ForkTarget {
            agent: new.agent.clone(),
            before,
            provider: Some(new.provider.clone()),
            account: Some(account.into()),
            project: new.project.clone(),
            linked: Some(true),
            inherit,
            model,
            effort,
        };
        Ok((target, machine.into()))
    }

    pub fn linked_copy(source: &str, id: &str, target: ForkTarget) -> Result<Fork> {
        let wish = Fork {
            tag: ForkTag::Fork,
            operation: id.into(),
            session: session_id(id),
            source: source.into(),
            message: None,
            target: Some(target),
        };
        if Request::Fork(wish.clone()).validate().is_err() {
            return Err(No("invalid_argument", Some(INVALID_COPY.into())).into());
        }
        Ok(wish)
    }

    /// The session in which a sent change goes on.
    pub fn continuation(session: &str, operation: &str) -> Result<String> {
        handoff::destination(session, operation)
    }
}
