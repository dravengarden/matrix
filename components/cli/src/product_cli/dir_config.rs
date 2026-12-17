//! Directory defaults written as JSONC. Comments and trailing commas end here:
//! what is validated, sent and stored is canonical strict JSON, so every later
//! digest covers bytes that another reader parses the same way.
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use clap::Subcommand;
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::portolan::compiler::{canonical, closed_json};

use super::{Client, ConnectArgs, directory_defaults_path};
use crate::session_folders::defaults;

/// Fields a file may set. The store knows two more: `default_agent_id` has its
/// own editor with a concurrency check, and `_agent_epoch` is internal.
const FIELDS: &[&str] = &[
    "project",
    "machine",
    "runtime_machine",
    "provider",
    "preset",
    "review_directory",
    "language_servers",
    "mcp_bindings",
];
const BINDING_FIELDS: &[&str] = &["name", "plugin_id", "tools", "sources"];
const MAX_BYTES: u64 = 64 * 1024;
/// The fields need four levels; the rest lets a misplaced one be named.
const MAX_DEPTH: usize = 8;

#[derive(Subcommand)]
pub(super) enum ConfigCommand {
    /// Validate a JSONC file offline and print its canonical strict JSON.
    Check {
        /// The file, or `-` for standard input.
        file: PathBuf,
    },
    /// Validate a JSONC file, then set exactly the fields it names.
    ///
    /// A field the file leaves out keeps its current value; null blocks
    /// inheritance. `matrix dir set DIRECTORY FIELD --inherit` restores it.
    Apply {
        directory: String,
        /// The file, or `-` for standard input.
        file: PathBuf,
    },
}

pub(super) async fn run(connect: &ConnectArgs, command: ConfigCommand) -> Result<()> {
    match command {
        ConfigCommand::Check { file } => println!("{}", canonical(&load(&file)?)),
        ConfigCommand::Apply { directory, file } => {
            let path = directory_defaults_path(&directory)?;
            let values = load(&file)?;
            let client = Client::new(connect)?;
            let body = json!({ "values": values });
            client.expect(Method::PATCH, &path, Some(&body)).await?;
            let effective = client.expect(Method::GET, &path, None).await?;
            if let Some(note) = serde_json::from_str::<Value>(&effective)
                .ok()
                .and_then(|effective| narrowed(&values, &effective))
            {
                eprintln!("{note}");
            }
            println!("{effective}");
        }
    }
    Ok(())
}

fn load(file: &Path) -> Result<Value> {
    let mut text = String::new();
    let source: Box<dyn std::io::Read> = if file == Path::new("-") {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(file).with_context(|| format!("open {}", file.display()))?)
    };
    source
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .with_context(|| format!("read {}", file.display()))?;
    if text.len() as u64 > MAX_BYTES {
        bail!("{}: larger than {MAX_BYTES} bytes", file.display());
    }
    compile(&text).map_err(|problems| {
        let mut message = String::from("invalid directory config");
        for problem in problems {
            let (line, column) = position(&text, problem.offset);
            let _ = write!(
                message,
                "\n{}:{line}:{column}: {}",
                file.display(),
                problem.message
            );
        }
        anyhow::anyhow!(message)
    })
}

/// An ancestor directory can only shrink `mcp_bindings`; say so when it did.
fn narrowed(requested: &Value, effective: &Value) -> Option<String> {
    let parse = |value: &Value| value.as_str().map(defaults::mcp_bindings);
    let requested = parse(requested.get("mcp_bindings")?)?.ok()?;
    let effective = parse(&effective["values"]["mcp_bindings"])
        .and_then(Result::ok)
        .unwrap_or_default();
    (requested != effective).then(|| {
        format!(
            "warning: a parent directory limits mcp_bindings; new sessions get {}. \
             Extend the parent's mcp_bindings first, or remove the extra entries here.",
            if effective.is_empty() {
                "none".to_owned()
            } else {
                json!(effective).to_string()
            }
        )
    })
}

#[derive(Debug, PartialEq, Eq)]
struct Problem {
    offset: usize,
    message: String,
}

fn problem(offset: usize, message: impl Into<String>) -> Problem {
    Problem {
        offset,
        message: message.into(),
    }
}

/// One-based line and column, counted in characters.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..text.floor_char_boundary(offset)];
    let start = before.rfind('\n').map_or(0, |newline| newline + 1);
    (
        before.matches('\n').count() + 1,
        before[start..].chars().count() + 1,
    )
}

