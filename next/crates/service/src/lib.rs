//! Public HTTP contract shared by the transport and its clients.
mod account_client;
#[cfg(any(test, not(feature = "server")))]
mod client_form;
#[cfg(feature = "server")]
pub mod execution;
pub mod generated;
#[path = "../preferences/src/generated.rs"]
#[allow(dead_code)]
mod preferences;
pub use account_client::account;
pub use account_client::generated as account_contract;
use generated::*;

#[cfg(feature = "server")]
pub mod fake;
#[cfg(feature = "server")]
pub mod host;
#[cfg(feature = "server")]
pub mod http;
#[cfg(feature = "server")]
pub mod join;
#[cfg(feature = "server")]
mod presentation;

pub const PATH: &str = "/v1/commands";
pub const MAX_RESPONSE: usize = 4 * 1024 * 1024;

pub fn problem(field: &str, rule: &str, value: &str) -> Problem {
    Problem {
        tag: ErrorTag::Error,
        field: field.into(),
        rule: rule.into(),
        value: value.chars().take(120).collect(),
    }
}

fn id(field: &str, value: &str) -> Result<(), Problem> {
    if value.len() <= 128
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
    {
        Ok(())
    } else {
        Err(problem(
            field,
            "1..128 ASCII letters, digits or _ . : - starting with a letter or digit",
            value,
        ))
    }
}

fn ids(field: &str, values: &[Id]) -> Result<(), Problem> {
    if values.len() > 128 {
        return Err(problem(field, "queue too long", ""));
    }
    values.iter().try_for_each(|value| id(field, value))
}

const MAX_COUNT: u64 = 9_007_199_254_740_991;

fn text(field: &str, value: &str) -> Result<(), Problem> {
    if value.trim().is_empty() || value.chars().count() > 8192 {
        return Err(problem(
            field,
            "nonblank, at most 8192 characters",
            &format!("{} bytes", value.len()),
        ));
    }
    Ok(())
}

fn prompt_text(value: &str, content: Option<&Attachments>) -> Result<(), Problem> {
    if value.len() > 262144
        || (value.trim().is_empty() && content.is_none_or(Vec::is_empty))
        || content
            .is_some_and(|c| c.is_empty() || c.len() > 8 || c.iter().any(|p| p.digest.len() != 64))
    {
        return Err(problem(
            "text",
            "expected prompt up to 256 KiB or valid attachments",
            "",
        ));
    }
    Ok(())
}
fn validate_title(title: &str) -> Result<(), Problem> {
    if title.trim() == title && !title.contains(char::is_control) {
        Ok(())
    } else {
        Err(problem("title", "expected one trimmed line", ""))
    }
}

fn draft_mark(mark: Option<&DraftMark>) -> Result<(), Problem> {
    let Some(mark) = mark else { return Ok(()) };
    id("draft", &mark.id)?;
    if mark.revision > MAX_COUNT {
        return Err(problem("draft", "expected a safe integer", ""));
    }
    Ok(())
}
impl Request {
    fn edited_order(&self, mut order: Vec<Id>) -> Option<Vec<Id>> {
        match self {
            Self::Withdraw(x) => {
                order.remove(order.iter().position(|id| id == &x.prompt)?);
            }
            Self::Replace(x) if order.contains(&x.prompt) => {}
            Self::SendNow(x) => {
                let at = order.iter().position(|id| id == &x.prompt)?;
                order[..=at].rotate_right(1);
            }
            Self::Clear(x) if !order.is_empty() && order == x.expected => order.clear(),
            Self::Reorder(x) if order == x.expected => {
                order.sort_unstable();
                let mut sorted = x.prompts.clone();
                sorted.sort_unstable();
                if order != sorted {
                    return None;
                }
                return Some(x.prompts.clone());
            }
            _ => return None,
        }
        Some(order)
    }

    /// Answered with a stored receipt, without the session's Pack.
    pub(crate) fn is_stored(&self) -> bool {
        matches!(
            self,
            Self::Mute(_)
                | Self::Hibernate(_)
                | Self::ClearConversation(_)
                | Self::SaveDraft(_)
                | Self::DropDraft(_)
                | Self::Pause(_)
                | Self::Trash(_)
                | Self::Restore(_)
                | Self::RestoreShown(_)
                | Self::Rename(_)
                | Self::SetOption(_)
        )
    }

