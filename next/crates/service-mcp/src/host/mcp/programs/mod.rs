//! Read programs of agents. They run in the sandbox of the worker's Machine;
//! this side admits them, answers their operations and shapes the result.
//!
//! A program may ask for anything. Only the old reads are answered, always
//! for the worker of the gateway and only while its launch may use it.
mod admission;
mod errors;
mod finish;
mod overflow;

use super::{
    Ask, Door,
    answer::{NO, no},
    dispatch, help, query,
};
use crate::host::mcp::{Machines, Refusal};
use admission::{ADMISSION, Admission};
use errors::error;
use futures_util::{StreamExt as _, stream::FuturesUnordered};
use machine_wire::ProgramStep;
use serde_json::{Value, json};
use std::sync::Arc;

const BLITZ_SDK: &str = include_str!("blitz_sdk.js");
/// Program source, as in the old Matrix.
const MAX_SOURCE_BYTES: usize = 32 * 1024;
/// A program's wall-clock budget when it names none, and the most.
const DEFAULT_TIMEOUT_MS: u64 = 20_000;
const MAX_WAIT_MS: u64 = 60_000;

/// One program as the agent wrote it.
pub(super) struct Program {
    pub(super) code: String,
    pub(super) language: Option<String>,
    pub(super) format: Option<String>,
    pub(super) timeout_ms: Option<u64>,
}

impl Program {
    fn valid(&self) -> bool {
        let one_of = |given: &Option<String>, known: [&str; 2]| {
            given.as_deref().is_none_or(|given| known.contains(&given))
        };
        !self.code.trim().is_empty()
            && self.code.len() <= MAX_SOURCE_BYTES
            && !self.code.contains('\0')
            && one_of(&self.language, ["ts", "js"])
            && one_of(&self.format, ["body", "module"])
            && self
                .timeout_ms
                .is_none_or(|ms| (1..=MAX_WAIT_MS).contains(&ms))
    }

    fn source(&self) -> String {
        if self.format.as_deref() == Some("module") {
            return self.code.clone();
        }
        // The body may already declare a local named matrix. A nested
        // lexical block preserves that source compatibility.
        format!(
            "export default async function ({{ cowboy, matrix }}) {{\n{{\n{}\n}}\n}}\n",
            self.code
        )
    }
}

pub(super) async fn read(door: Door, program: Program) -> Value {
    if !program.valid() {
        return no("invalid_argument");
    }
    let scope = overflow::scope(&door.binding);
    // Resource retrieval is a bounded cache read, not a JavaScript program.
    if program.language.as_deref() == Some("js")
        && program.format.as_deref() != Some("module")
        && let Some(uri) = overflow::requested(&program.code)
    {
        return overflow::read(&scope, uri).map_or_else(|| error("not_found"), super::answer::ok);
    }
    let mut timeout_ms = program.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    let session = door.binding.launch.session_id.clone();
    let wait = Admission::wait_budget(timeout_ms);
    let _slot = match ADMISSION.acquire(&session, wait).await {
        Ok(slot) => {
            // Time spent queued comes out of the program's own deadline, so
            // the caller's total wall time stays what it asked for.
            let waited = u64::try_from(slot.waited.as_millis()).unwrap_or(u64::MAX);
            timeout_ms = timeout_ms.saturating_sub(waited);
            slot
        }
        Err(scope) => return ADMISSION.refusal(scope, &session, wait),
    };
    if timeout_ms == 0 {
        return error("timeout");
    }
    let sdk = {
        let door = door.clone();
        let kinds = tokio::task::spawn_blocking(move || query::kinds(&door)).await;
        let kinds = json!(kinds.unwrap_or_default()).to_string();
        BLITZ_SDK.replace("/*query-kinds*/[]", &kinds)
    };
    let step = ProgramStep::Start {
        source: program.source(),
        typescript: program.language.as_deref() != Some("js"),
        timeout_ms,
        sdk,
    };
    let mut value = match run(&door, session, step).await {
        Ok(value) => value,
        Err(reason) => {
            let machine = &door.machine;
            eprintln!("agent read program failed on Machine {machine}: {reason:?}");
            return error("runtime_unavailable");
        }
    };
    if value["frame"].is_object() {
        let frame = value["frame"].take();
        let done = frame["done"].as_bool().unwrap_or(false);
        finish::finish(done, frame, |value| overflow::spill(&scope, value))
    } else {
        value
    }
}

/// Ends the run on the Machine when its caller has gone away.
struct Run {
    peers: Arc<Machines>,
    machine: String,
    session: String,
    id: String,
    over: bool,
}

impl Run {
    async fn start(mut self, start: ProgramStep) -> Result<Self, Refusal> {
        let started = self.step(start).await?;
        self.id = started["run"]
            .as_str()
            .ok_or(Refusal::Unavailable)?
            .to_owned();
        self.over = false;
        Ok(self)
    }

    async fn step(&self, step: ProgramStep) -> Result<Value, Refusal> {
        let (machine, session) = (self.machine.clone(), self.session.clone());
        self.peers.clone().program(machine, session, step).await
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.over {
            return;
        }
        let run = std::mem::take(&mut self.id);
        let (machine, session) = (self.machine.clone(), self.session.clone());
        let cancel = self
            .peers
            .clone()
            .program(machine, session, ProgramStep::Cancel { run });
        // Without a runtime or a line the Machine's own lease ends it.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = cancel.await;
            });
        }
    }
}