/// The sparse defaults a JSONC file sets, as the store accepts them.
fn compile(text: &str) -> Result<Value, Vec<Problem>> {
    let strict = strict_json(text).map_err(|error| vec![error])?;
    // The closed parser refuses without a location, so find syntax errors and
    // repeated names first.
    if let Err(error) = serde_json::from_str::<serde::de::IgnoredAny>(&strict) {
        let start: usize = strict
            .split_inclusive('\n')
            .take(error.line().saturating_sub(1))
            .map(str::len)
            .sum();
        let message = error.to_string();
        let message = message
            .rsplit_once(" at line ")
            .map_or(message.as_str(), |(reason, _)| reason);
        return Err(vec![problem(
            start + error.column().saturating_sub(1),
            message,
        )]);
    }
    let names = Names::scan(&strict).map_err(|error| vec![error])?;
    let value = closed_json(strict.as_bytes()).map_err(|error| {
        vec![problem(
            0,
            format!(
                "{}: only NFC text and safe integers are accepted",
                error.hint()
            ),
        )]
    })?;
    let Value::Object(fields) = value else {
        return Err(vec![problem(
            first(&strict),
            "expected one object of directory defaults",
        )]);
    };
    let mut problems = Vec::new();
    let mut compiled = Map::new();
    for (field, value) in fields {
        let offset = names.find(&[&field]);
        match compile_field(&field, value, offset, &names) {
            Ok(value) => {
                compiled.insert(field, value);
            }
            Err(found) => problems.extend(found),
        }
    }
    if compiled.is_empty() && problems.is_empty() {
        problems.push(problem(
            first(&strict),
            format!("no field is set; expected any of {}", FIELDS.join(", ")),
        ));
    }
    if !problems.is_empty() {
        problems.sort_by_key(|problem| problem.offset);
        return Err(problems);
    }
    Ok(Value::Object(compiled))
}

fn first(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

fn compile_field(
    field: &str,
    value: Value,
    offset: usize,
    names: &Names,
) -> Result<Value, Vec<Problem>> {
    if !FIELDS.contains(&field) {
        return Err(vec![problem(offset, unknown_field(field))]);
    }
    let value = match (field, value) {
        (_, Value::Null) => Value::Null,
        ("mcp_bindings", Value::Array(bindings)) => {
            let problems = binding_problems(&bindings, names);
            if !problems.is_empty() {
                return Err(problems);
            }
            Value::String(canonical(&Value::Array(bindings)))
        }
        ("mcp_bindings", _) => {
            return Err(vec![problem(
                offset,
                "\"mcp_bindings\" must be a list of {name, plugin_id, tools, sources?}, or null to block inheritance",
            )]);
        }
        ("language_servers", Value::Bool(on)) => {
            return Err(vec![problem(
                offset,
                format!(
                    "\"language_servers\" must be \"on\" or \"off\"; write \"{}\"",
                    if on { "on" } else { "off" }
                ),
            )]);
        }
        (_, Value::String(text)) => Value::String(text),
        (_, _) => {
            return Err(vec![problem(
                offset,
                format!("\"{field}\" must be a string, or null to block inheritance"),
            )]);
        }
    };
    // The store's own rules decide; this file adds no second set.
    let mut one = Map::new();
    one.insert(field.into(), value);
    let one = Value::Object(one);
    defaults::parse(&one)
        .map_err(|error| vec![problem(offset, format!("\"{field}\": {error}"))])?;
    Ok(one[field].clone())
}

fn unknown_field(field: &str) -> String {
    let reason = match field {
        "default_agent_id" => {
            "\"default_agent_id\" is set in the directory's Agent settings, not here".to_owned()
        }
        "git_remote" => "\"git_remote\" never grants access; name the Plugins in \"mcp_bindings\" \
                         and the directory that owns them"
            .to_owned(),
        "mcpServers" | "mcp_servers" => {
            "a directory default starts no command; publish the server as an MCP Plugin and \
             select it in \"mcp_bindings\""
                .to_owned()
        }
        _ => format!(
            "unknown field \"{field}\", which nothing would enforce{}",
            suggestion(field, FIELDS)
        ),
    };
    format!("{reason}. Fields: {}", FIELDS.join(", "))
}

fn suggestion(input: &str, known: &[&str]) -> String {
    crate::config::closest(input, known)
        .map_or_else(String::new, |found| format!("; did you mean \"{found}\"?"))
}

fn binding_problems(bindings: &[Value], names: &Names) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (index, binding) in bindings.iter().enumerate() {
        let index = index.to_string();
        let at = names.find(&["mcp_bindings", &index]);
        let Some(binding) = binding.as_object() else {
            problems.push(problem(
                at,
                "a binding must be an object {name, plugin_id, tools, sources?}",
            ));
            continue;
        };
        for field in binding.keys() {
            if BINDING_FIELDS.contains(&field.as_str()) {
                continue;
            }
            let reason = match field.as_str() {
                "generation_digest" | "version" => {
                    "a directory default follows the generation installed on the execution \
                     Machine; pin one session with `matrix api PUT /api/sessions/ID/mcp-bindings`"
                        .to_owned()
                }
                "command" | "args" | "env" | "url" => {
                    "a binding starts no command; it selects an installed MCP Plugin by \
                     \"plugin_id\""
                        .to_owned()
                }
                "idle_stop_sec" => "idle servers stop after the Device setting \
                                    execution.mcp_idle_stop_sec, not per directory"
                    .to_owned(),
                _ => format!(
                    "nothing would enforce it{}",
                    suggestion(field, BINDING_FIELDS)
                ),
            };
            problems.push(problem(
                names.find(&["mcp_bindings", &index, field]),
                format!("unknown binding field \"{field}\": {reason}"),
            ));
        }
        for field in ["name", "plugin_id", "tools"] {
            if !binding.contains_key(field) {
                problems.push(problem(at, format!("this binding needs \"{field}\"")));
            }
        }
    }
    problems
}

