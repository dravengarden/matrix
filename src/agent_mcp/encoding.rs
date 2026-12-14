//! Wire presentation only. Never mutate the in-program result or digest input.
use serde_json::{Value, json};
const ORDER: &[&str] = &[
    "api_rev", "ref", "kind", "id", "name", "handle", "summary", "state", "rev", "view_rev",
    "live_rev", "facts", "links", "facets", "actions", "total", "refine", "items", "columns",
    "rows", "take", "next",
];
fn rank(key: &str) -> usize {
    ORDER
        .iter()
        .position(|s| *s == key)
        .unwrap_or(ORDER.len() - 2)
}
pub(super) fn rows(v: &Value) -> Option<Value> {
    let items = v["items"].as_array()?;
    let mut columns = items.first()?.as_object()?.keys().collect::<Vec<_>>();
    columns.sort_by_key(|key| (rank(key), *key));
    let mut rows = Vec::new();
    for item in items {
        let map = item.as_object()?;
        if map.len() != columns.len() {
            return None;
        }
        rows.push(
            columns
                .iter()
                .map(|k| map.get(*k))
                .collect::<Option<Vec<_>>>()?,
        );
    }
    let mut out = v.clone();
    let obj = out.as_object_mut()?;
    obj.remove("items");
    obj.remove("encoding");
    out["columns"] = json!(columns);
    out["rows"] = json!(rows);
    Some(out)
}
fn write(v: &Value, blocks: &mut Vec<Value>, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut fields = m.iter().collect::<Vec<_>>();
            fields.sort_by_key(|(key, _)| rank(key));
            out.push('{');
            for (i, (k, value)) in fields.into_iter().enumerate() {
                if i != 0 {
                    out.push(',')
                }
                out.push_str(&json!(k).to_string());
                out.push(':');
                write(value, blocks, out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i != 0 {
                    out.push(',')
                }
                write(item, blocks, out)
            }
            out.push(']');
        }
        Value::String(s) if s.len() > 512 && s.contains('\n') => {
            blocks.push(json!({"type":"text","text":s}));
            out.push_str(&json!({"content_block":blocks.len()}).to_string());
        }
        _ => out.push_str(&v.to_string()),
    }
}
pub(super) fn encode(mut v: Value, failed: bool) -> Value {
    if !failed && v["encoding"] == "rows" {
        let Some(encoded) = rows(&v) else {
            return encode(json!({"error":{"code":"incompatible_rows"}}), true);
        };
        v = encoded;
    }
    let mut blocks = vec![];
    let mut text = String::new();
    write(&v, &mut blocks, &mut text);
    let bytes = text.len()
        + blocks
            .iter()
            .filter_map(|v| v["text"].as_str())
            .map(str::len)
            .sum::<usize>();
    if bytes > 16384 && !failed {
        return encode(
            json!({"error":{"code":"result_too_large","bytes":bytes}}),
            true,
        );
    }
    blocks.insert(0, json!({"type":"text","text":text}));
    json!({"content":blocks,"isError":failed})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rows_preserve_absence_and_falsy_values() {
        let r = encode(
            json!({"encoding":"rows","items":[{"n":null,"ref":"a","f":false},{"ref":"b","f":true,"n":0}]}),
            false,
        );
        assert_eq!(
            r["content"][0]["text"],
            r#"{"columns":["ref","f","n"],"rows":[["a",false,null],["b",true,0]]}"#
        );
        assert_eq!(
            encode(json!({"encoding":"rows","items":[{"n":null},{}]}), false)["isError"],
            true
        );
        let prose = "雪\n".repeat(200);
        let v = encode(json!({"code":prose,"secret":"[redacted]"}), false);
        assert_eq!(v["content"][1]["text"], prose);
        assert!(!v["content"][0]["text"].as_str().unwrap().contains('雪'));
    }
    #[test]
    fn resident_prefix() {
        use sha2::{Digest, Sha256};
        let bytes = super::super::resident_tools().to_string();
        assert_eq!(
            format!("{:x}", Sha256::digest(bytes.as_bytes())),
            "101418999a1734517279084906c29dde2fc85a6d54bc1bfa25d7b23c6abdbeb8"
        );
    }
}
