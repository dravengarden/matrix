//! Public HTTP contract shared by the transport and its clients.
pub mod generated;
use generated::*;

#[cfg(feature = "server")]
pub mod fake;
#[cfg(feature = "server")]
pub mod http;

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

impl Request {
    pub fn key(&self) -> Option<(&str, &str)> {
        match self {
            Self::Create(x) => Some((&x.operation, &x.session)),
            Self::Prompt(x) => Some((&x.operation, &x.session)),
            Self::Stop(x) => Some((&x.operation, &x.session)),
            Self::Approve(x) => Some((&x.operation, &x.session)),
            Self::ListSessions(_) | Self::History(_) | Self::Reasons(_) => None,
        }
    }

    pub fn validate(&self) -> Result<(), Problem> {
        if let Some((op, session)) = self.key() {
            id("operation", op)?;
            id("session", session)?;
        }
        match self {
            Self::Create(x) => id("provider", &x.provider),
            Self::Prompt(x) if x.text.trim().is_empty() || x.text.chars().count() > 8192 => {
                Err(problem(
                    "text",
                    "nonblank, at most 8192 characters",
                    &format!("{} bytes", x.text.len()),
                ))
            }
            Self::Stop(x) => id("prompt", &x.prompt),
            Self::Approve(x) => {
                id("request", &x.request)?;
                id("option", &x.option)
            }
            Self::History(x) => id("session", &x.session),
            Self::Reasons(x) => id("session", &x.session),
            Self::ListSessions(_) | Self::Prompt(_) => Ok(()),
        }
    }
}

fn valid_summary(s: &Summary) -> bool {
    id("session", &s.session).is_ok()
        && id("provider", &s.provider).is_ok()
        && match &s.start {
            Start::Ready(_) => true,
            Start::Unknown(x) => valid_detail(&x.link),
        }
}

fn valid_detail(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 512
}

fn valid_item(item: &Entry) -> bool {
    id("prompt", &item.prompt).is_ok()
        && item.text.chars().count() <= 8192
        && !item.text.trim().is_empty()
        && match &item.state {
            Visible::Delivered(x) => x.reply.chars().count() <= 8192,
            Visible::Kept(x) => valid_detail(&x.reason),
            Visible::Waiting(x) => match &x.reason {
                Wait::Queued(_) => true,
                Wait::Unknown(y) => valid_detail(&y.link),
                Wait::Approval(y) => {
                    id("request", &y.request).is_ok()
                        && (1..=16).contains(&y.options.len())
                        && y.options.iter().all(|o| id("option", o).is_ok())
                }
            },
        }
}

impl Response {
    /// Reject unrelated receipts and multiple states for a single prompt.
    pub fn matches_request(&self, request: &Request) -> bool {
        let mut seen = std::collections::HashSet::new();
        match self {
            Self::Accepted(x) => {
                request.key() == Some((&x.operation, &x.session))
                    && match (&x.start, request) {
                        (Some(Start::Ready(_)), Request::Create(_)) => true,
                        (Some(Start::Unknown(u)), Request::Create(_)) => valid_detail(&u.link),
                        (None, Request::Create(_)) | (Some(_), _) => false,
                        (None, _) => true,
                    }
            }
            Self::Problem(x) => {
                valid_detail(&x.field) && valid_detail(&x.rule) && x.value.chars().count() <= 512
            }
            Self::Listing(x) => {
                matches!(request, Request::ListSessions(_))
                    && x.sessions.len() <= 64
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
                session == &x.summary.session
                    && valid_summary(&x.summary)
                    && x.items.len() <= 32
                    && x.items
                        .iter()
                        .all(|item| valid_item(item) && seen.insert(&item.prompt))
            }
        }
    }
}
