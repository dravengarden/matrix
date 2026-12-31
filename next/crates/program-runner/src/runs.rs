//! The programs of this Machine and their way to the service.
//!
//! In the old Matrix the broker called the Controller in the same process.
//! Here the service starts a run, takes the operations that its program asks
//! for, and sends back the answers. The Machine decides nothing about access:
//! an operation leaves here as the program wrote it.
use crate::{BoxFuture, Host, error, pool, problem};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;

/// Longest answer to one poll without news. The resident waits 35 seconds.
const HOLD: Duration = Duration::from_secs(10);
/// A run whose service has gone away ends after this long.
const LEASE: Duration = Duration::from_secs(5);
/// Program source of the old Agent API with its wrapper, and the SDK.
const MAX_SOURCE_BYTES: usize = 33 * 1024;
const MAX_SDK_BYTES: usize = 64 * 1024;
const MAX_TIMEOUT_MS: u64 = 60_000;
/// The line to the service takes frames of 64 levels and 262,144 values, and
/// is lost for all workers beyond that. What a program chooses stays below,
/// with room for the frame around it. The old broker shared a process with
/// the Controller and needed no such limit.
const MAX_DEPTH: usize = 50;
const MAX_VALUES: usize = 250_000;
/// The operation around its arguments.
const CALL_VALUES: usize = 4;

/// The number of values in `value`, or nothing if it is nested too deep.
fn weigh(value: &Value, depth: usize) -> Option<usize> {
    let depth = depth.checked_sub(1)?;
    let inner = |sum: usize, item| Some(sum + weigh(item, depth)?);
    match value {
        Value::Array(items) => items.iter().try_fold(1, inner),
        Value::Object(fields) => fields.values().try_fold(1, inner),
        _ => Some(1),
    }
}

/// As many operations as one answer can carry. The rest waits for the next.
fn take(calls: &mut Vec<(usize, Value)>) -> Vec<Value> {
    let mut room = MAX_VALUES;
    let fit = calls.iter().take_while(|(weight, _)| {
        let left = room.checked_sub(*weight);
        room = left.unwrap_or(0);
        left.is_some()
    });
    let fit = fit.count();
    calls.drain(..fit).map(|(_, call)| call).collect()
}

/// The end of a program, without a value the line cannot carry.
fn bounded(done: Value) -> Value {
    let code = match weigh(&done, MAX_DEPTH) {
        None => "result_not_json",
        Some(values) if values > MAX_VALUES => "result_too_large",
        Some(_) => return done,
    };
    let logs = &done["frame"]["logs"];
    let logs = logs.as_str().unwrap_or_default();
    json!({"frame":{"done":false,"error":{"code":code},"logs":logs}})
}

#[derive(Default)]
struct State {
    /// Operations the service has not taken yet.
    calls: Vec<(usize, Value)>,
    waiting: HashMap<u64, oneshot::Sender<Value>>,
    next: u64,
    done: Option<Value>,
    polls: usize,
    seen: Option<Instant>,
}

struct Run {
    session: String,
    state: Mutex<State>,
    news: Notify,
    /// The service has the answer or gave the run up.
    gone: Notify,
}

impl Run {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ends once no poll is open and none came for the length of the lease.
    async fn abandoned(&self) {
        loop {
            tokio::time::sleep(LEASE / 5).await;
            let state = self.lock();
            if state.polls == 0 && state.seen.is_none_or(|at| at.elapsed() >= LEASE) {
                return;
            }
        }
    }
}

struct Poll<'a>(&'a Run);
impl<'a> Poll<'a> {
    fn new(run: &'a Run) -> Self {
        run.lock().polls += 1;
        Self(run)
    }
}
impl Drop for Poll<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.polls -= 1;
        state.seen = Some(Instant::now());
    }
}

/// Takes the answer slot back when the broker stops waiting for it.
struct Waiting<'a>(&'a Run, u64);
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.lock().waiting.remove(&self.1);
    }
}

struct Service(Arc<Run>);
impl Host for Service {
    fn call<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        _remaining: Duration,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let weight = weigh(&args, MAX_DEPTH)
                .map(|values| values + CALL_VALUES)
                .filter(|weight| *weight <= MAX_VALUES)
                .ok_or_else(|| problem("invalid_argument", Some(op)).to_string())?;
            let (tx, rx) = oneshot::channel();
            let id = {
                let mut state = self.0.lock();
                state.next += 1;
                let id = state.next;
                state.waiting.insert(id, tx);
                let call = json!({"call":id,"operation":op,"arguments":args});
                state.calls.push((weight, call));
                id
            };
            let _waiting = Waiting(&self.0, id);
            self.0.news.notify_one();
            let mut reply = rx
                .await
                .map_err(|_| problem("runtime_unavailable", Some(op)).to_string())?;
            match reply.get("ok") {
                Some(_) => Ok(reply["ok"].take()),
                None => Err(reply["error"].to_string()),
            }
        })
    }

    /// The service shapes the answer; it owns the inline limit.
    fn finish(&self, _done: bool, frame: Value) -> Value {
        json!({"frame":frame})
    }

    /// The service has already worded the refusal.
    fn call_error(&self, op: &str, _echo: &str, code: String) -> Value {
        serde_json::from_str::<Value>(&code)
            .ok()
            .filter(|error| error["code"].is_string())
            .unwrap_or_else(|| problem("runtime_failed", Some(op)))
    }
}

static RUNS: LazyLock<Mutex<HashMap<String, Arc<Run>>>> = LazyLock::new(Default::default);
static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("program runtime")
});

