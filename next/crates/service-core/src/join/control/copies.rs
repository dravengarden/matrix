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
                tree: None,
                linked: None,
                inherit: None,
                model: options.model.clone(),
                effort: options.effort.clone(),
            }),
        })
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
            tree: None,
            inherit,
            model,
            effort,
        };
        Ok((target, machine.into()))
    }

    /// The worktree with which the copy begins. By itself it is the one of the
    /// source where that can be: with all its changes while nobody works
    /// there, else as it was committed.
    pub fn wanted_tree(
        &self,
        source: &str,
        (target, machine): (&ForkTarget, &str),
        (copy, uncommitted): (Option<bool>, Option<bool>),
    ) -> Result<Option<CopiedTree>> {
        if copy == Some(false) {
            return Ok(None);
        }
        let service = self.lane(source)?;
        let (project, place) = self.place_of(source)?;
        let same = project.is_some()
            && project == target.project
            && place == machine
            && service.execution.is_none();
        let (_, state) = service.latest(source)?;
        let cursor = &state["cursor"];
        let background = service.background_work(source)?;
        let (ready, rest) = self.db.read_with(|tx| {
            Ok((
                calls::managed::ready_tree(tx, source)?.is_some(),
                service.check_rest(tx, source, cursor).is_ok(),
            ))
        })?;
        if !same || !ready {
            ensure!(
                copy.is_none(),
                if same {
                    fork::NO_TREE
                } else {
                    fork::OTHER_TREE
                }
            );
            return Ok(None);
        }
        let rest = rest && !background && cursor["queue"].as_array().is_none_or(Vec::is_empty);
        ensure!(rest || uncommitted != Some(true), fork::BUSY_TREE);
        Ok(Some(if rest && uncommitted != Some(false) {
            CopiedTree::Whole
        } else {
            CopiedTree::Committed
        }))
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

    /// The one message that waits there, as the draft with which the new agent
    /// begins. It is in the queue, a draft or sent, never two of them. A
    /// repeat finds the draft that an earlier try left.
    pub async fn first_from_queue(
        &self,
        session: &str,
        id: &str,
        prompt: &str,
        (order, said): (&Order, Option<&str>),
    ) -> Result<(String, DraftMark)> {
        let service = self.lane(session)?;
        service.certain(session)?;
        let (owner, _) = self.person_caller(order)?;
        let (_, state) = service.latest(session)?;
        let queue: Vec<String> = serde_json::from_value(state["cursor"]["queue"].clone())?;
        let waits = queue.iter().any(|waiting| waiting == prompt);
        ensure!(
            queue.len() == usize::from(waits),
            "not accepted: other messages wait here too; queue.to_draft keeps them, and drafts go along"
        );
        let (text, content) = if waits {
            let name = command(prompt);
            let body = service
                .prompt_body(session, &name, &service.message(session, &name)?)?
                .context("missing prompt")?;
            (body.text, body.content)
        } else {
            let draft = service.draft_now(&owner, session, prompt).map_err(|_| {
                anyhow::anyhow!("not accepted: That queued message is no longer in the queue")
            })?;
            (draft.text, draft.content)
        };
        ensure!(
            said.is_none_or(|said| said == text),
            "not accepted: That queued message changed before sending; refresh and try again"
        );
        ensure!(
            content.is_none_or(|parts| parts.is_empty()),
            "not accepted: a message with attachments cannot begin the new agent; queue.to_draft keeps it, and drafts go along"
        );
        if waits {
            self.db
                .read_with(|tx| service.check_rest(tx, session, &state["cursor"]))?;
            let step = Order::helping(order.caller.clone(), &order.operation);
            self.withdraw_now(session, &format!("{id}-taken"), &step, prompt, true)
                .await?;
        }
        let draft = service.draft_now(&owner, session, prompt)?;
        let mark = DraftMark {
            id: draft.id,
            revision: draft.revision,
        };
        Ok((draft.text, mark))
    }

    pub fn waiting_messages(&self, session: &str) -> Result<usize> {
        let (_, state) = self.latest(session)?;
        Ok(state["cursor"]["queue"].as_array().map_or(0, Vec::len))
    }

    /// The session in which a sent change goes on.
    pub fn continuation(session: &str, operation: &str) -> Result<String> {
        handoff::destination(session, operation)
    }
}