    pub fn key(&self) -> Option<(&str, &str)> {
        match self {
            Self::Close(x) => Some((&x.operation, &x.session)),
            Self::Mute(x) => Some((&x.operation, &x.session)),
            Self::Hibernate(x) => Some((&x.operation, &x.session)),
            Self::ClearConversation(x) => Some((&x.operation, &x.session)),
            Self::SaveDraft(x) => Some((&x.operation, &x.session)),
            Self::DropDraft(x) => Some((&x.operation, &x.session)),
            Self::SendNow(x) => Some((&x.operation, &x.session)),
            Self::Clear(x) => Some((&x.operation, &x.session)),
            Self::Pause(x) => Some((&x.operation, &x.session)),
            Self::Trash(x) => Some((&x.operation, &x.session)),
            Self::Restore(x) => Some((&x.operation, &x.session)),
            Self::RestoreShown(x) => Some((&x.operation, &x.session)),
            Self::Rename(x) => Some((&x.operation, &x.session)),
            Self::SetOption(x) => Some((&x.operation, &x.session)),
            Self::Create(x) => Some((&x.operation, &x.session)),
            Self::Fork(x) => Some((&x.operation, &x.session)),
            Self::Prompt(x) => Some((&x.operation, &x.session)),
            Self::Dismiss(x) => Some((&x.operation, &x.session)),
            Self::Reevaluate(x) => Some((&x.operation, &x.session)),
            Self::EndAnyway(x) => Some((&x.operation, &x.session)),
            Self::EndWorker(x) => Some((&x.operation, &x.session)),
            Self::Resume(x) => Some((&x.operation, &x.session)),
            Self::Reorder(x) => Some((&x.operation, &x.session)),
            Self::Replace(x) => Some((&x.operation, &x.session)),
            Self::Withdraw(x) => Some((&x.operation, &x.session)),
            Self::Steer(x) => Some((&x.operation, &x.session)),
            Self::Stop(x) => Some((&x.operation, &x.session)),
            Self::Approve(x) => Some((&x.operation, &x.session)),
            Self::Info(_)
            | Self::Drafts(_)
            | Self::ReadReply(_)
            | Self::Lookup(_)
            | Self::ListSessions(_)
            | Self::History(_)
            | Self::Reasons(_) => None,
        }
    }

