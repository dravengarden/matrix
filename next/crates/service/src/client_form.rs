//! Request validation for builds without the server's ledger and worker modules.
use crate::{Problem, problem};

pub(crate) fn validate(option: &str, content: &str) -> Result<(), Problem> {
    if option != "accept" {
        return Err(problem("answer", "only possible with accept", option));
    }
    if content.starts_with('{')
        && serde_json::from_str::<serde_json::Value>(content).is_ok_and(|v| v.is_object())
    {
        Ok(())
    } else {
        Err(problem("answer", "expected one JSON object", ""))
    }
}

#[cfg(all(test, feature = "server"))]
#[test]
fn client_and_server_accept_the_same_form_answers() {
    for choice in ["accept", "decline", "accept:"] {
        for content in ["{}", " {}", "{}{}", "{", "", "[]", r#"{"x":"界"}"#] {
            let local = validate(choice, content);
            let server = crate::join::form::validate(choice, content);
            assert_eq!(
                serde_json::to_value(local).unwrap(),
                serde_json::to_value(server).unwrap()
            );
        }
    }
}
