//! Contained JavaScript execution with a host-owned SDK and authorization boundary.
//!
//! Copied from components/codeact-runtime at 530e337180, without its Bun
//! sandbox and Actor pool. The isolation, texts and limits are unchanged.
pub mod b64;
pub mod blitz;
mod pool;
pub mod runs;
mod seccomp;
pub mod supervisor;
mod supervisor_client;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
const MAX_CALLS: usize = 16;
const MAX_REPLY_BYTES: usize = 256 * 1024;
const MAX_BROKER_BYTES: usize = 1024 * 1024;
/// Fixed recovery guidance for failures produced by either contained broker.
fn problem(code: &str, op: Option<&str>) -> Value {
    let hint = match code {
        "call_limit" => {
            "at most 16 SDK calls per program; split the reads into separate cowboy_read programs"
        }
        "reply_too_large" => {
            "the single-reply limit is 256 KiB; use describe:true, a deeper path, or a smaller limit/chars on the SDK call"
        }
        "budget_exceeded" => {
            "the aggregate broker byte limit is 1 MiB per program; read less data or split into smaller programs"
        }
        "timeout" => {
            "the read deadline expired; reduce the scope or set a larger timeout_ms (maximum 60000)"
        }
        "result_too_large" => {
            "the inline return limit is 16 KiB; return only a projection of needed fields or paginate the read"
        }
        "runtime_unavailable" => {
            "the contained read runtime is unavailable; retry later and report persistent failures to the operator"
        }
        "runtime_failed" | "sandbox_failed" => {
            "the contained read runtime failed; try a smaller SDK program and report persistent failures to the operator"
        }
        "protocol" | "runtime_protocol" => {
            "the runtime could not exchange a valid SDK message; use cowboy_read({help:\"read\"}) and the provided SDK rather than constructing broker messages"
        }
        _ => "inspect the SDK contract with cowboy_read({help:\"index\"}) before retrying",
    };
    let message = match op {
        Some(op) => format!("{}: {hint}", op.chars().take(128).collect::<String>()),
        None => hint.to_owned(),
    };
    json!({"code":code,"message":message})
}

fn error(code: &str) -> Value {
    json!({"schema":1,"state":"error","error":problem(code, None)})
}

/// Shared broker traffic budget for one CodeAct program execution.
/// Lets side-effecting reads (such as `calls.result`) reserve exact wire bytes
/// against both `MAX_REPLY_BYTES` and the remaining aggregate `MAX_BROKER_BYTES`
/// before committing durable consumption.
#[derive(Debug)]
pub struct ReplyBudget {
    remaining: AtomicUsize,
    closed: AtomicBool,
}

impl ReplyBudget {
    #[must_use]
    pub fn new(total_bytes: usize) -> Self {
        Self {
            remaining: AtomicUsize::new(total_bytes),
            closed: AtomicBool::new(false),
        }
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn charge(&self, bytes: usize) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let mut cur = self.remaining.load(Ordering::Acquire);
        loop {
            if self.closed.load(Ordering::Acquire) {
                return false;
            }
            if cur < bytes {
                return false;
            }
            match self.remaining.compare_exchange_weak(
                cur,
                cur - bytes,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }

    fn refund(&self, bytes: usize) {
        if bytes > 0 {
            self.remaining.fetch_add(bytes, Ordering::AcqRel);
        }
    }
}

/// Per-call handle into the program's shared [`ReplyBudget`].
pub struct CallBudget<'a> {
    budget: &'a ReplyBudget,
    reserved: AtomicUsize,
}

impl<'a> CallBudget<'a> {
    #[must_use]
    pub fn new(budget: &'a ReplyBudget) -> Self {
        Self {
            budget,
            reserved: AtomicUsize::new(0),
        }
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.budget.is_closed()
    }

    /// Reserve `wire_bytes` (including JSON wrapper + trailing newline) against
    /// both `MAX_REPLY_BYTES` and the remaining aggregate `MAX_BROKER_BYTES`.
    /// Dropping the returned guard without calling [`ReplyReservation::commit`]
    /// refunds the reserved bytes.
    pub fn reserve(&self, wire_bytes: usize) -> Result<ReplyReservation<'_>, &'static str> {
        if wire_bytes.saturating_sub(1) > MAX_REPLY_BYTES {
            return Err("reply_too_large");
        }
        if !self.budget.charge(wire_bytes) {
            return Err("budget_exceeded");
        }
        Ok(ReplyReservation {
            call: self,
            bytes: wire_bytes,
            committed: false,
        })
    }

    fn take_reserved(&self) -> usize {
        self.reserved.swap(0, Ordering::AcqRel)
    }
}

pub struct ReplyReservation<'a> {
    call: &'a CallBudget<'a>,
    bytes: usize,
    committed: bool,
}

impl ReplyReservation<'_> {
    pub fn commit(mut self) {
        self.call.reserved.fetch_add(self.bytes, Ordering::AcqRel);
        self.committed = true;
    }
}

impl Drop for ReplyReservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.call.budget.refund(self.bytes);
        }
    }
}

pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

pub trait Host: Sync {
    fn call<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        remaining: Duration,
    ) -> BoxFuture<'a, Result<Value, String>>;
    fn call_with_budget<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        remaining: Duration,
        _budget: &'a CallBudget<'_>,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.call(op, args, remaining)
    }
    /// Re-verify final authorization immediately before the broker writes an
    /// accepted reply to the sandbox, without committing side effects yet.
    /// Never invoked during post-exit cleanup after a budget refusal or protocol error.
    fn authorize_before_relay<'a>(
        &'a self,
        _op: &'a str,
        _args: &'a Value,
        _reply: &'a Value,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    /// Commit staged side effects (such as marking a completion notice consumed
    /// on `calls.result`) ONLY AFTER final authorization passed AND the reply
    /// bytes were successfully written and flushed to the sandbox.
    fn commit_after_relay<'a>(
        &'a self,
        _op: &'a str,
        _args: &'a Value,
        _reply: &'a Value,
    ) -> BoxFuture<'a, ()> {
        Box::pin(std::future::ready(()))
    }
    fn finish(&self, done: bool, frame: Value) -> Value;
    fn call_error(&self, op: &str, echo: &str, code: String) -> Value;
}
