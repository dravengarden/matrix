//! Sends the start that the actor of a command asked for, once. It prompts nobody.
use std::sync::Arc;

use anyhow::{Result, bail};
use futures::future::BoxFuture;
use serde_json::{Value, json};

use super::{AppState, BackgroundCommandRpcError, DETACHED_START_RPC_TIMEOUT, Response};
use crate::{
    actor_ledger::EffectOutcome,
    actor_runtime::{EffectHandler, EffectHandlers, EffectReply, EffectRequest, RustActor as _},
    server::task_actor::{
        TaskActor,
        commands::{NotStarted, START, Started},
        starts::{Start, Told},
    },
};

struct Handler(Arc<AppState>);

pub fn handlers(handlers: EffectHandlers, state: &Arc<AppState>) -> EffectHandlers {
    handlers.with(TaskActor::COMPONENT, START, Handler(state.clone()))
}

fn not_applied(why: &NotStarted) -> EffectReply {
    EffectReply {
        outcome: EffectOutcome::NotApplied,
        actual_minor: 0,
        result: json!(why),
    }
}

/// What the Machine's answer proves. An error proves nothing, and nobody sends again.
fn proven(answer: Result<Response, BackgroundCommandRpcError>) -> Result<Told> {
    Ok(match answer {
        Ok(Response::Started {
            started_at_ms,
            deadline_ms,
            ..
        }) => Ok(Started {
            started_at_ms,
            deadline_ms,
        }),
        Ok(Response::Refused { code, message }) => Err(NotStarted { code, message }),
        Err(BackgroundCommandRpcError::NotDispatched(code)) => Err(NotStarted {
            message: format!("background command start not dispatched: {code}"),
            code,
        }),
        Err(BackgroundCommandRpcError::Uncertain(message)) => bail!("{message}"),
        Ok(_) => bail!("unexpected response to background command start"),
    })
}

impl Handler {
    /// Whether the account may still start it. Nothing is sent before a yes.
    async fn refusal(&self, start: &Start) -> Option<NotStarted> {
        let (code, message) = match self.0.store.as_ref() {
            None => ("store_unavailable", "there is no store".into()),
            Some(store) => {
                let asked = store
                    .background_command_account_refusal(&start.owner, &start.account)
                    .await;
                match asked {
                    Ok(refusal) => refusal?,
                    Err(error) => ("store_unavailable", format!("{error:#}")),
                }
            }
        };
        Some(NotStarted {
            code: code.into(),
            message,
        })
    }

    async fn send(&self, id: &str) -> Result<EffectReply> {
        let start = match self.0.background_commands.starts.take(id) {
            Ok(start) => start,
            Err(why) => return Ok(not_applied(&why)),
        };
        let told = match self.refusal(&start).await {
            Some(why) => Err(why),
            None => {
                let answer = self.0.machine_control.background_command(
                    &start.machine,
                    start.command,
                    DETACHED_START_RPC_TIMEOUT,
                );
                proven(answer.await)?
            }
        };
        let reply = match &told {
            Ok(started) => EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: json!(started),
            },
            Err(why) => not_applied(why),
        };
        // Nobody may be waiting any more. Then the actor tells the session.
        let _ = start.caller.send(told);
        Ok(reply)
    }
}