/// Comments and trailing commas become spaces, so every byte keeps its offset.
fn strict_json(text: &str) -> Result<String, Problem> {
    let mut bytes = text.as_bytes().to_vec();
    // The last bytes that are neither blank nor comment.
    let mut comma = None;
    let mut previous = b' ';
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                (previous, comma) = (b'"', None);
            }
            b'/' if matches!(bytes.get(at + 1), Some(b'/' | b'*')) => {
                let line = bytes[at + 1] == b'/';
                let rest = &text[at + 2..];
                let length = if line {
                    rest.find('\n').unwrap_or(rest.len()) + 2
                } else {
                    rest.find("*/")
                        .ok_or_else(|| problem(at, "this comment never ends; add */"))?
                        + 4
                };
                for byte in &mut bytes[at..at + length] {
                    if !matches!(byte, b'\n' | b'\r') {
                        *byte = b' ';
                    }
                }
                at += length;
                continue;
            }
            b',' => {
                // `[,]` and `[1,,]` stay errors.
                comma = (!matches!(previous, b'[' | b'{' | b',' | b' ')).then_some(at);
                previous = b',';
            }
            byte if byte.is_ascii_whitespace() => {}
            byte => {
                if matches!(byte, b']' | b'}')
                    && let Some(comma) = comma
                {
                    bytes[comma] = b' ';
                }
                (previous, comma) = (byte, None);
            }
        }
        at += 1;
    }
    String::from_utf8(bytes).map_err(|error| problem(0, error.to_string()))
}

/// Where every object name and list item of one valid JSON text starts.
#[derive(Default)]
struct Names(HashMap<Vec<String>, usize>);

impl Names {
    /// Refuses a repeated name and nesting past `MAX_DEPTH`, which also bounds
    /// this walk: a valid text may nest as deep as it is long.
    fn scan(text: &str) -> Result<Self, Problem> {
        let mut names = Self::default();
        names.value(text, &mut 0, &mut Vec::new())?;
        Ok(names)
    }

    fn find(&self, path: &[&str]) -> usize {
        let path: Vec<String> = path.iter().map(|name| (*name).to_owned()).collect();
        self.0.get(&path).copied().unwrap_or(0)
    }

    fn value(&mut self, text: &str, at: &mut usize, path: &mut Vec<String>) -> Result<(), Problem> {
        skip(text, at);
        let bytes = text.as_bytes();
        let Some(&open) = bytes.get(*at) else {
            return Ok(());
        };
        if !matches!(open, b'{' | b'[') {
            scalar(text, at);
            return Ok(());
        }
        if path.len() >= MAX_DEPTH {
            return Err(problem(
                *at,
                format!("nested deeper than {MAX_DEPTH} levels, which no field needs"),
            ));
        }
        *at += 1;
        let mut index = 0_usize;
        loop {
            skip(text, at);
            match bytes.get(*at) {
                None => return Ok(()),
                Some(b'}' | b']') => {
                    *at += 1;
                    return Ok(());
                }
                Some(b',') => {
                    *at += 1;
                    continue;
                }
                Some(_) => {}
            }
            let start = *at;
            let name = if open == b'{' {
                let name = scalar(text, at);
                skip(text, at);
                // The colon: the text is already known to be valid.
                *at += 1;
                serde_json::from_str(name).unwrap_or_default()
            } else {
                index += 1;
                (index - 1).to_string()
            };
            path.push(name);
            if self.0.insert(path.clone(), start).is_some() {
                let name = path.last().map_or("", String::as_str);
                return Err(problem(start, format!("\"{name}\" is set twice; keep one")));
            }
            self.value(text, at, path)?;
            path.pop();
        }
    }
}

fn skip(text: &str, at: &mut usize) {
    while text
        .as_bytes()
        .get(*at)
        .is_some_and(u8::is_ascii_whitespace)
    {
        *at += 1;
    }
}

/// Step over one string, number or word.
fn scalar<'a>(text: &'a str, at: &mut usize) -> &'a str {
    let bytes = text.as_bytes();
    let start = *at;
    if bytes[start] == b'"' {
        *at += 1;
        while bytes.get(*at).is_some_and(|byte| *byte != b'"') {
            *at += if bytes[*at] == b'\\' { 2 } else { 1 };
        }
        *at += 1;
    } else {
        while bytes
            .get(*at)
            .is_some_and(|byte| !matches!(byte, b',' | b'}' | b']') && !byte.is_ascii_whitespace())
        {
            *at += 1;
        }
    }
    *at = (*at).min(bytes.len());
    &text[start..*at]
}

#[cfg(test)]
mod tests;
