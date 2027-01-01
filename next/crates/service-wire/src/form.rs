use crate::{generated::Problem, problem};
use anyhow::{Result, ensure};
use serde_json::Value;

pub const ACCEPT: &str = "accept";

pub fn check(content: &str) -> Result<()> {
    ensure!(
        content.starts_with('{')
            && serde_json::from_str::<Value>(content).is_ok_and(|v| v.is_object()),
        "expected one JSON object"
    );
    Ok(())
}
pub fn validate(option: &str, content: &str) -> Result<(), Problem> {
    if option != ACCEPT {
        return Err(problem("answer", "only possible with accept", option));
    }
    check(content).map_err(|e| problem("answer", &e.to_string(), ""))
}
