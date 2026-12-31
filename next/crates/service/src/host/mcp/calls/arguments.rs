//! What the call operations accept, and the words that refuse the rest.
use super::{Mode, calls};
use crate::generated::*;
use serde::Deserialize;
use serde_json::{Value, json};

/// The arguments of one action: name, whether it is required, what is allowed.
/// The refusal text and the check below share this table.
type Argument = (&'static str, bool, &'static str);
const CALL: Argument = ("call", true, "the call ID returned by calls.start");
fn arguments(name: &str) -> &'static [Argument] {
    match name {
        "calls.start" => &[
            (
                "provider",
                true,
                "codex or antigravity, for purpose review also auto",
            ),
            ("purpose", true, "task or review"),
            ("title", true, "text of 1 to 512 characters"),
            ("text", true, "text of 1 to 8192 characters"),
            ("account", false, "an account ID, never with provider auto"),
            ("project", false, "a project ID"),
            ("preset", false, "a preset ID named by the help"),
            (
                "commit",
                false,
                "a full commit ID, required and only allowed for purpose review",
            ),
            (
                "base",
                false,
                "a full commit ID, required and only allowed for purpose review",
            ),
            (
                "risk",
                false,
                "routine or high, only for purpose review; high needs a reason",
            ),
            (
                "reason",
                false,
                "text of up to 512 characters, only for purpose review",
            ),
        ],
        "calls.continue" => &[CALL, ("text", true, "text of 1 to 8192 characters")],
        "calls.get" | "calls.cancel" => &[CALL],
        "calls.result" => &[
            CALL,
            ("offset", false, "the next value of the last page"),
            ("chars", false, "a number from 1 to 12000"),
        ],
        "calls.list" => &[("after", false, "the next value of the last page")],
        "receipts.get" => &[
            ("domain", true, "calls"),
            ("operation", true, "the original operation ID"),
        ],
        _ => &[],
    }
}

