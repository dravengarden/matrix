//! Read contract ported from the old agent API. Keep paging, hints,
//! Unicode windows, coalescing and selection independent of storage.
use super::*;
use serde_json::Map;
use std::collections::HashMap;
pub(super) const EVENT_WINDOW: usize = 2000;
fn arg_str<'v>(args: &'v Value, key: &str) -> Result<&'v str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        .ok_or_else(|| format!("invalid_argument: {key} must be an id string"))
}

// Name the violated bound: a bare code made callers guess and retry.
pub(super) fn arg_u64(args: &Value, key: &str, default: u64, max: u64) -> Result<u64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|value| *value <= max)
            .ok_or_else(|| format!("invalid_argument: {key} must be an integer 0..={max}")),
    }
}

// A text window larger than the bound is a request for "as much as fits":
// clamp it and let range.next continue, instead of a refusal and a retry.
pub(super) fn arg_chars(args: &Value, default: u64, max: u64) -> Result<u64, String> {
    match args.get("chars") {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|chars| *chars > 0)
            .map(|chars| chars.min(max))
            .ok_or_else(|| format!("invalid_argument: chars must be an integer 1..={max}")),
    }
}

pub(super) fn page_limit(args: &Value, default: u64, max: u64) -> Result<usize, String> {
    let limit = arg_u64(args, "limit", default, max)?;
    if limit == 0 {
        return Err(format!("invalid_argument: limit must be 1..={max}"));
    }
    usize::try_from(limit).map_err(|_| "invalid_argument".into())
}

pub(super) fn explicit_arg(args: &Value, key: &str) -> bool {
    args.get(key).is_some_and(|value| !value.is_null())
}

fn require_page(args: &Value, count: usize, limit: usize) -> Result<(), String> {
    if count > limit && !explicit_arg(args, "limit") {
        return Err("page_required".into());
    }
    Ok(())
}

fn after_id(args: &Value) -> Result<Option<&str>, String> {
    args.get("after")
        .map(|_| arg_str(args, "after"))
        .transpose()
}

fn rejected_option_hint(key: &str, allowed: &[&str]) -> &'static str {
    if key == "cursor" && (allowed.contains(&"after") || allowed.contains(&"before")) {
        " (paginate with after/before instead of cursor)"
    } else if key == "after" && !allowed.contains(&"after") && allowed.contains(&"before") {
        " (history pages backward with before; use events() for forward after)"
    } else if key == "limit" && allowed.contains(&"offset") && allowed.contains(&"chars") {
        " (window text with offset and chars instead of limit)"
    } else if key == "chars" && allowed.contains(&"max_bytes") {
        " (use max_bytes and offset instead of chars)"
    } else {
        ""
    }
}

// Name the rejected key and the accepted ones; a bare code was the most
// common reason agents retried a read with another guessed option.
fn only_keys(args: &Value, allowed: &[&str]) -> Result<(), String> {
    let Value::Object(map) = args else {
        return Err("invalid_argument: options must be an object".to_owned());
    };
    match map.keys().find(|key| !allowed.contains(&key.as_str())) {
        None => Ok(()),
        Some(key) if allowed.is_empty() => Err(format!(
            "invalid_argument: {} is not accepted; this operation takes no options",
            rejected_field(key)
        )),
        Some(key) => Err(format!(
            "invalid_argument: {} is not accepted; options are {}{}",
            rejected_field(key),
            allowed.join(", "),
            rejected_option_hint(key, allowed),
        )),
    }
}

fn rejected_field(key: &str) -> &str {
    if !key.is_empty()
        && key.len() <= 40
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        key
    } else {
        "unknown field"
    }
}
pub(super) fn optional_bool(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("invalid_argument: {key} must be a boolean")),
    }
}

