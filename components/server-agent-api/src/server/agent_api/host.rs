use std::time::Duration;

use serde_json::Value;

use super::{BoxFuture, CallBudget, query};

pub(super) trait Host: Sync {
    fn query_profile(&self) -> BoxFuture<'_, query::Profile> {
        Box::pin(std::future::ready(query::Profile::OFF))
    }

    fn call<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        rem: Duration,
    ) -> BoxFuture<'a, Result<Value, String>>;

    fn call_with_budget<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        rem: Duration,
        _budget: &'a CallBudget<'_>,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.call(op, args, rem)
    }

    fn spill(&self, _value: &Value) -> Option<Value> {
        None
    }

    fn authorize_before_relay<'a>(
        &'a self,
        _op: &'a str,
        _a: &'a Value,
        _r: &'a Value,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn commit_after_relay<'a>(
        &'a self,
        _op: &'a str,
        _a: &'a Value,
        _r: &'a Value,
    ) -> BoxFuture<'a, ()> {
        Box::pin(std::future::ready(()))
    }
}
