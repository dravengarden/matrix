//! `plugins.install`: a question to the person, who decides in the app.
use super::{
    Operation, Part, Write,
    errors::{Error, argument, only_keys, text},
};
use crate::join::control::installs::Source;
use serde_json::{Value, json};

pub(super) const PART: Part = Part {
    open: |door| door.root.asks_for_extensions(),
    operations: &[Operation {
        name: "plugins.install",
        write: true,
        input: INPUT,
    }],
    answer: |write| Box::pin(ask(write)),
};

const INPUT: &str = "{machine:string,reason:string} and one source: {plugin:string,version:string,digest:string} of the catalog, {url:string} (public https address, only with Full access) or {file:string} (path in your workspace). The source is one signed extension envelope of at most 2 MiB. It installs nothing: the file is checked, then a person sees your reason and decides in the app within 24 hours. One open question per session, three an hour. Today a workspace extension of any publisher and a Machine browser of a publisher in the catalog can be installed; MCP servers come later. status pending with phase waiting_for_person: end your turn, a message comes when it is decided";

async fn ask(write: Write) -> Value {
    let (machine, source, reason) = match wanted(&write.input) {
        Ok(asked) => asked,
        Err(error) => return write.refused(error),
    };
    let Some(peers) = write.door.peers.upgrade() else {
        return write.refused("unavailable".into());
    };
    let order = write.order(json!({"machine_id":machine}));
    match peers
        .request_extension(order, &machine, source, &reason)
        .await
    {
        Ok(()) => write.settled(None),
        Err((code, detail)) => write.refused(Error {
            code: code.into(),
            detail: Some(detail),
        }),
    }
}

fn wanted(input: &Value) -> Result<(String, Source, String), Error> {
    only_keys(
        input,
        &[
            "machine", "reason", "plugin", "version", "digest", "url", "file",
        ],
    )?;
    let line = |key: &str, most: usize| {
        input[key]
            .as_str()
            .filter(|text| !text.is_empty() && text.len() <= most)
            .map(str::to_owned)
            .ok_or_else(|| argument(format!("{key} must be a text of at most {most} bytes")))
    };
    let named = |key: &str| text(input, key).map(str::to_owned);
    let has = |key: &str| !input[key].is_null();
    let source = match (has("plugin"), has("url"), has("file")) {
        (true, false, false) => Source::Catalog {
            plugin: named("plugin")?,
            version: named("version")?,
            digest: named("digest")?,
        },
        (false, true, false) if !has("version") && !has("digest") => {
            Source::Url(line("url", 2048)?)
        }
        (false, false, true) if !has("version") && !has("digest") => {
            Source::File(line("file", 1024)?)
        }
        _ => {
            return Err(argument(
                "give exactly one source: plugin with version and digest, url or file",
            ));
        }
    };
    Ok((named("machine")?, source, line("reason", 2000)?))
}
