//! The answer envelope of the old Matrix, shared by all families.
use serde_json::{Value, json};

pub(super) fn uncertain() -> Value {
    json!({"schema":1,"state":"error","error":{"code":"check_original_receipt","admission":"unknown","message":r#"Check matrix_receipt with the original operation and domain calls before retrying. See matrix_read({help:"actions"})."#}})
}
pub(super) const NO: &str =
    r#"Check matrix_read({help:"actions"}) for the available operations and arguments."#;
pub(super) fn no(code: &str) -> Value {
    if code == "invalid_review_range" {
        return refused(
            code,
            "Provide base and commit as two distinct, nonzero full commit IDs, both 40 or both 64 hexadecimal characters long.",
        );
    }
    refused(code, NO)
}
pub(super) fn refused(code: &str, message: &str) -> Value {
    json!({"schema":1,"state":"error","error":{"code":code,"admission":"not_submitted","message":message}})
}
pub(super) fn ok(value: Value) -> Value {
    json!({"schema":1,"state":"ok","value":value})
}