    pub fn validate(&self) -> Result<(), Problem> {
        if let Some((op, session)) = self.key() {
            id("operation", op)?;
            id("session", session)?;
        }
        match self {
            Self::Create(x) => {
                id("provider", &x.provider)?;
                if let Some(title) = &x.title {
                    validate_title(title)?;
                }
                if let Some(project) = &x.project {
                    id("project", project)?;
                }
                if let Some(first) = &x.first {
                    prompt_text(first, None)?;
                }
                Ok(())
            }
            Self::Prompt(x) => {
                draft_mark(x.draft.as_ref())?;
                prompt_text(&x.text, x.content.as_ref())
            }
            Self::SaveDraft(x) => {
                draft_mark(x.draft.as_ref())?;
                prompt_text(&x.text, x.content.as_ref())
            }
            Self::Fork(x) => id("source", &x.source),
            Self::DropDraft(x) => draft_mark(Some(&x.draft)),
            Self::Drafts(x) => id("session", &x.session),
            Self::Reevaluate(Reevaluate { input_id, .. })
            | Self::Dismiss(Dismiss { input_id, .. }) => {
                if valid_detail(input_id) {
                    Ok(())
                } else {
                    Err(problem("input_id", "expected held input", ""))
                }
            }
            Self::EndAnyway(x) => id("end_id", &x.end_id),
            Self::EndWorker(x) => id("attempt_id", &x.attempt_id),
            Self::Rename(x) => validate_title(&x.title),
            Self::SetOption(x) => id("option", &x.option),
            Self::Resume(_) => Ok(()),
            Self::Withdraw(x) => id("prompt", &x.prompt),
            Self::SendNow(x) => id("prompt", &x.prompt),
            Self::Clear(x) => ids("expected", &x.expected),
            Self::Replace(x) => {
                id("prompt", &x.prompt)?;
                text("text", &x.text)
            }
            Self::Reorder(x) => {
                ids("expected", &x.expected)?;
                ids("prompts", &x.prompts)
            }
            Self::Steer(x) => {
                id("prompt", &x.prompt)?;
                text("text", &x.text)
            }
            Self::Stop(x) => id("prompt", &x.prompt),
            Self::Approve(x) => {
                for (field, count) in [("epoch", x.epoch), ("sequence", x.sequence)] {
                    if count > MAX_COUNT {
                        return Err(problem(
                            field,
                            "expected a safe integer",
                            &count.to_string(),
                        ));
                    }
                }
                id("request", &x.request)?;
                id("option", &x.option)?;
                if let Some(answer) = &x.answer {
                    text("answer", answer)?;
                    #[cfg(not(feature = "server"))]
                    client_form::validate(&x.option, answer)?;
                    #[cfg(feature = "server")]
                    crate::join::form::validate(&x.option, answer)?;
                }
                Ok(())
            }
            Self::Close(_) => Ok(()),
            Self::Lookup(x) => {
                id("session", &x.session)?;
                id("operation", &x.operation)
            }
            Self::ReadReply(q) => {
                id("session", &q.session)?;
                if q.offset > MAX_COUNT || !valid_detail(&q.reference) {
                    return Err(problem(
                        "reference",
                        "invalid reply reference or offset",
                        "",
                    ));
                }
                Ok(())
            }
            Self::Info(x) => id("session", &x.session),
            Self::History(x) => id("session", &x.session),
            Self::Reasons(x) => id("session", &x.session),
            Self::ListSessions(_)
            | Self::Mute(_)
            | Self::Hibernate(_)
            | Self::ClearConversation(_)
            | Self::Pause(_)
            | Self::Trash(_)
            | Self::Restore(_)
            | Self::RestoreShown(_) => Ok(()),
        }
    }
}

fn valid_summary(s: &Summary) -> bool {
    id("session", &s.session).is_ok()
        && id("provider", &s.provider).is_ok()
        && s.project
            .as_deref()
            .is_none_or(|p| id("project", p).is_ok())
        && match &s.start {
            Start::Ready(_) => true,
            Start::Starting(x) => id("attempt", &x.attempt_id).is_ok() && valid_detail(&x.reason),
            Start::Held(x) => valid_detail(&x.reason),
            Start::Refused(x) => valid_detail(&x.reason),
            Start::Pending(x) => valid_detail(&x.reason),
            Start::Unknown(x) => valid_unknown(x, &s.session),
        }
}

fn valid_detail(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 512
}

fn valid_unknown(value: &Unknown, session: &str) -> bool {
    value.reason.as_deref().is_none_or(valid_detail)
        && id("attempt", &value.attempt_id).is_ok()
        && value.link == format!("/sessions/{session}")
}

fn valid_approval(y: &Approval) -> bool {
    id("request", &y.request).is_ok()
        && y.epoch <= MAX_COUNT
        && y.sequence <= MAX_COUNT
        && text("question", &y.question).is_ok()
        && (1..=16).contains(&y.options.len())
        && y.options.iter().all(|o| id("option", o).is_ok())
}

fn valid_item(item: &Entry, session: &str) -> bool {
    id("prompt", &item.prompt).is_ok()
        && prompt_text(&item.text, item.content.as_ref()).is_ok()
        && match &item.state {
            Visible::Delivered(x) => {
                x.reply.chars().count() <= 8192 && x.reference.as_deref().is_none_or(valid_detail)
            }
            Visible::Unknown(x) => valid_unknown(x, session),
            Visible::Held(x) => valid_detail(&x.reason),
            Visible::Ended(x) => valid_detail(&x.reason),
            Visible::Running(x) => x.approval.as_ref().is_none_or(valid_approval),
            Visible::Sending(x) => id("attempt", &x.attempt_id).is_ok(),
            Visible::Kept(x) => valid_detail(&x.reason),
            Visible::Waiting(x) => match &x.reason {
                Wait::Queued(_) => true,
                Wait::Unavailable(u) => valid_detail(&u.reason),
                Wait::Unknown(y) => valid_unknown(y, session),
                Wait::Approval(y) => valid_approval(y),
            },
        }
}

