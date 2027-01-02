//! sync.read and sync.apply: the folders, both orders and the titles of the
//! session list, in the shapes of the old page. Its routes carry a change out.
use super::{
    Door, Operation, Part, Write,
    edits::{id, ids},
    errors::{Error, argument, only_keys, text},
    page, sessions, wide,
};
use serde_json::{Map, Value, json};

/// Every session that is named is looked up, so one change names no more.
const MOST: usize = 256;

pub(super) const PART: Part = Part {
    open: |door| door.root.acts_on_sessions(),
    operations: &[Operation {
        name: "sync.apply",
        write: true,
        input: "{state:string,name:string,args:unknown}. title: rename {session_id,title}. order: reorder {order:string[]} of sessions. workspace-order: reorder {order:string[]} of session:<id> | draft:<id>; a reorder moves the named ones among themselves and adds new ones at the end. folders: create {id,name,parent?,project?,defaults?}; rename {id,name}; move {id,parent:string|null}; reorder {parent?,order}; bind {id,project:string|null}; place {session_ids,folder:string|null}; remove {id}, what was directly inside goes one level up; defaults {id,values,inherit?}. At most 256 sessions at once",
    }],
    answer: |write| Box::pin(answer(write)),
};

fn state(input: &Value) -> Result<&str, Error> {
    let state = text(input, "state")?;
    match state {
        "title" | "order" | "workspace-order" | "folders" => Ok(state),
        _ if state.starts_with("queue:") => Err(argument(
            "read a queue with sessions.queue and change it with queue.*",
        )),
        _ if state.starts_with("mobile-review:") => Err(argument(
            "the tabs and comparison of a Review are not shared here. docs.present shows a text document",
        )),
        _ => Err(argument(
            "state must be title, order, workspace-order or folders",
        )),
    }
}

pub(super) async fn read(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["state"])?;
    let state = state(input)?;
    if state == "title" {
        let all = page::sessions(door).await?;
        let titled = all.iter().filter_map(|row| {
            let (session, title) = (row["session"].as_str()?, row["title"].as_str()?);
            Some((session.to_owned(), json!(title)))
        });
        return Ok(Value::Object(titled.collect()));
    }
    let mut now = page::get(door, "/v1/folders").await?;
    Ok(match state {
        "order" => now["sessions"].take(),
        "workspace-order" => now["rows"].take(),
        _ => folders(&now),
    })
}

fn folders(now: &Value) -> Value {
    let rows = |key: &str| now[key].as_array().into_iter().flatten();
    let all: Vec<_> = rows("folders")
        .enumerate()
        .map(|(position, folder)| {
            let trashed = &folder["trashed_ms"];
            // A folder in the Trash has no project, so another one can take it.
            let project = trashed.is_null().then(|| &folder["project"]);
            let mut one = json!({"id":folder["id"],"name":folder["name"],"parent":folder["parent"],
                "position":position,"project":project});
            if let Some(values) = folder["defaults"].as_array() {
                let values = values.iter().filter_map(|one| {
                    Some((one["field"].as_str()?.to_owned(), one["value"].clone()))
                });
                one["defaults"] = Value::Object(values.collect());
            }
            if !trashed.is_null() {
                one["trashed_at_ms"] = trashed.clone();
            }
            one
        })
        .collect();
    let places: Map<_, _> = rows("places")
        .filter_map(|place| {
            let folder = place["folder"].as_str().unwrap_or_default();
            Some((place["session"].as_str()?.to_owned(), json!(folder)))
        })
        .collect();
    json!({"folders":all,"placement":places})
}

async fn answer(mut write: Write) -> Value {
    let input = &write.input;
    let parsed = only_keys(input, &["state", "name", "args"])
        .and_then(|()| Ok((state(input)?.to_owned(), text(input, "name")?.to_owned())));
    let (state, name) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => return sessions::wrong(&write, error),
    };
    if state == "title" && name == "rename" {
        write.input = write.input["args"].take();
        write.name = "sessions.rename".into();
        return (sessions::PART.answer)(write).await;
    }
    arrange(&write, &state, &name)
        .await
        .unwrap_or_else(|refusal| refusal)
}

