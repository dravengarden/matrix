//! What `matrix session` does to a session. Each command is one control
//! operation of the session it runs in, so it has exactly the rights of that
//! session. Nothing falls back to the login of a person.
use super::{Reply, invoke, mint};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Toggle {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
#[value(rename_all = "snake_case")]
pub(super) enum Mode {
    Steer,
    ToolBoundary,
    NextTurn,
}

/// Names the operation to ask for again after an unclear answer.
#[derive(Args)]
pub(super) struct Named {
    #[arg(long)]
    operation: Option<String>,
}

#[derive(Subcommand)]
pub(super) enum Act {
    /// Start a session with a Provider, optionally in a project.
    New {
        provider: Option<String>,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long)]
        machine: Option<String>,
        #[arg(long)]
        runtime_machine: Option<String>,
        /// The account of the Provider.
        #[arg(long)]
        subscription: Option<String>,
        /// The folder; an empty text is the top level.
        #[arg(long)]
        dir: Option<String>,
        #[arg(long)]
        preset: Option<String>,
        #[command(flatten)]
        named: Named,
    },
    /// Print one session's record as JSON.
    Info { session: String },
    /// Update once the work ends, or keep a session on every future release.
    Update {
        session: String,
        #[arg(long)]
        when_idle: bool,
        #[arg(long, value_enum, required_unless_present = "when_idle")]
        auto: Option<Toggle>,
        #[command(flatten)]
        named: Named,
    },
    /// Rebuild a session's agent runtime on its current release.
    Reload {
        session: String,
        #[command(flatten)]
        named: Named,
    },
    /// Free an idle session's agent process and Machine slot.
    Hibernate {
        session: String,
        #[command(flatten)]
        named: Named,
    },
    /// Ask for the end of the running turn.
    Cancel {
        session: String,
        #[command(flatten)]
        named: Named,
    },
    /// Read the receipt of your message without sending it again.
    Delivery { session: String, operation: String },
    /// Show how messages are delivered, or choose it for a revision.
    QueuePolicy {
        session: String,
        #[arg(long, value_enum, requires = "revision")]
        mode: Option<Mode>,
        #[arg(long, requires = "mode")]
        revision: Option<u64>,
        #[command(flatten)]
        named: Named,
    },
    /// Clear the conversation context (destructive).
    Clear {
        session: String,
        #[arg(long, required = true)]
        yes: bool,
        #[command(flatten)]
        named: Named,
    },
    /// Change a session's title.
    Rename {
        session: String,
        title: String,
        #[command(flatten)]
        named: Named,
    },
    /// Delete a session and its transcript for good.
    Delete {
        session: String,
        #[arg(long, required = true)]
        yes: bool,
        #[command(flatten)]
        named: Named,
    },
}

fn read(name: &str, input: Value) -> (&'static str, Value, Option<Named>) {
    ("control.read", json!({"name":name,"input":input}), None)
}

fn write(name: &str, input: Value, named: Named) -> (&'static str, Value, Option<Named>) {
    let arguments = json!({"name":name,"input":input});
    ("control.apply", arguments, Some(named))
}

impl Act {
    fn asked(self) -> (&'static str, Value, Option<Named>) {
        match self {
            Self::New {
                provider,
                cwd,
                machine,
                runtime_machine,
                subscription,
                dir,
                preset,
                named,
            } => {
                let mut body = json!({"provider":provider,"cwd":cwd,"machine_id":machine,
                    "runtime_machine_id":runtime_machine,"provider_account_id":subscription,
                    "folder_id":dir,"preset":preset});
                if let Some(body) = body.as_object_mut() {
                    body.retain(|_, value| !value.is_null());
                }
                write("sessions.create", json!({"body":body}), named)
            }
            Self::Info { session } => ("sessions.info", json!({"session_id":session}), None),
            Self::Update {
                session,
                when_idle,
                auto,
                named,
            } => {
                let mut body = json!({});
                if when_idle {
                    body["when_idle"] = json!(true);
                }
                if let Some(auto) = auto {
                    body["enabled"] = json!(matches!(auto, Toggle::On));
                }
                let input = json!({"session_id":session,"body":body});
                write("sessions.update_policy", input, named)
            }
            Self::Reload { session, named } => {
                write("sessions.reload", json!({"session_id":session}), named)
            }
            Self::Hibernate { session, named } => {
                write("sessions.hibernate", json!({"session_id":session}), named)
            }
            Self::Cancel { session, named } => {
                write("sessions.cancel", json!({"session_id":session}), named)
            }
            Self::Delivery { session, operation } => read(
                "queue.delivery_receipt",
                json!({"session_id":session,"operation":operation}),
            ),
            Self::QueuePolicy {
                session,
                mode,
                revision,
                named,
            } => match mode.and_then(|mode| mode.to_possible_value()) {
                None => read("queue.options", json!({"session_id":session})),
                Some(mode) => write(
                    "queue.policy_set",
                    json!({"session_id":session,"mode":mode.get_name(),"revision":revision}),
                    named,
                ),
            },
            Self::Clear { session, named, .. } => {
                write("sessions.reset", json!({"session_id":session}), named)
            }
            Self::Rename {
                session,
                title,
                named,
            } => write(
                "sessions.rename",
                json!({"session_id":session,"title":title}),
                named,
            ),
            Self::Delete { session, named, .. } => {
                write("sessions.delete", json!({"session_id":session}), named)
            }
        }
    }

    pub(super) async fn run(self) -> Result<(u8, Value), String> {
        let (action, arguments, named) = self.asked();
        let Some(named) = named else {
            let answer = invoke(action, arguments, None).await?;
            return Ok((u8::from(answer["state"] != "ok"), answer));
        };
        let operation = named.operation.map_or_else(mint, Ok)?;
        eprintln!("operation: {operation}");
        let answer = settled(
            invoke(action, arguments, Some(&operation)).await?,
            &operation,
        )
        .await?;
        let done = answer["state"] == "ok" && answer["value"]["status"] == "accepted";
        Ok((u8::from(!done), answer))
    }
}

/// A new session can need longer than one answer. Only its receipt is read
/// again, for a minute. Nothing is asked for twice.
async fn settled(mut answer: Value, operation: &str) -> Reply {
    let deadline = clock::Instant::now() + Duration::from_secs(60);
    while answer["state"] == "ok"
        && answer["value"]["status"] == "pending"
        && clock::Instant::now() < deadline
    {
        clock::sleep(Duration::from_secs(1)).await;
        let receipt = json!({"domain":"control","operation":operation});
        answer = invoke("receipts.get", receipt, None).await?;
    }
    Ok(answer)
}