impl Response {
    /// Reject unrelated receipts and multiple states for a single prompt.
    pub fn matches_request(&self, request: &Request) -> bool {
        let mut seen = std::collections::HashSet::new();
        match self {
            Self::Closed(x) => {
                matches!(request, Request::Close(_))
                    && request.key() == Some((&x.operation, &x.session))
            }
            Self::Stored(x) => {
                request.is_stored() && request.key() == Some((&x.operation, &x.session))
            }
            Self::SessionInfo(x) => matches!(request, Request::Info(q) if x.session == q.session),
            Self::DraftPage(x) => {
                matches!(request, Request::Drafts(q) if x.session == q.session)
                    && x.items.len() <= 32
                    && x.items.iter().all(|d| {
                        id("draft", &d.id).is_ok()
                            && prompt_text(&d.text, d.content.as_ref()).is_ok()
                            && seen.insert(&d.id)
                    })
            }
            Self::ReplyPage(x) => {
                matches!(request, Request::ReadReply(q) if x.session==q.session && x.reference==q.reference && x.offset==q.offset && !x.text.is_empty() && x.text.chars().count()<=8192 && (x.next==0 || x.next<=MAX_COUNT && Some(x.next)==q.offset.checked_add(x.text.chars().count() as u64)))
            }
            Self::Accepted(x) => {
                if request.is_stored() {
                    return false;
                }
                request.key() == Some((&x.operation, &x.session))
                    && match (&x.start, request) {
                        // Provider and project are those of the source.
                        (Some(_), Request::Fork(_)) => true,
                        (Some(start), Request::Create(q)) => valid_summary(&Summary {
                            trash_root: None,
                            trash_kept: None,
                            trash_kept_reason: None,
                            trash_version: None,
                            trash_waited_ms: None,
                            trash_content: None,
                            login_scope: None,
                            update: None,
                            agent: None,
                            automatic: None,
                            memory_notice: None,
                            parent: None,
                            call: None,
                            calls_open: None,
                            steer: None,
                            wrap: None,
                            options: None,
                            mode: None,
                            trashed_ms: None,
                            files: None,
                            tree: None,
                            folder: None,
                            changes: None,
                            pulls: None,
                            extensions: None,
                            repository: None,
                            worktree: None,
                            calls: None,
                            commands: None,
                            muted: None,
                            paused: None,
                            drafts: None,
                            policy_revision: None,
                            clear: None,
                            again: None,
                            holds: None,
                            forked: None,
                            fork_account: None,
                            handoff_version: None,
                            continued_from: None,
                            handoff_resumed: None,
                            title: String::new(),
                            created_ms: 0,
                            changed_ms: 0,
                            last: 0,
                            activity: Activity::Idle,
                            approvals: 0,
                            questions: 0,
                            queued: 0,
                            context: None,
                            project: q.project.clone(),
                            worker: None,
                            issue: None,
                            session: q.session.clone(),
                            provider: q.provider.clone(),
                            start: start.clone(),
                        }),
                        (None, Request::Create(_) | Request::Fork(_)) | (Some(_), _) => false,
                        (None, _) => true,
                    }
            }
            Self::Problem(x) => {
                valid_detail(&x.field) && valid_detail(&x.rule) && x.value.chars().count() <= 512
            }
            Self::LookupResult(x) => matches!(request, Request::Lookup(q)
                if x.operation == q.operation && valid_page(&x.record,&q.session)),
            Self::Listing(x) => {
                matches!(request, Request::ListSessions(_))
                    && x.sessions.len() <= 200
                    && x.sessions
                        .iter()
                        .all(|s| valid_summary(s) && seen.insert(&s.session))
            }
            Self::RecordPage(x) => {
                let session = match request {
                    Request::History(h) => &h.session,
                    Request::Reasons(r) => &r.session,
                    _ => return false,
                };
                valid_page(x, session)
            }
        }
    }
}
fn valid_page(x: &RecordPage, session: &str) -> bool {
    let mut seen = std::collections::HashSet::new();
    session == x.summary.session
        && valid_summary(&x.summary)
        && x.items.len() <= 32
        && x.items
            .iter()
            .all(|item| valid_item(item, session) && seen.insert(&item.prompt))
}
