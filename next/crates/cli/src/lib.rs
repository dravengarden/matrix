//! CLI adapter. Both the binary and tests use the same HTTP client.
pub mod legacy;
use clap::{Parser, Subcommand};
use service_wire::{MAX_RESPONSE, generated::*};
mod transport;
use std::{path::PathBuf, time::Duration};
use transport::{Destination, Endpoint};

/// A session ID of the old Matrix. Neither system knows those of the other,
/// so this is refused here and never sent anywhere.
pub fn of_the_old_system(arg: &str) -> bool {
    arg.strip_prefix("sess-").is_some_and(|id| {
        id.len() == 8
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

#[derive(Parser)]
#[command(
    about = "Use the session service. Choose a unique operation ID for each change.",
    after_help = "Also available: matrix session, call, calls, review, codex. Use each command with --help."
)]
pub struct Cli {
    /// HTTPS origin, or a bare loopback address for the local fixture.
    #[arg(long)]
    endpoint: Endpoint,
    /// Path to a private, user-owned file containing one bearer credential.
    #[arg(long)]
    credential_file: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Register a session on the configured provider.
    Create {
        operation: Id,
        session: Id,
        provider: Id,
        #[arg(long)]
        project: Option<Id>,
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
    /// Leave the exact held input in history without evaluating it. Person only.
    Dismiss {
        operation: Id,
        session: Id,
        input_id: Detail,
    },
    /// Evaluate the exact held input again after a fix. Only a person may do this.
    Reevaluate {
        operation: Id,
        session: Id,
        input_id: Detail,
    },
    /// End the exact worker of an unresolved start or prompt.
    EndWorker {
        operation: Id,
        session: Id,
        attempt_id: Id,
    },
    /// Resume a stopped queue as a person.
    Resume { operation: Id, session: Id },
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
        /// JSON object with the answers of a form. Only together with accept.
        #[arg(long)]
        answer: Option<String>,
    },
    /// Check a start or write by its original attempt ID without repeating it.
    Lookup { session: Id, operation: Id },
    /// Show sessions and their start status.
    List {
        #[arg(long)]
        after: Option<Count>,
    },
    /// Show every accepted prompt and its current state.
    History {
        session: Id,
        #[arg(long)]
        after: Option<Count>,
    },
    /// Read the full answer using its history reference and the next character offset.
    Reply {
        session: Id,
        reference: Detail,
        #[arg(default_value_t = 0)]
        offset: Count,
    },
    /// Follow one accepted prompt until it ends. A timeout never sends a command.
    Wait {
        session: Id,
        prompt: Id,
        #[arg(long, default_value_t=300, value_parser=clap::value_parser!(u64).range(1..=86400))]
        seconds: u64,
    },
    /// Show outstanding or kept items and their reasons.
    Reasons {
        session: Id,
        #[arg(long)]
        after: Option<Count>,
    },
}

impl From<Action> for Request {
    fn from(action: Action) -> Self {
        match action {
            Action::Create {
                operation,
                session,
                provider,
                project,
                first,
            } => Self::Create(Create {
                title: None,
                sources: None,
                agent: None,
                tag: CreateTag::Create,
                model: None,
                effort: None,
                mode: None,
                operation,
                session,
                provider,
                project,
                first,
            }),
            Action::Prompt {
                operation,
                session,
                text,
            } => Self::Prompt(Prompt {
                content: None,
                tag: PromptTag::Prompt,
                after_stop: None,
                front: None,
                wrap: None,
                held: None,
                pause_mark: None,
                own_holds: None,
                draft: None,
                operation,
                session,
                text,
            }),
            Action::EndWorker {
                operation,
                session,
                attempt_id,
            } => Self::EndWorker(EndWorker {
                tag: EndWorkerTag::EndWorker,
                operation,
                session,
                attempt_id,
            }),
            Action::Resume { operation, session } => Self::Resume(Resume {
                tag: ResumeTag::Resume,
                pause_mark: None,
                operation,
                session,
            }),
            Action::Stop {
                operation,
                session,
                prompt,
            } => Self::Stop(Stop {
                tag: StopTag::Stop,
                turn_only: None,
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
                answer,
            } => Self::Approve(Approve {
                tag: ApproveTag::Approve,
                operation,
                session,
                request,
                option,
                epoch,
                sequence,
                answer,
                // The caller names epoch and sequence itself, which is exact.
                position: None,
            }),
            Action::Lookup { session, operation } => Self::Lookup(Lookup {
                tag: LookupTag::Lookup,
                session,
                operation,
            }),
            Action::Reply {
                session,
                reference,
                offset,
            } => Self::ReadReply(ReadReply {
                tag: ReplyTag::Reply,
                session,
                reference,
                offset,
            }),
            Action::Dismiss {
                operation,
                session,
                input_id,
            } => Self::Dismiss(Dismiss {
                tag: DismissTag::Dismiss,
                operation,
                session,
                input_id,
            }),
            Action::Reevaluate {
                operation,
                session,
                input_id,
            } => Self::Reevaluate(Reevaluate {
                tag: ReevaluateTag::Reevaluate,
                operation,
                session,
                input_id,
            }),
            Action::List { after } => Self::ListSessions(ListSessions {
                after: after.map(|position| PageCursor { position }),
                tag: ListTag::List,
            }),
            Action::History { session, after } => Self::History(History {
                tag: HistoryTag::History,
                session,
                after: after.map(|position| PageCursor { position }),
            }),
            Action::Wait { session, .. } => Self::History(History {
                after: None,
                tag: HistoryTag::History,
                session,
            }),
            Action::Reasons { session, after } => Self::Reasons(Reasons {
                after: after.map(|position| PageCursor { position }),
                tag: ReasonsTag::Reasons,
                session,
            }),
        }
    }
}

impl Cli {
    pub async fn output(self) -> Result<(u8, serde_json::Value), String> {
        let Action::Wait {
            session,
            prompt,
            seconds,
        } = self.action
        else {
            let reply = self.execute().await?;
            return Ok((
                u8::from(matches!(reply, Response::Problem(_))),
                serde_json::json!(reply),
            ));
        };
        let deadline = clock::Instant::now() + Duration::from_secs(seconds);
        let mut after = None;
        loop {
            let read = Self {
                endpoint: self.endpoint.clone(),
                credential_file: self.credential_file.clone(),
                action: Action::History {
                    after,
                    session: session.clone(),
                },
            };
            let reply = clock::timeout_at(deadline, read.execute()).await;
            let Ok(reply) = reply else {
                return Ok((
                    3,
                    serde_json::json!({"tag":"timeout","session":session,"prompt":prompt}),
                ));
            };
            let reply = reply?;
            let Response::RecordPage(page) = reply else {
                return Ok((1, serde_json::json!(reply)));
            };
            let Some(item) = page.items.iter().find(|item| item.prompt == prompt) else {
                after = Some(
                    page.next
                        .map(|cursor| cursor.position)
                        .filter(|n| *n > after.unwrap_or(0))
                        .ok_or("prompt absent from history")?,
                );
                continue;
            };
            match &item.state {
                Visible::Delivered(_) => return Ok((0, serde_json::json!(item))),
                Visible::Held(_) | Visible::Unknown(_) => return Ok((3, serde_json::json!(item))),
                Visible::Ended(_) | Visible::Kept(_) => return Ok((2, serde_json::json!(item))),
                Visible::Waiting(w)
                    if matches!(w.reason, Wait::Unknown(_) | Wait::Unavailable(_)) =>
                {
                    return Ok((3, serde_json::json!(item)));
                }
                Visible::Running(_) | Visible::Sending(_) | Visible::Waiting(_) => {
                    clock::sleep_until(deadline.min(clock::Instant::now() + Duration::from_secs(1)))
                        .await
                }
            }
            if clock::Instant::now() >= deadline {
                return Ok((3, serde_json::json!(item)));
            }
        }
    }

    pub async fn execute(self) -> Result<Response, String> {
        let request = Request::from(self.action);
        let destination = self.endpoint.prepare(self.credential_file.as_deref())?;
        if let Err(problem) = request.validate() {
            return Ok(Response::Problem(problem));
        }
        send(&destination, &request).await.map_err(|_| {
            let error="no verified service reply";
            match request.key() {
                Some((operation, session)) if matches!(request,Request::Create(_)) => format!("start unknown: {error}. Use lookup {session} {operation}. No retry."),
                Some((operation, session)) => format!("outcome unknown for {operation}: {error}. Inspect list or history {session} before acting. No retry."),
                None => format!("read failed: {error}"),
            }
        })
    }
}

/// A whole exchange takes no longer.
const LIMIT: Duration = Duration::from_secs(10);

async fn send(
    destination: &Destination,
    request: &Request,
) -> Result<Response, Box<dyn std::error::Error>> {
    let client = net::client(None)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()?;
    let body = serde_json::to_vec(request)?;
    let mut delays = [50, 150].into_iter();
    loop {
        let asked = clock::Instant::now();
        let sent = destination
            .post(&client)
            .header("content-type", "application/json")
            .body(body.clone())
            .send();
        let mut response = clock::timeout_at(asked + LIMIT, sent).await??;
        let status = response.status();
        let refused =
            status.is_client_error() || status == reqwest::StatusCode::INSUFFICIENT_STORAGE;
        if status != reqwest::StatusCode::OK && !refused {
            return Err(format!("unexpected HTTP status {status}").into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = clock::timeout_at(asked + LIMIT, response.chunk()).await?? {
            if chunk.len() > MAX_RESPONSE - bytes.len() {
                return Err("response exceeds size limit".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let reply: Response = serde_json::from_slice(&bytes)?;
        if destination.reflected(&serde_json::to_vec(&reply)?)
            || !reply.matches_request(request)
            || refused != matches!(reply, Response::Problem(_))
        {
            return Err("response does not match request".into());
        }
        if status == reqwest::StatusCode::CONFLICT
            && matches!(request, Request::Prompt(_) | Request::Resume(_))
            && let Response::Problem(problem) = &reply
            && problem.field == "operation"
            && problem.value.is_empty()
            && matches!(
                problem.rule.as_str(),
                "not accepted: session busy, retry with the same operation ID"
                    | "not accepted: session changed, retry with the same operation ID"
            )
            && let Some(delay) = delays.next()
        {
            clock::sleep(Duration::from_millis(delay)).await;
            continue;
        }
        return Ok(reply);
    }
}
