//! CLI adapter. Both the binary and tests use the same HTTP client.
use clap::{Parser, Subcommand};
use service::{MAX_RESPONSE, PATH, generated::*};
use std::{net::SocketAddr, time::Duration};

#[derive(Parser)]
#[command(
    about = "Use an in-memory service fixture. Choose a unique operation ID for each change."
)]
pub struct Cli {
    /// Loopback address printed by the fixture, including port.
    #[arg(long)]
    endpoint: SocketAddr,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Register a session on the configured fixture provider.
    Create {
        operation: Id,
        session: Id,
        provider: Id,
        #[arg(allow_hyphen_values = true)]
        first: Option<Body>,
    },
    /// Submit text once. Its operation ID identifies the prompt in history.
    Prompt {
        operation: Id,
        session: Id,
        #[arg(allow_hyphen_values = true)]
        text: Body,
    },
    /// Stop the specified pending prompt and keep its text.
    Stop {
        operation: Id,
        session: Id,
        prompt: Id,
    },
    /// Answer a pending request with one of its advertised options.
    Approve {
        operation: Id,
        session: Id,
        request: Id,
        option: Id,
        epoch: Count,
        sequence: Count,
    },
    /// Check a start or write by its original attempt ID without repeating it.
    Lookup { session: Id, operation: Id },
    /// Show sessions and their start status.
    List,
    /// Show every accepted prompt and its current state.
    History { session: Id },
    /// Show outstanding or kept items and their reasons.
    Reasons { session: Id },
}

impl From<Action> for Request {
    fn from(action: Action) -> Self {
        match action {
            Action::Create {
                operation,
                session,
                provider,
                first,
            } => Self::Create(Create {
                tag: CreateTag::Create,
                operation,
                session,
                provider,
                first,
            }),
            Action::Prompt {
                operation,
                session,
                text,
            } => Self::Prompt(Prompt {
                tag: PromptTag::Prompt,
                operation,
                session,
                text,
            }),
            Action::Stop {
                operation,
                session,
                prompt,
            } => Self::Stop(Stop {
                tag: StopTag::Stop,
                operation,
                session,
                prompt,
            }),
            Action::Approve {
                operation,
                session,
                request,
                option,
                epoch,
                sequence,
            } => Self::Approve(Approve {
                tag: ApproveTag::Approve,
                operation,
                session,
                request,
                option,
                epoch,
                sequence,
            }),
            Action::Lookup { session, operation } => Self::Lookup(Lookup {
                tag: LookupTag::Lookup,
                session,
                operation,
            }),
            Action::List => Self::ListSessions(ListSessions { tag: ListTag::List }),
            Action::History { session } => Self::History(History {
                tag: HistoryTag::History,
                session,
            }),
            Action::Reasons { session } => Self::Reasons(Reasons {
                tag: ReasonsTag::Reasons,
                session,
            }),
        }
    }
}

impl Cli {
    pub async fn execute(self) -> Result<Response, String> {
        let request = Request::from(self.action);
        if !self.endpoint.ip().is_loopback() {
            return Err("the fixture requires a loopback endpoint".into());
        }
        if let Err(problem) = request.validate() {
            return Ok(Response::Problem(problem));
        }
        send(self.endpoint, &request).await.map_err(|error| {
            match request.key() {
                Some((operation, session)) if matches!(request,Request::Create(_)) => format!("start unknown: {error}. Use lookup {session} {operation}. No retry."),
                Some((operation, session)) => format!("outcome unknown for {operation}: {error}. Inspect list or history {session} before acting. No retry."),
                None => format!("read failed: {error}"),
            }
        })
    }
}

async fn send(
    endpoint: SocketAddr,
    request: &Request,
) -> Result<Response, Box<dyn std::error::Error>> {
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(10))
        .build()?
        .post(format!("http://{endpoint}{PATH}"))
        .header("content-type", "application/json")
        .body(serde_json::to_vec(request)?)
        .send()
        .await?;
    let status = response.status();
    if status != reqwest::StatusCode::OK && !status.is_client_error() {
        return Err(format!("unexpected HTTP status {status}").into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > MAX_RESPONSE - bytes.len() {
            return Err("response exceeds size limit".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let reply: Response = serde_json::from_slice(&bytes)?;
    if !reply.matches_request(request)
        || status.is_client_error() != matches!(reply, Response::Problem(_))
    {
        return Err("response does not match request".into());
    }
    Ok(reply)
}