async fn arrange(write: &Write, state: &str, name: &str) -> Result<Value, Value> {
    let wrong = |error| sessions::wrong(write, error);
    let args = &write.input["args"];
    let named = match (state, name) {
        ("order", "reorder") => ids(args, "order").map_err(wrong)?,
        ("folders", "place") => ids(args, "session_ids").map_err(wrong)?,
        // A folder and a row of the list hold sessions of every Machine.
        _ => {
            wide::everywhere(write)?;
            Vec::new()
        }
    };
    if named.len() > MOST {
        return Err(wrong(argument("name at most 256 sessions at once")));
    }
    for session in &named {
        sessions::target(write, session)?;
    }
    let change = match state {
        "folders" => folder(name, args).map_err(wrong)?,
        _ if name == "reorder" => order(write, state, args).await?,
        _ => {
            return Err(wrong(argument(
                "title takes rename, the two orders take reorder",
            )));
        }
    };
    wide::arranged(write, change).await
}

/// The stored order with the named ones moved among themselves, as before.
async fn order(write: &Write, state: &str, args: &Value) -> Result<Value, Value> {
    let wrong = |error| sessions::wrong(write, error);
    only_keys(args, &["order"]).map_err(wrong)?;
    let keys = args["order"].as_array().and_then(|keys| {
        let keys = keys.iter().map(|key| key.as_str().map(str::to_owned));
        keys.collect::<Option<Vec<_>>>()
    });
    let keys = keys.ok_or_else(|| wrong(argument("order must be an array of strings")))?;
    let (list, tag) = match state {
        "order" => ("sessions", "sort_sessions"),
        _ => ("rows", "sort_rows"),
    };
    let now = page::get(&write.door, "/v1/folders").await;
    let now = now.map_err(|error| write.refused(error))?;
    let now: Vec<String> = now[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|key| key.as_str().map(str::to_owned))
        .collect();
    Ok(json!({"tag":tag,"order":merged(now, keys)}))
}

fn merged(mut now: Vec<String>, named: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let named: Vec<_> = named
        .into_iter()
        .filter(|key| seen.insert(key.clone()))
        .collect();
    let known: std::collections::HashSet<_> = now.iter().cloned().collect();
    let (old, new): (Vec<_>, Vec<_>) = named.into_iter().partition(|key| known.contains(key));
    let mut old = old.into_iter();
    for key in now.iter_mut().filter(|key| seen.contains(*key)) {
        if let Some(next) = old.next() {
            *key = next;
        }
    }
    now.extend(new);
    now
}

fn folder(name: &str, args: &Value) -> Result<Value, Error> {
    let keys: &[&str] = match name {
        "create" => &["id", "name", "parent", "project", "defaults"],
        "rename" => &["id", "name"],
        "move" => &["id", "parent"],
        "reorder" => &["parent", "order"],
        "bind" => &["id", "project"],
        "place" => &["session_ids", "folder"],
        "remove" => &["id"],
        "defaults" => &["id", "values", "inherit"],
        _ => {
            return Err(argument(
                "folders takes create, rename, move, reorder, bind, place, remove or defaults",
            ));
        }
    };
    only_keys(args, keys)?;
    let tag = match name {
        "reorder" => "sort",
        "place" => "file",
        name => name,
    };
    let mut change = json!({"tag":tag});
    if keys.contains(&"id") {
        change["id"] = json!(id(args, "id")?);
    }
    for (from, to) in [
        ("name", "name"),
        ("parent", "parent"),
        ("project", "project"),
        ("folder", "folder"),
        ("order", "order"),
        ("session_ids", "sessions"),
    ] {
        if !args[from].is_null() {
            change[to] = args[from].clone();
        }
    }
    match name {
        "create" => {
            if let Some(values) = args.get("defaults").filter(|values| **values != json!({})) {
                change["defaults"] = wide::settings(values)?;
            }
        }
        "defaults" => {
            change["values"] = wide::settings(&args["values"])?;
            change["inherit"] = args.get("inherit").cloned().unwrap_or_else(|| json!([]));
        }
        _ => {}
    }
    Ok(change)
}

#[cfg(test)]
#[test]
fn a_reorder_moves_only_what_it_names() {
    let all = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(merged(all("a b c d"), all("d x b d")), all("a d c b x"));
}