/// Names the first refused argument and its rule. It never repeats the value,
/// and an unknown name only if it cannot be anything but a name.
pub(super) fn problem(name: &str, args: &Value) -> Option<String> {
    let known = arguments(name);
    let names = || {
        known
            .iter()
            .map(|(name, required, _)| format!("{name}{}", if *required { "" } else { "?" }))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let Some(given) = args.as_object() else {
        return Some(format!("arguments must be an object with {}.", names()));
    };
    if let Some(extra) = given
        .keys()
        .find(|k| known.iter().all(|(name, ..)| name != k))
    {
        let plain = extra.len() <= 40
            && extra
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let extra = if plain { extra } else { "an argument" };
        return Some(format!(
            "{extra} is not accepted by {name}; it takes {}.",
            names()
        ));
    }
    if let Some((name, _, rule)) = known.iter().find(|(k, r, _)| *r && !given.contains_key(*k)) {
        return Some(format!("{name} is required: {rule}."));
    }
    // Put each given value alone into valid arguments, so that the generated
    // decoder of the contract decides and not a second copy of its rules.
    let sample = match name {
        "calls.start" => {
            json!({"provider":"codex","purpose":"task","title":"t","text":"t"})
        }
        "calls.continue" => json!({"call":"c","text":"t"}),
        "calls.get" | "calls.result" | "calls.cancel" => json!({"call":"c"}),
        "receipts.get" => json!({"domain":"calls","operation":"o"}),
        _ => json!({}),
    };
    let decodes = |v: &Value| match name {
        "calls.start" => valid::<CallStart>(v),
        "calls.continue" => valid::<CallContinue>(v),
        "calls.get" => valid::<CallGet>(v),
        "calls.result" => result(v),
        "calls.list" => valid::<CallList>(v),
        "calls.cancel" => valid::<CallCancel>(v),
        "receipts.get" => valid::<CallReceipt>(v),
        _ => true,
    };
    let review = given.get("purpose") == Some(&json!("review"));
    known.iter().find_map(|(key, required, rule)| {
        let value = given.get(*key)?;
        let mut one = sample.clone();
        one[*key] = value.clone();
        let blank = *required && value.as_str().is_some_and(|v| v.trim().is_empty());
        let outside = name == "calls.start"
            && match *key {
                "provider" => !provider(value.as_str().unwrap_or_default(), review),
                "account" => given.get("provider") == Some(&json!("auto")),
                "reason" => !review,
                "risk" => {
                    !review
                        || match value.as_str() {
                            Some("routine") => false,
                            Some("high") => given
                                .get("reason")
                                .and_then(Value::as_str)
                                .is_none_or(|v| v.trim().is_empty()),
                            _ => true,
                        }
                }
                _ => false,
            };
        (blank || outside || !decodes(&one)).then(|| format!("{key} is refused: {rule}."))
    })
}
fn provider(id: &str, review: bool) -> bool {
    matches!(id, "codex" | "antigravity") || (id == "auto" && review)
}

fn result(v: &Value) -> bool {
    CallResult::deserialize(v)
        .is_ok_and(|q| q.chars.is_none_or(|n| (1..=calls::MOST_CHARS).contains(&n)))
}
fn valid<T: serde::de::DeserializeOwned>(v: &Value) -> bool {
    T::deserialize(v).is_ok()
}
pub(in crate::host) fn check(
    mode: Mode,
    name: &str,
    args: &Value,
    op: Option<&str>,
) -> std::result::Result<(), &'static str> {
    if mode == Mode::List && name != "calls.list" {
        return Err("calls_list_only");
    }
    if op.is_some_and(|s| crate::id("operation", s).is_err()) {
        return Err("invalid_operation");
    }
    let write = matches!(name, "calls.start" | "calls.continue" | "calls.cancel");
    if write && op.is_none() || name == "receipts.get" && op.is_some() {
        return Err("invalid_operation");
    }
    let good = match name {
        "calls.start" => {
            let q = CallStart::deserialize(args).map_err(|_| "invalid_argument")?;
            if !provider(&q.provider, q.purpose == CallPurpose::Review) {
                return Err("provider_refused");
            }
            match q.purpose {
                CallPurpose::Review if mode != Mode::Reviews => return Err("reviews_disabled"),
                CallPurpose::Review => {
                    let (Some(base), Some(commit)) = (q.base.as_deref(), q.commit.as_deref())
                    else {
                        return Err("commit_and_base_required");
                    };
                    if !calls::full_range(base, commit) {
                        return Err("invalid_review_range");
                    }
                }
                CallPurpose::Task if q.commit.is_some() || q.base.is_some() => {
                    return Err("unexpected_range");
                }
                _ => {}
            }
            // Risk, reason and account rules can never be admitted later either.
            problem(name, args).is_none()
        }
        "calls.continue" => valid::<CallContinue>(args),
        "calls.get" => valid::<CallGet>(args),
        "calls.result" => result(args),
        "calls.list" => valid::<CallList>(args),
        "calls.cancel" => valid::<CallCancel>(args),
        "receipts.get" => valid::<CallReceipt>(args),
        _ => return Err("unsupported_action"),
    };
    good.then_some(()).ok_or("invalid_argument")
}

#[cfg(test)]
mod argument_tests {
    use super::{super::HELP, *};

    fn start(change: Value) -> Value {
        let mut q = json!({"provider":"codex","purpose":"task","title":"t","text":"t"});
        for (k, v) in change.as_object().unwrap() {
            q[k] = v.clone();
        }
        q
    }

