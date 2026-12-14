//! serde_json has already checked the grammar. Each member has exactly
//! one colon outside a string. Duplicate decoded names always reduce the
//! parsed member count, including duplicates inside a replaced subtree.
use serde_json::Value;

fn members(value: &Value) -> usize {
    match value {
        Value::Object(map) => map.len() + map.values().map(members).sum::<usize>(),
        Value::Array(items) => items.iter().map(members).sum(),
        _ => 0,
    }
}

pub(super) fn names(body: &[u8], parsed: &Value) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    let mut count = 0;
    for byte in body {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b':' if !quoted => count += 1,
            _ => {}
        }
    }
    count == members(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escaped_duplicate_members_are_rejected_even_inside_array_items() {
        for (text, valid) in [
            (r#"[{"ref":"agent:a","where":{"name":"a:\":b"}}]"#, true),
            (r#"[{"ref":"agent:a","\u0072ef":"agent:b"}]"#, false),
            (r#"{"q":{"k":0},"q":{}}"#, false),
        ] {
            let value = serde_json::from_str(text).unwrap();
            assert_eq!(names(text.as_bytes(), &value), valid);
        }
    }
}