fn runs() -> MutexGuard<'static, HashMap<String, Arc<Run>>> {
    RUNS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Dropping the run's future kills its processes.
fn remove(id: &str) {
    if let Some(run) = runs().remove(id) {
        run.gone.notify_one();
    }
}

fn find(session: &str, id: &str) -> Result<Arc<Run>, &'static str> {
    runs()
        .get(id)
        .filter(|run| run.session == session)
        .cloned()
        .ok_or("no such program")
}

/// Compile and run one program. Returns the name of the run at once.
pub fn start(
    session: &str,
    source: String,
    typescript: bool,
    timeout_ms: u64,
    sdk: String,
) -> Result<Value, &'static str> {
    if source.len() > MAX_SOURCE_BYTES
        || sdk.len() > MAX_SDK_BYTES
        || !(1..=MAX_TIMEOUT_MS).contains(&timeout_ms)
    {
        return Err("invalid program");
    }
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "entropy unavailable")?;
    let id = format!("{:032x}", u128::from_be_bytes(bytes));
    let run = Arc::new(Run {
        session: session.to_owned(),
        state: Mutex::new(State {
            seen: Some(Instant::now()),
            ..State::default()
        }),
        news: Notify::new(),
        gone: Notify::new(),
    });
    {
        let mut runs = runs();
        if runs.len() >= pool::GLOBAL_SLOTS {
            return Err("too many programs");
        }
        runs.insert(id.clone(), run.clone());
    }
    let name = id.clone();
    RUNTIME.spawn(async move {
        let host = Service(run.clone());
        let work = async {
            let value = execute(&source, typescript, timeout_ms, &sdk, &host).await;
            run.lock().done = Some(bounded(value));
            run.news.notify_one();
            // Kept until the service has taken the answer.
            std::future::pending::<()>().await;
        };
        tokio::select! {
            () = work => {}
            () = run.gone.notified() => {}
            () = run.abandoned() => remove(&name),
        }
    });
    Ok(json!({"run":id}))
}

async fn execute(
    source: &str,
    typescript: bool,
    timeout_ms: u64,
    sdk: &str,
    host: &Service,
) -> Value {
    let started = Instant::now();
    let pool = match pool::resolve(Duration::from_millis(timeout_ms)).await {
        Ok(pool) => pool,
        Err(code) => return error(code),
    };
    let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let remaining = timeout_ms.saturating_sub(elapsed);
    if remaining == 0 {
        return error("timeout");
    }
    pool.execute(source, typescript, remaining, sdk, host).await
}

/// Waits for operations or the end: `{calls}` or `{calls,done}`.
pub fn poll(session: &str, id: &str) -> Result<Value, &'static str> {
    let run = find(session, id)?;
    let _poll = Poll::new(&run);
    RUNTIME.block_on(async {
        let deadline = Instant::now() + HOLD;
        loop {
            {
                let mut state = run.lock();
                if let Some(done) = state.done.take() {
                    drop(state);
                    remove(id);
                    return Ok(json!({"calls":[],"done":done}));
                }
                if !state.calls.is_empty() {
                    return Ok(json!({"calls":take(&mut state.calls)}));
                }
            }
            if tokio::time::timeout_at(deadline, run.news.notified())
                .await
                .is_err()
            {
                return Ok(json!({"calls":[]}));
            }
        }
    })
}

/// The service's answer to one operation, `{ok}` or `{error:{code,message}}`.
pub fn reply(session: &str, id: &str, call: u64, reply: Value) -> Result<Value, &'static str> {
    let run = find(session, id)?;
    // The broker may have stopped waiting at the deadline.
    let taken = run.lock().waiting.remove(&call);
    if let Some(waiting) = taken {
        let _ = waiting.send(reply);
    }
    Ok(json!({}))
}

pub fn cancel(session: &str, id: &str) -> Result<Value, &'static str> {
    find(session, id)?;
    remove(id);
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(levels: usize) -> Value {
        (1..levels).fold(json!(0), |value, _| json!([value]))
    }

    #[test]
    fn one_answer_never_exceeds_what_the_line_takes() {
        assert_eq!(weigh(&json!({"a":[1,2],"b":null}), MAX_DEPTH), Some(5));
        assert_eq!(weigh(&nested(MAX_DEPTH), MAX_DEPTH), Some(MAX_DEPTH));
        assert_eq!(weigh(&nested(MAX_DEPTH + 1), MAX_DEPTH), None);
        let mut calls: Vec<_> = [125_000, 125_000, 1, MAX_VALUES, 5]
            .map(|weight| (weight, json!(weight)))
            .into();
        assert_eq!(take(&mut calls), [125_000, 125_000]);
        assert_eq!(take(&mut calls), [1]);
        assert_eq!(take(&mut calls), [MAX_VALUES]);
        assert_eq!(take(&mut calls), [5]);
        assert!(take(&mut calls).is_empty());
    }

    #[test]
    fn a_result_the_line_cannot_carry_becomes_the_old_refusal() {
        let done = |value| json!({"frame":{"done":true,"value":value,"logs":"seen"}});
        assert_eq!(bounded(done(nested(40))), done(nested(40)));
        for (value, code) in [
            (nested(80), "result_not_json"),
            (json!(vec![0; MAX_VALUES]), "result_too_large"),
        ] {
            let expected = json!({"frame":{"done":false,"error":{"code":code},"logs":"seen"}});
            assert_eq!(bounded(done(value)), expected);
        }
    }
}