    #[test]
    fn a_refused_argument_names_its_field_and_what_is_allowed() {
        for (change, wanted) in [
            (
                json!({"purpose":"analysis"}),
                "purpose is refused: task or review.",
            ),
            (json!({"title":" "}), "title is refused: text of 1 to 512"),
            (
                json!({"text":"x".repeat(8193)}),
                "text is refused: text of 1 to 8192",
            ),
            (json!({"text":7}), "text is refused"),
            (json!({"preset":"no spaces"}), "preset is refused"),
            (
                json!({"provider":"claude-code"}),
                "provider is refused: codex or antigravity",
            ),
            (json!({"provider":"auto"}), "provider is refused"),
            (
                json!({"risk":"high"}),
                "risk is refused: routine or high, only for purpose review",
            ),
            (json!({"reason":"r"}), "reason is refused"),
            (
                json!({"model":"x"}),
                "model is not accepted by calls.start; it takes provider, purpose",
            ),
        ] {
            let args = start(change);
            let message = problem("calls.start", &args).unwrap();
            assert!(message.starts_with(wanted), "{message}");
            assert!(check(Mode::Tasks, "calls.start", &args, Some("op")).is_err());
        }
        assert_eq!(
            problem("calls.result", &json!({"call":"c","chars":12000})),
            None
        );
        assert_eq!(
            problem("calls.result", &json!({"call":"c","chars":12001})).unwrap(),
            format!(
                "chars is refused: a number from 1 to {}.",
                calls::MOST_CHARS
            )
        );
        assert!(
            problem("calls.result", &json!({"call":"c","size":1}))
                .unwrap()
                .contains("size is not accepted by calls.result; it takes call, offset?, chars?")
        );
        assert_eq!(
            problem("calls.get", &json!({})).unwrap(),
            "call is required: the call ID returned by calls.start."
        );
        // A name or a value that could be anything is not repeated.
        for bad in [json!({"sk secret":1}), json!({"preset":"sk secret"})] {
            assert!(
                !problem("calls.start", &start(bad))
                    .unwrap()
                    .contains("secret")
            );
        }
    }

