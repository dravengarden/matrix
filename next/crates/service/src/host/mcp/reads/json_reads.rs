//! Bounded structural JSON selection shared by observation domains.
use super::*;
const PAGE_BYTES: usize = 32 * 1024;

/// The selection's JSON pointer. Agents often omit its leading slash
/// (`"plugins"`, `"0"`); that spelling has only one meaning, so accept it.
fn pointer(args: &Value) -> Result<String, String> {
    let path = match args.get("path") {
        None | Some(Value::Null) => "",
        Some(Value::String(path)) => path.as_str(),
        _ => return Err("invalid_argument: path must be a string JSON pointer".into()),
    };
    let path = if path.is_empty() || path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    if valid_pointer(&path) {
        Ok(path)
    } else {
        Err("invalid_argument: path must be a JSON pointer of at most 512 bytes; escape ~ as ~0 and / as ~1".into())
    }
}

pub(super) fn select(value: &Value, args: &Value) -> Result<Value, String> {
    let path = &pointer(args)?;
    let selected = lookup(value, path)?;
    let describe = if args.get("describe").is_none() {
        path.is_empty()
    } else {
        optional_bool(args, "describe")?
    };
    if let Some(text) = selected.as_str().filter(|_| !describe) {
        let offset = arg_u64(args, "offset", 0, u64::MAX)?;
        let chars = arg_chars(args, 1000, 4000)? as usize;
        let total = text.chars().count();
        // Speculative parallel text windows may overshoot the end. Like
        // text_window and result_window, return an empty final page.
        let offset = offset.min(total as u64) as usize;
        let data = text.chars().skip(offset).take(chars).collect::<String>();
        let end = offset + data.chars().count();
        return Ok(
            json!({"path":path,"kind":"string","data":data,"range":{"offset":offset,"next":(end < total).then_some(end),"total":total}}),
        );
    }
    let mut query = args.clone();
    query["describe"] = json!(describe);
    query["path"] = json!(path);
    page(Some(value), &query)
}

pub(super) fn page(data: Option<&Value>, args: &Value) -> Result<Value, String> {
    let path = &pointer(args)?;
    let limit = page_limit(args, 50, 200)?;
    let offset =
        usize::try_from(arg_u64(args, "offset", 0, u64::MAX)?).map_err(|_| "invalid_argument")?;
    let describe = optional_bool(args, "describe")?;
    let value = lookup(data.unwrap_or(&Value::Null), path)?;
    let (kind, total) = match value {
        Value::Array(items) => ("array", items.len()),
        Value::Object(items) => ("object", items.len()),
        _ => ("value", 1),
    };
    if offset > total || (kind == "value" && offset != 0) {
        let mut message = format!(
            "invalid_cursor: offset {offset} is outside {kind} selection (total {total}, path {}, describe:{describe}); restart at offset:0 or use range.next",
            quoted(path, 160),
        );
        if explicit_arg(args, "chars") {
            message.push_str("; chars only windows string paths; omit offset/chars or pass {describe:true} first, then pass a string JSON pointer in path");
        }
        message.push_str(&shape_hint(value));
        return Err(message);
    }
    let mut budget = PAGE_BYTES;
    let data = match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .skip(offset)
                .take(limit)
                .map(|value| copy_value(value, describe, &mut budget))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(items) => {
            let mut entries: Vec<_> = items.iter().collect();
            entries.sort_unstable_by(|left, right| left.0.cmp(right.0));
            Value::Object(
                entries
                    .into_iter()
                    .skip(offset)
                    .take(limit)
                    .map(|(key, value)| {
                        let mut counter = ByteBudget(budget);
                        serde_json::to_writer(&mut counter, key)
                            .map_err(|_| "selection_too_large")?;
                        budget = counter.0;
                        copy_value(value, describe, &mut budget).map(|value| (key.clone(), value))
                    })
                    .collect::<Result<_, _>>()?,
            )
        }
        _ => copy_value(value, describe, &mut budget)?,
    };
    // Account for object keys and framing too, including malicious long keys.
    serde_json::to_writer(ByteBudget(PAGE_BYTES), &data).map_err(|_| "selection_too_large")?;
    let end = offset.saturating_add(limit).min(total);
    Ok(
        json!({"path":path,"kind":kind,"describe":describe,"data":data,
        "range":{"offset":offset,"next":(end < total).then_some(end),"total":total}}),
    )
}

fn quoted(text: &str, max: usize) -> String {
    let mut escaped = text.escape_debug();
    let mut prefix: String = escaped.by_ref().take(max).collect();
    if escaped.next().is_some() {
        let end = prefix
            .char_indices()
            .nth(max - 3)
            .map_or(prefix.len(), |(i, _)| i);
        prefix.truncate(end);
        prefix.push_str("...");
    }
    format!("\"{prefix}\"")
}