impl EffectHandler for Handler {
    fn sends_prompt(&self) -> bool {
        false
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let Some(id) = request.payload.get("command").and_then(Value::as_str) else {
                bail!("a start without a command")
            };
            let sent = self.send(id).await;
            self.0.background_commands.clear_inflight(id);
            sent
        })
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::{mpsc, oneshot};

    use super::*;
    use crate::{
        machine_control::ConnectionToken,
        machine_protocol::{
            MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent, background_command::Command,
        },
        server::{
            capability_exposure::test_support::{Fixture, OWNER_ID},
            peer_notices::tests::fixture,
        },
    };

    #[test]
    fn only_a_clear_answer_is_an_outcome() {
        let refused = Response::Refused {
            code: "machine_capacity".into(),
            message: "full".into(),
        };
        let why = proven(Ok(refused)).unwrap().unwrap_err();
        assert_eq!(why.code, "machine_capacity");
        let offline = BackgroundCommandRpcError::NotDispatched("offline".into());
        let why = proven(Err(offline)).unwrap().unwrap_err();
        assert_eq!(why.code, "offline");
        let lost = BackgroundCommandRpcError::Uncertain("no answer".into());
        assert!(proven(Err(lost)).is_err());
    }

    /// A made-up Machine, and everything that it was told.
    struct Machine {
        fixture: Fixture,
        connection: ConnectionToken,
        told: mpsc::UnboundedReceiver<MachineCommand>,
    }

    impl Machine {
        async fn new() -> Self {
            let fixture = fixture().await;
            let (tx, told) = mpsc::unbounded_channel();
            let control = &fixture.state.machine_control;
            let version = MACHINE_PROTOCOL_VERSION;
            let connection = control.install("host-a".into(), "e".into(), false, version, tx);
            Self {
                fixture,
                connection,
                told,
            }
        }

        /// The caller waits for the start of `bg-1`.
        fn keep(&self, account: &str) -> oneshot::Receiver<Told> {
            let (caller, answer) = oneshot::channel();
            let start = Start {
                owner: OWNER_ID.into(),
                account: account.into(),
                machine: "host-a".into(),
                command: Command::Start {
                    command_id: "bg-1".into(),
                    session_id: "s".into(),
                    account_id: account.into(),
                    workspace_root: "/w".into(),
                    source_path: None,
                    cwd: None,
                    command: "make".into(),
                    deadline_ms: 9,
                },
                caller,
            };
            let own = &self.fixture.state.background_commands;
            own.mark_inflight("bg-1");
            own.starts.keep("bg-1", start);
            answer
        }

        /// The effect, as the Home gives it. `answer`: what the Machine says to the
        /// start, or `None` if the connection breaks first.
        async fn effect(&mut self, answer: Option<Response>) -> Result<EffectReply> {
            let state = self.fixture.state.clone();
            let handler = Handler(state.clone());
            assert!(!handler.sends_prompt());
            let effect = handler.dispatch(EffectRequest {
                effect_id: "start".into(),
                actor: "task:bg-1".into(),
                owner_scope: "o".into(),
                attempt_generation: 0,
                payload: json!({"command": "bg-1"}),
            });
            let reply = tokio::select! {
                reply = effect => reply,
                never = async {
                    let Some(told) = self.told.recv().await else {
                        // The connection broke before.
                        return std::future::pending().await;
                    };
                    let MachineCommand::BackgroundCommand { request_id, request } = told else {
                        panic!("only a start is sent: {told:?}")
                    };
                    assert!(matches!(*request, Command::Start { command_id, command, .. }
                        if command_id == "bg-1" && command == "make"));
                    match answer {
                        Some(response) => {
                            let response = Box::new(response);
                            let said = MachineEvent::BackgroundCommandResponse {
                                request_id,
                                response,
                            };
                            state.machine_control.record_remote(&self.connection, said);
                        }
                        None => state.machine_control.disconnect("host-a"),
                    }
                    std::future::pending::<Result<EffectReply>>().await
                } => never,
            };
            assert!(!state.background_commands.is_inflight("bg-1"));
            reply
        }

        fn heard_nothing(&mut self) -> bool {
            self.told.try_recv().is_err()
        }
    }

    fn refused(reply: Result<EffectReply>) -> String {
        let reply = reply.unwrap();
        assert_eq!(reply.outcome, EffectOutcome::NotApplied);
        reply.result["code"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn the_machine_gets_one_start_and_the_caller_its_answer() {
        let mut machine = Machine::new().await;
        let caller = machine.keep("");
        let started = Response::Started {
            command_id: "bg-1".into(),
            started_at_ms: 5,
            deadline_ms: 9,
        };
        let reply = machine.effect(Some(started)).await.unwrap();
        assert_eq!(reply.outcome, EffectOutcome::Applied);
        assert_eq!(reply.result["started_at_ms"], 5);
        assert_eq!(caller.await.unwrap().unwrap().started_at_ms, 5);
        // The Home asks again only if it lost this answer.
        assert_eq!(refused(machine.effect(None).await), "not_dispatched");
        assert!(machine.heard_nothing());
    }

    #[tokio::test]
    async fn a_lost_answer_is_no_outcome_and_nothing_is_sent_again() {
        let mut machine = Machine::new().await;
        let caller = machine.keep("");
        assert!(machine.effect(None).await.is_err());
        assert!(caller.await.is_err(), "nobody knows");
        assert_eq!(refused(machine.effect(None).await), "not_dispatched");
        assert!(machine.heard_nothing());
    }

    #[tokio::test]
    async fn a_refusal_reaches_the_actor_and_the_caller() {
        let mut machine = Machine::new().await;
        let full = Response::Refused {
            code: "machine_capacity".into(),
            message: "full".into(),
        };
        let caller = machine.keep("");
        assert_eq!(
            refused(machine.effect(Some(full)).await),
            "machine_capacity"
        );
        assert_eq!(caller.await.unwrap().unwrap_err().message, "full");
        // This account is not there any more, so the Machine hears nothing.
        let caller = machine.keep("gone");
        assert_eq!(refused(machine.effect(None).await), "account_unavailable");
        assert!(caller.await.unwrap().is_err() && machine.heard_nothing());
        // The caller took it back, because it did not know what the actor heard.
        drop(machine.keep(""));
        let own = machine.fixture.state.background_commands.clone();
        assert!(own.starts.take("bg-1").is_ok());
        assert_eq!(refused(machine.effect(None).await), "not_dispatched");
        assert!(machine.heard_nothing());
        machine.fixture.state.machine_control.disconnect("host-a");
        drop(machine.keep(""));
        assert_eq!(refused(machine.effect(None).await), "machine_offline");
    }
}