    #[test]
    fn the_table_matches_the_contract() {
        for name in [
            "calls.start",
            "calls.continue",
            "calls.get",
            "calls.result",
            "calls.list",
            "calls.cancel",
            "receipts.get",
        ] {
            let mut full = json!({});
            for (key, ..) in arguments(name) {
                full[*key] = match *key {
                    "base" => json!("a".repeat(40)),
                    "commit" => json!("b".repeat(40)),
                    "purpose" => json!("review"),
                    "domain" => json!("calls"),
                    "offset" | "after" | "chars" => json!(1),
                    "risk" => json!("high"),
                    _ => json!("codex"),
                };
            }
            assert_eq!(problem(name, &full), None, "{name}");
            assert_eq!(
                check(
                    Mode::Reviews,
                    name,
                    &full,
                    (name != "receipts.get").then_some("op")
                ),
                Ok(()),
                "{name}"
            );
        }
        assert_eq!(problem("calls.start", &start(json!({}))), None);
        for (_, _, rule) in arguments("calls.start") {
            assert!(!rule.is_empty());
        }
        assert!(HELP.contains("purpose is exactly task or review"));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            super::{answer::no, review::SELECTION_HELP},
            HELP, LIST_HELP, ROUTING,
        },
        *,
    };
    use std::collections::{BTreeMap, BTreeSet};

    /// Every `action {arguments}` of a help text. An optional one ends in `?`.
    fn named(help: &str) -> BTreeMap<&str, BTreeSet<String>> {
        let mut found = BTreeMap::new();
        for (at, _) in help.match_indices(" {") {
            let name = help[..at].rsplit(' ').next().unwrap();
            if !name.contains('.') {
                continue;
            }
            let fields = help[at + 2..].split('}').next().unwrap();
            let fields = fields.split(',').map(str::to_owned).collect();
            assert!(found.insert(name, fields).is_none(), "{name} twice");
        }
        found
    }

    fn accepted(model: &str) -> BTreeSet<String> {
        let all: Value = serde_json::from_str(include_str!("../../../../descriptor.json")).unwrap();
        let fields = all["types"][model]["fields"].as_array().unwrap();
        fields
            .iter()
            .map(|f| {
                let mark = if f["optional"] == true { "?" } else { "" };
                format!("{}{mark}", f["name"].as_str().unwrap())
            })
            .collect()
    }

    #[test]
    fn help_names_exactly_what_the_actions_accept() {
        let actions = [
            ("calls.list", "CallList"),
            ("calls.get", "CallGet"),
            ("calls.result", "CallResult"),
            ("calls.start", "CallStart"),
            ("calls.continue", "CallContinue"),
            ("calls.cancel", "CallCancel"),
        ];
        let (managed, gateway) = HELP.split_once("Older gateway form with text:").unwrap();
        let methods = named(managed);
        for name in [
            "calls.start",
            "review.start",
            "calls.list",
            "calls.inspect",
            "calls.wait",
            "calls.observe",
            "calls.result",
            "calls.capabilities",
        ] {
            assert!(methods.contains_key(name), "{name}");
        }
        assert_eq!(
            methods["calls.start"],
            super::super::input::CALL_INPUT_KEYS
                .iter()
                .filter(|k| **k != "design"
                    && **k != "capability"
                    && **k != "ask"
                    && **k != "sessions"
                    && **k != "files"
                    && **k != "root"
                    && **k != "task"
                    && **k != "base")
                .map(|k| format!("{k}?"))
                .collect()
        );
        let told = named(gateway);
        assert_eq!(
            told.keys().copied().collect::<BTreeSet<_>>(),
            actions.iter().map(|a| a.0).collect()
        );
        for (action, model) in actions.into_iter().chain([("receipts.get", "CallReceipt")]) {
            // The refusal of an argument knows exactly the same ones.
            let table: BTreeSet<_> = arguments(action)
                .iter()
                .map(|(name, required, _)| format!("{name}{}", if *required { "" } else { "?" }))
                .collect();
            assert_eq!(table, accepted(model), "{action}");
        }
        for (action, model) in actions {
            let missing: Vec<_> = accepted(model)
                .symmetric_difference(&told[action])
                .cloned()
                .collect();
            if action == "calls.start" {
                // Only told where the owner lets agents route a review.
                assert_eq!(missing, ["reason?", "risk?"]);
                assert!(ROUTING.contains("risk") && ROUTING.contains("reason"));
            } else {
                assert!(missing.is_empty(), "{action} {missing:?}");
            }
            assert_ne!(
                check(Mode::Reviews, action, &json!({}), None),
                Err("unsupported_action")
            );
        }
        let told = named(SELECTION_HELP);
        assert_eq!(told.len(), 1);
        assert_eq!(told["review.start"], accepted("SelectionRequest"));
        let list = named(LIST_HELP);
        assert_eq!(list["calls.list"], accepted("CallList"));
    }

    // The Matrix MCP server of the workers tells every agent these very words.
    #[test]
    fn result_accepts_what_the_worker_instructions_say() {
        let ask = |chars| {
            check(
                Mode::Tasks,
                "calls.result",
                &json!({"call":"c-one","chars":chars}),
                Some("read"),
            )
        };
        for chars in [1, 1000, 12000] {
            assert_eq!(ask(chars), Ok(()));
        }
        for chars in [0, 12001] {
            assert_eq!(ask(chars), Err("invalid_argument"));
        }
        assert!(HELP.contains(&format!("chars may be 1 to {}", calls::MOST_CHARS)));
    }

    #[test]
    fn short_review_ids_are_explained_before_submission() {
        let ask = |base: String, commit: String| {
            check(
                Mode::Reviews,
                "calls.start",
                &json!({"provider":"codex","purpose":"review","title":"Review",
                    "text":"Check ordering","base":base,"commit":commit}),
                Some("review-one"),
            )
        };
        for (base, commit) in [
            ("abc1234".into(), "def5678".into()),
            ("a".repeat(40), "B".repeat(64)),
            ("a".repeat(40), "A".repeat(40)),
            ("0".repeat(64), "b".repeat(64)),
            ("a".repeat(40), "g".repeat(40)),
        ] {
            let reply = no(ask(base, commit).unwrap_err());
            assert_eq!(reply["error"]["admission"], "not_submitted");
            let message = reply["error"]["message"].as_str().unwrap();
            for word in [
                "base", "commit", "distinct", "nonzero", "full", "hex", "both 40", "both 64",
            ] {
                assert!(message.contains(word), "{message}");
            }
        }
        for length in [40, 64] {
            assert_eq!(ask("a".repeat(length), "B".repeat(length)), Ok(()));
        }
    }
}