// Bound the description without copying any descendant values. Sorting also
// keeps diagnostics deterministic if serde_json is built with preserve_order.
fn shape_hint(value: &Value) -> String {
    match value {
        Value::Object(items) => {
            let mut keys: Vec<_> = items.keys().collect();
            keys.sort_unstable();
            let keys = keys
                .into_iter()
                .take(8)
                .map(|key| quoted(key, 40))
                .collect::<Vec<_>>()
                .join(", ");
            format!("; keys (up to 8): [{keys}]")
        }
        Value::Array(items) => format!("; array length: {}", items.len()),
        _ => String::new(),
    }
}

fn lookup<'a>(value: &'a Value, path: &str) -> Result<&'a Value, String> {
    if let Some(selected) = value.pointer(path) {
        return Ok(selected);
    }
    // Slash separators are unambiguous after pointer validation (a slash
    // within a key is ~1). The root always exists, even for a null value.
    let mut ancestor = path;
    while let Some((parent, _)) = ancestor.rsplit_once('/') {
        ancestor = parent;
        if let Some(found) = value.pointer(ancestor) {
            return Err(format!(
                "not_found: JSON pointer {} does not exist; nearest existing ancestor {}; pass {{describe:true}} at that path to discover its shape{}",
                quoted(path, 160),
                quoted(ancestor, 160),
                shape_hint(found),
            ));
        }
    }
    unreachable!("validated pointer has an existing root")
}

fn copy_value(value: &Value, describe: bool, budget: &mut usize) -> Result<Value, String> {
    let description;
    let value = if describe {
        description = describe_value(value);
        &description
    } else {
        value
    };
    // Check before cloning a large descendant; describe reveals its shape.
    let mut counter = ByteBudget(*budget);
    serde_json::to_writer(&mut counter, value).map_err(|_| "selection_too_large".to_owned())?;
    *budget = counter.0;
    Ok(value.clone())
}

pub(super) fn valid_pointer(path: &str) -> bool {
    if path.len() > 512 || (!path.is_empty() && !path.starts_with('/')) {
        return false;
    }
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'~' && !matches!(bytes.next(), Some(b'0' | b'1')) {
            return false;
        }
    }
    true
}

fn describe_value(value: &Value) -> Value {
    match value {
        Value::Object(items) => json!({"type":"object","length":items.len()}),
        Value::Array(items) => json!({"type":"array","length":items.len()}),
        Value::String(text) => json!({"type":"string","bytes":text.len()}),
        Value::Number(_) => json!({"type":"number"}),
        Value::Bool(_) => json!({"type":"boolean"}),
        Value::Null => json!({"type":"null"}),
    }
}

struct ByteBudget(usize);
impl std::io::Write for ByteBudget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| std::io::Error::other("page budget"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    #[test]
    fn missing_pointers_name_the_nearest_ancestor_and_bounded_sorted_keys() {
        let value = json!({"a/b":{"z":0,"b":1,"a":2,"array":[1,2]}});
        let args = json!({"path":"/a~1b/wrong/child"});
        let error = select(&value, &args).unwrap_err();
        for hint in [
            "not_found: JSON pointer",
            "/a~1b/wrong/child",
            "nearest existing ancestor \"/a~1b\"",
            "keys (up to 8): [\"a\", \"array\", \"b\", \"z\"]",
            "describe:true",
        ] {
            assert!(error.contains(hint), "{error}");
        }
        let error = page(Some(&value), &json!({"path":"/a~1b/array/10"})).unwrap_err();
        assert!(error.contains("array length: 2") && error.contains("/a~1b/array"));
        let keys = (0..10)
            .rev()
            .map(|n| (format!("{n}{}", "中".repeat(100)), Value::Null))
            .collect::<Map<_, _>>();
        let error = select(&Value::Object(keys), &json!({"offset":11,"chars":100})).unwrap_err();
        assert!(error.contains("...") && error.contains("0中") && error.contains("7中"));
        assert!(!error.contains("8中") && !error.contains("9中"));
        assert!(error.contains("total 10") && error.contains("chars only windows string paths"));
        assert!(error.chars().count() < 700);
    }

    #[test]
    fn string_clamp_counts_unicode_scalars_and_does_not_change_structural_offsets() {
        let data = json!({"s":"中🙂a"});
        let result = select(&data, &json!({"path":"/s","offset":u64::MAX})).unwrap();
        assert_eq!(result["data"], "");
        assert_eq!(result["range"], json!({"offset":3,"next":null,"total":3}));
        for args in [
            json!({"offset":2}),
            json!({"path":"/s","offset":1,"describe":true}),
            json!({"path":"/s","offset":2,"describe":true}),
        ] {
            assert!(
                select(&data, &args)
                    .unwrap_err()
                    .starts_with("invalid_cursor:")
            );
        }
    }
}
