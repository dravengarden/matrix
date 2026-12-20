//! The host renderer tolerates extension properties. Immutable Pack output
//! must instead match the exact widget-v1 shape at every rendered edge.
//! Run after prepare_input so flat element IDs have already been resolved.
use crate::widgets;
use serde_json::Value;

type Check = fn(&Value) -> bool;

// Scalar fields never carry nested objects. Composite fields are admitted
// only by the checker for the specific shape declaring them.
fn fields(value: &Value, scalar: &[&str], nested: &[(&str, Check)]) -> bool {
    value.as_object().is_some_and(|map| {
        map.iter().all(|(key, v)| {
            if scalar.contains(&key.as_str()) {
                return match key.as_str() {
                    "inline" | "wrap" | "keep_row" | "collapsed" | "ordered" | "dense" | "sort"
                    | "disabled" | "multiple" => v.is_boolean(),
                    "max_selected" | "seq" | "line" => v.is_u64(),
                    "v" => !v.is_object() && !v.is_array(),
                    _ => v.is_string(),
                };
            }
            nested.iter().any(|(name, check)| key == name && check(v))
        })
    })
}

fn array(v: &Value, check: Check) -> bool {
    v.as_array().is_some_and(|items| items.iter().all(check))
}

fn https(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.starts_with("https://")
            && !s
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
            && url::Url::parse(s).is_ok_and(|url| url.scheme() == "https" && url.has_host())
    })
}

fn artifact(v: &Value) -> bool {
    v.as_str().and_then(widgets::artifact_name).is_some()
}

fn reference(v: &Value) -> bool {
    match v["kind"].as_str() {
        Some("url") => fields(v, &["kind"], &[("url", https)]) && v["url"].is_string(),
        Some("artifact") => fields(v, &["kind"], &[("url", artifact)]) && v["url"].is_string(),
        Some("file") => fields(v, &["kind", "path", "line"], &[]) && v["path"].is_string(),
        Some("session") => {
            fields(v, &["kind", "session_id", "seq"], &[]) && v["session_id"].is_string()
        }
        Some("document") => {
            fields(v, &["kind", "document_id"], &[]) && v["document_id"].is_string()
        }
        Some("pinned_doc") => fields(v, &["kind", "doc_id"], &[]) && v["doc_id"].is_string(),
        Some("call") => fields(v, &["kind", "call_id"], &[]) && v["call_id"].is_string(),
        _ => false,
    }
}

fn action(v: &Value) -> bool {
    match v["kind"].as_str() {
        Some("prompt") => fields(v, &["kind"], &[]),
        Some("open") => fields(v, &["kind"], &[("to", reference)]),
        Some("copy") => fields(v, &["kind", "text"], &[]),
        _ => false,
    }
}

// No worktree paths or event offsets survive publication. Inline PNGs
// already contain the immutable bytes and pass the host's PNG validator.
fn image_source(v: &Value) -> bool {
    match v["kind"].as_str() {
        Some("artifact") => reference(v),
        Some("data") => fields(v, &["kind", "mime", "base64"], &[]),
        _ => false,
    }
}

fn list(v: &Value) -> bool {
    array(v, |item| {
        fields(
            item,
            &["text", "tone", "icon"],
            &[("to", reference), ("children", list)],
        )
    })
}

fn rows(v: &Value) -> bool {
    array(v, |row| {
        array(row, |cell| {
            !cell.is_array()
                && (!cell.is_object()
                    || (cell.get("v").is_some()
                        && fields(cell, &["v", "tone", "title"], &[("to", reference)])))
        })
    })
}

fn nodes(v: &Value) -> bool {
    array(v, node)
}

fn node(v: &Value) -> bool {
    let check = |keys: &[&str], nested: &[(&str, Check)]| {
        let mut allowed = vec!["type", "id", "fallback"];
        allowed.extend_from_slice(keys);
        fields(v, &allowed, nested)
    };
    match v["type"].as_str() {
        Some("stack") => check(
            &["direction", "gap", "wrap", "keep_row", "align"],
            &[("children", nodes)],
        ),
        Some("card") => check(
            &["title", "subtitle"],
            &[
                ("status", |s| fields(s, &["label", "tone"], &[])),
                ("actions", nodes),
                ("children", nodes),
            ],
        ),
        Some("section") => check(&["title", "collapsed"], &[("children", nodes)]),
        Some("divider") => check(&[], &[]),
        Some("text") => check(&["text", "variant", "tone"], &[]),
        Some("kv") => check(
            &[],
            &[("items", |items| {
                array(items, |item| {
                    fields(item, &["k", "v", "tone"], &[("to", reference)])
                })
            })],
        ),
        Some("list") => check(&["ordered", "dense"], &[("items", list)]),
        Some("table") => check(
            &["caption", "sort", "mobile"],
            &[
                ("columns", |cols| {
                    array(cols, |c| {
                        c.is_string() || fields(c, &["label", "align", "format", "width"], &[])
                    })
                }),
                ("rows", rows),
            ],
        ),
        Some("link") => check(&["label", "icon"], &[("to", reference)]),
        Some("file") => check(&["path", "line", "summary"], &[]),
        Some("status") => check(&["label", "tone", "detail"], &[]),
        Some("progress") => check(
            &["label", "detail", "tone", "variant"],
            &[("value", Value::is_number)],
        ),
        Some("steps") => check(
            &[],
            &[("steps", |steps| {
                array(steps, |step| {
                    fields(step, &["label", "state", "detail"], &[])
                })
            })],
        ),
        Some("alert") => check(&["severity", "title", "text"], &[]),
        Some("image") => check(
            &["alt", "caption", "fit", "height"],
            &[("src", image_source)],
        ),
        Some("gallery") => check(
            &[],
            &[("images", |items| {
                array(items, |item| {
                    fields(item, &["alt", "caption"], &[("src", image_source)])
                })
            })],
        ),
        Some("button") => check(
            &["label", "variant", "icon", "disabled", "confirm", "group"],
            &[("action", action)],
        ),
        Some("choice") => check(
            &["label", "multiple", "max_selected", "group"],
            &[
                ("options", |options| {
                    array(options, |option| {
                        fields(option, &["value", "label", "detail", "tone"], &[])
                    })
                }),
                ("value", |v| v.is_string() || array(v, Value::is_string)),
                ("submit", |submit| {
                    fields(submit, &["label", "confirm"], &[])
                }),
            ],
        ),
        _ => false,
    }
}

pub(super) fn document(tree: &Value) -> bool {
    fields(
        tree,
        &["schema", "title", "summary", "icon"],
        &[
            ("root", node),
            ("presentation", |v| fields(v, &["inline", "height"], &[])),
        ],
    )
}