async fn run(door: &Door, session: String, start: ProgramStep) -> Result<Value, Refusal> {
    let peers = door.peers.upgrade().ok_or(Refusal::Away)?;
    let run = Run {
        peers,
        machine: door.machine.clone(),
        session,
        id: String::new(),
        over: true,
    };
    // A cancelled caller releases admission immediately. If Start is already
    // on the line, still collect its run ID so Drop can cancel that exact run.
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        if !tx.is_closed() {
            let _ = tx.send(run.start(start).await);
        }
    });
    let mut run = rx.await.map_err(|_| Refusal::Unavailable)??;
    let run_ref = &run;
    let poll = || {
        let id = run_ref.id.clone();
        Box::pin(run_ref.step(ProgramStep::Poll { run: id }))
    };
    let budget = Arc::new(query::Budget::default());
    let mut answers = FuturesUnordered::new();
    let mut news = poll();
    let done = loop {
        tokio::select! {
            found = &mut news => {
                let mut found: Value = found?;
                if let Some(done) = found.get_mut("done") {
                    break done.take();
                }
                for call in found["calls"].as_array_mut().into_iter().flatten() {
                    let (Some(id), Some(operation)) =
                        (call["call"].as_u64(), call["operation"].as_str())
                    else {
                        return Err(Refusal::Unavailable);
                    };
                    let (door, operation) = (door.clone(), operation.to_owned());
                    let budget = budget.clone();
                    let arguments = call["arguments"].take();
                    answers.push(async move {
                        let reply = answer(door, budget, operation, arguments).await;
                        run_ref
                            .step(ProgramStep::Reply {
                                run: run_ref.id.clone(),
                                call: id,
                                reply,
                            })
                            .await
                    });
                }
                news = poll();
            }
            // A run that ended meanwhile no longer knows its calls; the poll
            // says how it ended.
            Some(_) = answers.next(), if !answers.is_empty() => {}
        }
    };
    drop((news, answers));
    run.over = true;
    Ok(done)
}

/// One operation of a program: `{ok}` or `{error:{code,message}}`.
async fn answer(
    door: Door,
    budget: Arc<query::Budget>,
    operation: String,
    arguments: Value,
) -> Value {
    let echo = arguments.to_string();
    let refuse =
        |code: &str| json!({"error":errors::call_error(&operation, &echo, code.to_owned())});
    // Programs can run for a minute. The worker may stop, change its account
    // or lose its gateway while a preceding operation is awaiting a reply.
    let (peers, machine, binding) = (
        door.peers.upgrade(),
        door.machine.clone(),
        door.binding.clone(),
    );
    let open = tokio::task::spawn_blocking(move || {
        peers.is_some_and(|peers| peers.calls_open(&machine, &binding))
    });
    if !open.await.unwrap_or(false) {
        return refuse("permission_denied");
    }
    if operation == query::OPERATION {
        let found = tokio::task::spawn_blocking(move || query::batch(&door, &budget, &arguments));
        return match found.await.unwrap_or_else(|_| Err("unavailable".into())) {
            Ok(value) => json!({"ok":value}),
            Err(code) => refuse(&code),
        };
    }
    if !help::READ_OPERATIONS.contains(&operation.as_str()) {
        return refuse("unknown_operation");
    }
    let mut answer = match operation.as_str() {
        "api.help" => help::topic(&door, arguments["topic"].as_str().unwrap_or("index")),
        "skills.load" => help::skill(&door, arguments["id"].as_str().unwrap_or_default()),
        _ => {
            // Never an operation ID: a program cannot start an effect.
            let ask = Ask {
                action: operation.clone(),
                arguments: arguments.clone(),
                operation: None,
            };
            dispatch(door, ask).await
        }
    };
    if answer["state"] == "ok" {
        return json!({"ok":answer["value"].take()});
    }
    let code = answer["error"]["code"].as_str().unwrap_or("unavailable");
    match answer["error"]["message"].as_str() {
        // The family has worded it, also with the code itself as in the old
        // `code: detail` form.
        Some(text) if !text.is_empty() && text != NO => {
            json!({"error":{"code":code,"message":text}})
        }
        _ => refuse(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(code: &str) -> Program {
        Program {
            code: code.into(),
            language: None,
            format: None,
            timeout_ms: None,
        }
    }

    #[test]
    fn the_input_contract_is_the_old_one() {
        assert!(program("return 1").valid());
        for bad in ["", " \n", "a\0b", &"x".repeat(MAX_SOURCE_BYTES + 1)] {
            assert!(!program(bad).valid());
        }
        for (language, format, timeout_ms) in [
            (Some("python"), None, None),
            (None, Some("file"), None),
            (None, None, Some(0)),
            (None, None, Some(60_001)),
        ] {
            let bad = Program {
                language: language.map(str::to_owned),
                format: format.map(str::to_owned),
                timeout_ms,
                ..program("return 1")
            };
            assert!(!bad.valid());
        }
    }

    #[test]
    fn a_body_is_wrapped_and_a_module_is_not() {
        assert!(program("return 1").source().contains("{\nreturn 1\n}"));
        let module = Program {
            format: Some("module".into()),
            ..program("export default 1")
        };
        assert_eq!(module.source(), "export default 1");
    }

    // The old wording: names the operation, what arrived and the topic.
    #[test]
    fn a_refused_operation_names_itself_and_the_help() {
        let error = errors::call_error("calls.inspect", r#"{"call_id":"x"}"#, "not_found".into());
        assert_eq!(error["code"], "not_found");
        let text = error["message"].as_str().unwrap();
        assert!(text.starts_with("calls.inspect: not_found; received {"));
        assert!(
            text.ends_with(r#"see matrix_read({help:"calls"})"#),
            "{text}"
        );
    }
}