/// Unicode scalar offsets, never byte slices. Explicit windows let a program
/// read a large retained value without first exceeding the broker's budget.
fn text_window(value: &mut Value, field: &str, args: &Value) -> Result<(), String> {
    let offset = usize::try_from(arg_u64(args, "offset", 0, u64::from(u32::MAX))?)
        .map_err(|_| "invalid_argument")?;
    let count = usize::try_from(arg_chars(args, 1000, 4000)?).map_err(|_| "invalid_argument")?;
    if let Some(text) = value[field].as_str() {
        let total = text.chars().count();
        // Older callers may append to an unwindowed document or treat a call
        // result as complete. Never silently turn that full read into a prefix.
        if !explicit_arg(args, "offset") && !explicit_arg(args, "chars") && total > count {
            return Err("text_window_required".into());
        }
        let offset = offset.min(total);
        let body: String = text.chars().skip(offset).take(count).collect();
        let end = offset + body.chars().count();
        value[field] = json!(body);
        value["range"] = json!({"offset":offset,"next":(end<total).then_some(end),"total":total});
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Transcript projection: chunks coalesce into messages, tool updates into
// their call, thoughts are omitted.

const EVENT_KINDS: &[&str] = &[
    "user",
    "agent",
    "tool",
    "plan",
    "permission",
    "turn_end",
    "lifecycle",
];

/// Accepts the Provider-transcript names agents guess (`assistant`,
/// `user_message`, `tool_call`, `tool_use`) for Cowboy's kinds.
fn normalize_event_kind(kind: &str) -> &str {
    match kind.strip_suffix("_message").unwrap_or(kind) {
        "assistant" => "agent",
        "tool_call" | "tool_use" => "tool",
        kind => kind,
    }
}

struct EventQuery {
    after: Option<u64>,
    before: Option<u64>,
    limit: usize,
    chars: usize,
    kinds: Vec<String>,
}

impl EventQuery {
    fn parse(args: &Value) -> Result<Self, String> {
        let optional = |key: &str| match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_u64()
                .map(Some)
                .ok_or_else(|| format!("invalid_argument: {key} must be an event seq integer")),
        };
        let invalid_kinds = |kind: &Value| {
            format!(
                "invalid_argument: kinds must be an array of {}; {kind} is not one",
                EVENT_KINDS.join(", ")
            )
        };
        let kinds = match args.get("kinds") {
            None | Some(Value::Null) => EVENT_KINDS
                .iter()
                .filter(|kind| **kind != "lifecycle")
                .map(|kind| (*kind).to_owned())
                .collect(),
            Some(Value::Array(kinds)) => kinds
                .iter()
                .map(|kind| {
                    kind.as_str()
                        .map(normalize_event_kind)
                        .filter(|kind| EVENT_KINDS.contains(kind))
                        .map(str::to_owned)
                        .ok_or_else(|| invalid_kinds(kind))
                })
                .collect::<Result<_, _>>()?,
            Some(other) => return Err(invalid_kinds(other)),
        };
        Ok(Self {
            after: optional("after")?,
            before: optional("before")?,
            limit: page_limit(args, 20, 100)?,
            chars: usize::try_from(arg_chars(args, 400, 4000)?).unwrap_or(4000),
            kinds,
        })
    }

    fn page(&self, window: &[Envelope], reached_start: bool) -> Value {
        // Select raw boundaries before folding tools across messages. Otherwise
        // reverse paging can discard a tool's final update with its older start.
        // Contiguous message chunks still count as one group, so streaming does
        // not turn a message into hundreds of tiny pages.
        let mut groups: Vec<Item> = coalesce(window, false)
            .into_iter()
            .filter(|item| self.kinds.iter().any(|kind| kind == item.kind))
            .collect();
        let (more, next, selected) = if self.after.is_some() {
            let more = groups.len() > self.limit || window.len() == EVENT_WINDOW;
            let cursor = groups
                .get(self.limit)
                .map(|item| item.seq.saturating_sub(1))
                .or_else(|| window.last().map(|event| event.seq));
            let end = cursor.map_or(window.len(), |seq| {
                window.partition_point(|event| event.seq <= seq)
            });
            (
                more,
                cursor.map(|after| json!({"after":after})),
                &window[..end],
            )
        } else {
            let more = groups.len() > self.limit || !reached_start;
            let trimmed = groups.len() > self.limit;
            groups.drain(..groups.len().saturating_sub(self.limit));
            let cursor = if trimmed {
                groups.first().map(|item| item.seq)
            } else {
                window.first().map(|event| event.seq)
            };
            let start = cursor.map_or(0, |seq| window.partition_point(|event| event.seq < seq));
            (
                more,
                cursor.map(|before| json!({"before":before})),
                &window[start..],
            )
        };
        let items: Vec<Item> = coalesce(selected, true)
            .into_iter()
            .filter(|item| self.kinds.iter().any(|kind| kind == item.kind))
            .collect();
        let more = more && next.is_some();
        json!({
            "items": items.iter().map(|item| item.view(self.chars)).collect::<Vec<_>>(),
            "reached_start": reached_start && !more,
            "more": more,
            "next": if more { next } else { None },
        })
    }
}

struct Item {
    seq: u64,
    to: u64,
    kind: &'static str,
    text: String,
    tool: Option<Map<String, Value>>,
}

impl Item {
    fn view(&self, chars: usize) -> Value {
        let mut view = json!({"seq": self.seq, "to": self.to, "kind": self.kind});
        if !self.text.is_empty() {
            let mut text: String = self.text.chars().take(chars).collect();
            if text.len() < self.text.len() {
                view["truncated"] = json!(true);
            } else {
                text = self.text.clone();
            }
            view["text"] = json!(text);
        }
        if let Some(tool) = &self.tool {
            view["tool"] = Value::Object(tool.clone());
        }
        view
    }
}

fn block_text(block: &Value) -> String {
    match block.get("type").and_then(Value::as_str) {
        Some("text") => block
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        Some(other) => format!("[{other}]"),
        None => String::new(),
    }
}

fn coalesce(window: &[Envelope], fold_tools: bool) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    let mut tools: HashMap<String, usize> = HashMap::new();
    for envelope in window {
        let seq = envelope.seq;
        let (kind, text, tool): (&'static str, String, Option<Map<String, Value>>) = match &envelope
            .event
        {
            Event::Update { update } => match update.get("sessionUpdate").and_then(Value::as_str) {
                Some("user_message_chunk") => ("user", block_text(&update["content"]), None),
                Some("agent_message_chunk") => ("agent", block_text(&update["content"]), None),
                Some(tag @ ("tool_call" | "tool_call_update")) => {
                    let id = update
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let mut fields = Map::new();
                    for (from, to) in [("title", "title"), ("status", "status"), ("kind", "kind")] {
                        if let Some(value) = update.get(from).filter(|v| !v.is_null()) {
                            fields.insert(to.into(), value.clone());
                        }
                    }
                    if fold_tools && let Some(index) = tools.get(&id).copied() {
                        let item = &mut items[index];
                        item.to = seq;
                        if let Some(tool) = &mut item.tool {
                            tool.extend(fields);
                        }
                        continue;
                    }
                    if tag == "tool_call_update" && id.is_empty() {
                        continue;
                    }
                    fields.insert("id".into(), json!(id));
                    tools.insert(id, items.len());
                    ("tool", String::new(), Some(fields))
                }
                Some("plan") => {
                    let text = update
                        .get("entries")
                        .and_then(Value::as_array)
                        .map(|entries| {
                            entries
                                .iter()
                                .map(|entry| {
                                    format!(
                                        "[{}] {}",
                                        entry["status"].as_str().unwrap_or("?"),
                                        entry["content"].as_str().unwrap_or_default()
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default();
                    ("plan", text, None)
                }
                _ => continue,
            },
            Event::PermissionRequest { tool_call, .. } => (
                "permission",
                tool_call["title"].as_str().unwrap_or_default().to_owned(),
                None,
            ),
            Event::Lifecycle { status, detail } => (
                "lifecycle",
                format!(
                    "{}{}",
                    serde_json::to_value(status)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default(),
                    detail
                        .as_ref()
                        .map(|d| format!(": {d}"))
                        .unwrap_or_default()
                ),
                None,
            ),
            Event::TurnEnd { stop_reason, .. } => ("turn_end", stop_reason.clone(), None),
            Event::PermissionResolved { .. } => continue,
        };
        if matches!(kind, "user" | "agent")
            && let Some(last) = items.last_mut()
            && last.kind == kind
        {
            last.text.push_str(&text);
            last.to = seq;
            continue;
        }
        items.push(Item {
            seq,
            to: seq,
            kind,
            text,
            tool,
        });
    }
    items
}
fn history_query(args: &Value) -> Result<(EventQuery, u64), String> {
    only_keys(args, &["before", "limit", "chars", "kinds"])?;
    let query = EventQuery::parse(args)?;
    let before = query.before.unwrap_or(i64::MAX as u64);
    if before > i64::MAX as u64 {
        return Err(format!(
            "invalid_argument: before must be an integer 0..={}",
            i64::MAX
        ));
    }
    Ok((query, before))
}

struct Search<'a> {
    query: &'a str,
    before: u64,
    limit: usize,
    chars: usize,
}

impl<'a> Search<'a> {
    fn parse(args: &'a Value) -> Result<Self, String> {
        let query = args["query"]
            .as_str()
            .filter(|q| !q.is_empty() && q.len() <= 256 && !q.contains('\0'))
            .ok_or("invalid_argument: query must be non-empty text up to 256 bytes without NUL")?;
        let before = arg_u64(args, "before", i64::MAX as u64, i64::MAX as u64)?;
        let limit = page_limit(args, 20, 64)?;
        let chars = arg_chars(args, 200, 1000)? as usize;
        if chars < query.chars().count() {
            return Err("invalid_argument: chars must be at least the query length (Unicode characters; max 1000)".into());
        }
        Ok(Self {
            query,
            before,
            limit,
            chars,
        })
    }

    fn run(self, pages: &Reader<'_>, id: &str) -> Result<Value, String> {
        let Self {
            query,
            before,
            limit,
            chars,
        } = self;
        let started = std::time::Instant::now();
        let mut matches = Vec::new();
        let mut scanned = 0;
        let mut cursor = before;
        let mut reached_start = false;
        let mut exhausted = false;
        // Scan back page by page: one 64-record page covered under 1% of a long
        // session, so most searches came back empty and agents rarely paged on.
        'pages: while scanned < SEARCH_SCAN_EVENTS && started.elapsed() < SEARCH_SCAN_TIME {
            let page = SEARCH_PAGE.min(SEARCH_SCAN_EVENTS - scanned);
            let (events, start) = pages.window(id, None, Some(cursor), page)?;
            // Pages are also bounded by bytes, so a short page is not the start.
            reached_start = start;
            for event in events.iter().rev() {
                scanned += 1;
                cursor = event.seq;
                let value = serde_json::to_value(&event.event).map_err(|_| "unavailable")?;
                if let Some((path, text, offset)) = find_text(&value, query, chars, String::new()) {
                    matches.push(json!({"seq":event.seq,"path":path,"text":text,"offset":offset,"revision":canonical_digest(&value)}));
                    if matches.len() == limit {
                        exhausted = start && event.seq == events[0].seq;
                        break 'pages;
                    }
                }
            }
            if start || events.is_empty() {
                exhausted = true;
                break;
            }
        }
        let more = !exhausted;
        Ok(
            json!({"matches":matches,"scanned":scanned,"next_before":if more {Some(cursor)} else {None},"reached_start":reached_start && !more}),
        )
    }
}

/// Records fetched per storage round trip while searching.
const SEARCH_PAGE: usize = 256;
/// Records one search call may scan before handing back `next_before`.
const SEARCH_SCAN_EVENTS: usize = 4_096;
/// Wall time one search call may spend scanning.
const SEARCH_SCAN_TIME: std::time::Duration = std::time::Duration::from_millis(1_500);

// Literal smart-case search of stored string values: a query without an
// uppercase letter ignores case. One match locates an event; it is not a claim
// that a streamed message is one stored string.
fn find_text(
    value: &Value,
    query: &str,
    chars: usize,
    path: String,
) -> Option<(String, String, usize)> {
    match value {
        Value::String(text) => {
            let found = find_smart_case(text, query)?;
            let context = 40.min(chars.saturating_sub(query.chars().count()) / 2);
            let offset = found.saturating_sub(context);
            Some((
                path,
                text.chars().skip(offset).take(chars).collect(),
                offset,
            ))
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, v)| find_text(v, query, chars, format!("{path}/{i}"))),
        Value::Object(items) => items.iter().find_map(|(k, v)| {
            find_text(
                v,
                query,
                chars,
                format!("{path}/{}", k.replace('~', "~0").replace('/', "~1")),
            )
        }),
        _ => None,
    }
}

/// Unicode scalar offset of the first match of `query` in `text`.
fn find_smart_case(text: &str, query: &str) -> Option<usize> {
    if query.chars().any(char::is_uppercase) {
        let byte = text.find(query)?;
        return Some(text[..byte].chars().count());
    }
    if query.is_ascii() {
        // ASCII bytes never occur inside a multi-byte scalar, so a match
        // always starts on a character boundary.
        let byte = text
            .as_bytes()
            .windows(query.len())
            .position(|window| window.eq_ignore_ascii_case(query.as_bytes()))?;
        return Some(text[..byte].chars().count());
    }
    let folds = |c: char| c.to_lowercase();
    let query: Vec<char> = query.chars().flat_map(folds).collect();
    let text: Vec<(usize, char)> = text
        .chars()
        .enumerate()
        .flat_map(|(at, c)| folds(c).map(move |folded| (at, folded)))
        .collect();
    text.windows(query.len())
        .find(|window| window.iter().map(|(_, c)| *c).eq(query.iter().copied()))
        .map(|window| window[0].0)
}
fn event_keys(args: &Value, other: bool) -> Result<(), String> {
    only_keys(
        args,
        if other {
            &[
                "session_id",
                "seq",
                "path",
                "offset",
                "limit",
                "chars",
                "describe",
                "expected",
            ]
        } else {
            &[
                "seq", "path", "offset", "limit", "chars", "describe", "expected",
            ]
        },
    )
}

fn event_seq(args: &Value) -> Result<u64, String> {
    let seq = args["seq"]
        .as_u64()
        .filter(|seq| *seq < i64::MAX as u64)
        .ok_or("invalid_argument: seq must be an integer from 0 to 9223372036854775806")?;
    Ok(seq)
}

fn event_page(event: Option<Envelope>, args: &Value, source: &str) -> Result<Value, String> {
    let event = event.ok_or("not_found: event seq not found in this session; use events/history/search to locate a current seq")?;
    let seq = event.seq;
    let value = serde_json::to_value(event.event).map_err(|_| "unavailable")?;
    let revision = canonical_digest(&value);
    if args
        .get("expected")
        .is_some_and(|expected| expected.as_str() != Some(revision.as_str()))
    {
        return Err("revision_conflict: the event revision changed; re-read the event without expected and use its new revision".into());
    }
    let page = json_reads::select(&value, args)?;
    Ok(json!({"seq":seq,"source":source,"revision":revision,"page":page}))
}
fn message_page(messages: &[Value], args: &Value) -> Result<Value, String> {
    let limit = page_limit(args, 20, 100)?;
    let start = after_id(args)?
        .map(|id| {
            messages
                .iter()
                .position(|message| message["id"] == id)
                .map(|index| index + 1)
                .ok_or_else(|| "invalid_cursor: after message id not found in current queue/drafts; restart without after".to_owned())
        })
        .transpose()?
        .unwrap_or(0);
    require_page(args, messages.len().saturating_sub(start), limit)?;
    let chars = arg_chars(args, 400, 4000)?;
    messages
        .iter()
        .skip(start)
        .take(limit)
        .map(|message| {
            let mut value = message.clone();
            if !explicit_arg(args, "chars")
                && value["text"]
                    .as_str()
                    .is_some_and(|text| text.chars().count() > chars as usize)
            {
                return Err("text_window_required".into());
            }
            text_window(&mut value, "text", &json!({"chars":chars}))?;
            Ok(value)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

impl Reader<'_> {
    pub(super) fn read(&self, op: &str, mut args: Value) -> Result<Value, String> {
        let method = op.strip_prefix("sessions.").ok_or("unknown_operation")?;
        if method == "list" {
            return self.list(&args);
        }
        if method == "event" {
            event_keys(&args, true)?
        }
        if method == "search" {
            only_keys(&args, &["session_id", "query", "before", "limit", "chars"])?
        }
        let key = if matches!(method, "info" | "usage") {
            "id"
        } else {
            "session_id"
        };
        let id = arg_str(&args, key)?.to_owned();
        args.as_object_mut().ok_or("invalid_argument")?.remove(key);
        self.of(&id, method, &args, true)
    }

    /// The caller has checked that `id` is the session of the binding.
    pub(super) fn read_own(&self, id: &str, op: &str, args: &Value) -> Result<Value, String> {
        let method = op.strip_prefix("session.").ok_or("unknown_operation")?;
        if method == "event" {
            event_keys(args, false)?
        }
        if method == "search" {
            only_keys(args, &["query", "before", "limit", "chars"])?
        }
        self.of(id, method, args, false)
    }

    fn of(&self, id: &str, method: &str, args: &Value, other: bool) -> Result<Value, String> {
        let check = || -> Result<(), String> {
            if !other || available(self.visible(id))? {
                Ok(())
            } else if method == "event" {
                Err("not_found: session not found or not visible; discover current IDs with matrix.sessions.list()".into())
            } else {
                Err("not_found".into())
            }
        };
        match method {
            "info" | "usage" => {
                only_keys(args, &[])?;
                check()?;
                available(self.info(id, method == "usage"))
            }
            "queue" | "drafts" | "message" => {
                if method == "message" {
                    only_keys(args, &["id", "offset", "chars"])?
                } else {
                    only_keys(args, &["after", "limit", "chars"])?
                }
                check()?;
                if method == "message" {
                    let hint = if !other {
                        "message reads queued/draft messages by string message_id (from session.queue()/session.drafts()); for transcript events by numeric seq use session.event(seq, {path: \"/update/content/text\", offset: 0, chars: 4000})"
                    } else {
                        "message reads queued/draft messages by string message_id (from sessions.queue()/sessions.drafts()); for transcript events by numeric seq use sessions.event(session_id, seq, {path: \"/update/content/text\", offset: 0, chars: 4000})"
                    };
                    let target = arg_str(args, "id").map_err(|_| {
                        format!("invalid_argument: id must be a string message_id; {hint}")
                    })?;
                    for drafts in [false, true] {
                        if let Some(mut v) =
                            available(self.messages(id, drafts, Some(target)))?.pop()
                        {
                            text_window(&mut v, "text", args)?;
                            return Ok(v);
                        }
                    }
                    return Err(format!("not_found: {hint}"));
                }
                message_page(
                    &available(self.messages(id, method == "drafts", None))?,
                    args,
                )
            }
            "history" | "events" => {
                let history = method == "history";
                let q = if history {
                    history_query(args)?.0
                } else {
                    only_keys(args, &["after", "before", "limit", "chars", "kinds"])?;
                    EventQuery::parse(args)?
                };
                check()?;
                let (events, start) = self.window(
                    id,
                    q.after,
                    q.before,
                    if history { 64 } else { EVENT_WINDOW },
                )?;
                let mut value = q.page(&events, start);
                if history {
                    value["source"] = json!("durable")
                }
                Ok(value)
            }
            "event" => {
                let seq = event_seq(args)?;
                check()?;
                let (mut events, _) = self.window(id, seq.checked_sub(1), Some(seq + 1), 1)?;
                event_page(events.pop().filter(|e| e.seq == seq), args, "durable")
            }
            "search" => {
                let search = Search::parse(args)?;
                check()?;
                let mut result = search.run(self, id)?;
                result["source"] = json!("durable");
                Ok(result)
            }
            _ => Err("unknown_operation".into()),
        }
    }

    fn list(&self, args: &Value) -> Result<Value, String> {
        only_keys(
            args,
            &[
                "status",
                "limit",
                "after",
                "query",
                "provider",
                "machine",
                "workspace",
            ],
        )?;
        let query = match args.get("query") {
            None => None,
            Some(Value::String(text))
                if !text.trim().is_empty() && text.len() <= 256 && !text.contains('\0') =>
            {
                Some(text.to_lowercase())
            }
            _ => {
                return Err(
                    "invalid_argument: query must be non-empty text up to 256 bytes".into(),
                );
            }
        };
        let mut exact = Vec::new();
        for key in ["provider", "machine", "workspace"] {
            if args.get(key).is_some() {
                exact.push((key, arg_str(args, key)?.to_owned()));
            }
        }
        let status = match args.get("status") {
            None | Some(Value::Null) => None,
            Some(Value::String(status)) if status.len() <= 32 => Some(status.as_str()),
            Some(_) => {
                return Err("invalid_argument: status must be a string of at most 32 bytes".into());
            }
        };
        let limit = page_limit(args, 50, 200)?;
        let after = after_id(args)?;
        let mut sessions = Vec::new();
        for id in available(self.ids(after.unwrap_or_default()))? {
            if !available(self.visible(&id))? {
                continue;
            }
            let view = available(self.info(&id, false))?;
            if status.is_some_and(|s| view["status"] != s)
                || exact.iter().any(|(key, v)| view[*key] != *v)
                || query.as_ref().is_some_and(|q| {
                    !["id", "title", "cwd", "provider", "machine", "workspace"]
                        .iter()
                        .any(|k| {
                            view[*k]
                                .as_str()
                                .is_some_and(|s| s.to_lowercase().contains(q))
                        })
                })
            {
                continue;
            }
            sessions.push(view);
            if sessions.len() > limit {
                break;
            }
        }
        let next = (sessions.len() > limit).then(|| {
            sessions.truncate(limit);
            sessions[limit - 1]["id"].clone()
        });
        Ok(json!({"sessions": sessions, "next": next}))
    }
}
pub(super) fn bounded(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

// Keep the session-read branches of the old call_error, in the gateway envelope.
pub(super) fn failure(op: &str, echo: &str, error: &str) -> Value {
    let (code, detail) = error.split_once(": ").unwrap_or((error, ""));
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!(": {}", bounded(detail, 1200))
    };
    let topic = op.split('.').next().unwrap_or(op);
    let help = format!(r#"see matrix_read({{help:"{topic}"}})"#);
    let hint=match code {
        "invalid_argument"|"not_found"|"invalid_cursor"=>{
            let guidance=match (code,detail.is_empty()){
                ("invalid_cursor",true)=>"use the last returned cursor or a valid offset; restart without after/before/offset if the selection changed; ",
                ("not_found",true)=>"discover the current visible IDs or JSON shape before retrying; ",
                _=>""
            };
            format!("; received {}; {guidance}{help}",bounded(echo,300))
        }
        "revision_conflict"=>"; re-read the current revision and rebase the intended change or selection before retrying".into(),
        "unavailable"=>"; the dependency or capacity is temporarily unavailable; check matrix_status and try later; use the original operation/receipt for a submitted write".into(),
        "selection_too_large" => "; pass {describe:true} first, then a deeper path or smaller limit/chars".into(),
        "page_required" => "; pass an explicit limit and continue from the returned cursor".into(),
        "text_window_required"=>"; pass {chars:1000} (max 4000; calls.result up to 12000, auto-fitted to 16 KiB); a single text read also takes {offset} and continues from range.next".into(),
        _ if !detail.is_empty()=>String::new(),
        _=>format!("; check the current state and {help} before retrying")
    };
    refused(code, &format!("{op}: {code}{detail}{hint}"))
}
