use super::*;
use serde_json::{Value, json};

fn fixture(input: Value) -> Value {
    let state = SessionFolders {
        folders: serde_json::from_value(input["folders"].clone()).unwrap(),
        placement: serde_json::from_value(input["placement"].clone()).unwrap(),
        ..Default::default()
    };
    let display: Vec<_> = input["queries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| {
            state.display_folder(
                &FolderActor::local(),
                q["session"].as_str().unwrap(),
                q["project"].as_str(),
            )
        })
        .collect();
    let sessions = state.placement.keys().cloned().collect();
    let snapshot = project_folders_value(input.clone(), &sessions, |owner| owner.is_none());
    let answer = json!({"display":display,"snapshot":snapshot});
    json!({"input":input,"bytes":answer.to_string()})
}

fn fixtures() -> Vec<Value> {
    let trashed = json!({"id":"old","name":"Old","parent":null,"position":-1,"project":"🦀","trashed_at_ms":1});
    let first = json!({"id":"new","name":"新規","parent":null,"position":2,"project":"🦀","defaults":{"project":null,"provider":"fixture"}});
    let second = json!({"id":"other","name":"Other","parent":"new","position":3,"project":"🦀"});
    let queries = json!([{"session":"s-1","project":"🦀"},{"session":"s-2","project":"🦀"},{"session":"s-3","project":"🦀"},{"session":"s-4","project":"🦀"},{"session":"s-5","project":null},{"session":"s-6","project":"other"}]);
    let placement = json!({"s-2":"","s-1":"old","s-3":"gone","s-5":"other"});
    let mut cases = vec![];
    for folders in [
        json!([]),
        json!([trashed]),
        json!([trashed, first, second]),
        json!([second, first]),
    ] {
        cases.push(fixture(
            json!({"folders":folders,"placement":placement,"queries":queries}),
        ));
    }
    let full:Vec<_>=(0..FOLDER_CAP).map(|i|json!({"id":format!("f-{i}"),"name":"Label","parent":null,"position":i,"project":null})).collect();
    cases.push(fixture(json!({"folders":full,"placement":{"last":"f-511"},"queries":[{"session":"last","project":null}]})));
    cases.push(fixture(json!({"folders":[],"placement":{},"queries":[]})));
    cases
}

#[test]
fn folder_display_oracle() {
    let cases = fixtures();
    println!("{}", serde_json::to_string(&cases).unwrap());
    let records: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../actors/folder-views/tests/oracle.json"
    )))
    .unwrap();
    assert_eq!(cases, records);
}
