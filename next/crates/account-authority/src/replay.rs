//! Recorded cases: text in, text out, the same bytes native and as Wasm.
use serde::{Deserialize, Serialize};

use crate::policy::Policy;
use crate::rules::{Answer, Op, Refusal, apply};
use crate::state::{Now, State};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    policy: Policy,
    state: Option<State>,
    steps: Vec<Happened>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Happened {
    now: Now,
    op: Op,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Decided {
    Answer(Answer),
    Refusal(Refusal),
}

#[derive(Serialize)]
struct Outcome {
    decided: Vec<Decided>,
    state: State,
}

/// Runs `case`, `{policy, state, steps: [{now, op}]}`, and says what was
/// decided at each step and what the state is then. It lets nothing out.
///
/// # Errors
/// The case cannot be read; the text names the place.
pub fn replay(case: &str) -> Result<String, String> {
    let case: Case = serde_json::from_str(case).map_err(|error| error.to_string())?;
    case.policy
        .check()
        .map_err(|field| format!("policy.{field}: out of range"))?;
    let mut state = case.state.unwrap_or_default();
    let mut decided = Vec::new();
    for step in &case.steps {
        decided.push(match apply(&mut state, &case.policy, &step.now, &step.op) {
            Ok(answer) => Decided::Answer(answer),
            Err(refusal) => Decided::Refusal(refusal),
        });
    }
    serde_json::to_string(&Outcome { decided, state }).map_err(|error| error.to_string())
}
