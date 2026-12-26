#[path = "../../src/portolan/tables.rs"]
mod manifests;
use manifests::{TABLES, compare, historical};
use regex::Regex;
use std::{collections::BTreeSet, fs};

fn tables(sql: &str) -> BTreeSet<String> {
    let comments = Regex::new(r"(?s:/\*.*?\*/)|--[^\n]*|'(?:''|[^'])*'").unwrap();
    let ddl=Regex::new(r#"(?i)\b(?:create\s+table\s+(?:if\s+not\s+exists\s+)?|alter\s+table\s+\S+\s+rename\s+to\s+)(?:"([^"]+)"|\x60([^\x60]+)\x60|\[([^\]]+)\]|(\w+))"#).unwrap();
    ddl.captures_iter(&comments.replace_all(sql, " "))
        .map(|c| {
            c.iter()
                .skip(1)
                .flatten()
                .next()
                .unwrap()
                .as_str()
                .to_owned()
        })
        .collect()
}
#[test]
fn migrations_are_inventoried() {
    assert_eq!(
        tables(
            "CREATE TABLE IF NOT EXISTS \"a b\" (id int); -- create table ghost\nALTER TABLE x RENAME TO [z];"
        ),
        BTreeSet::from(["a b".into(), "z".into()])
    );
    for (db, manifest) in TABLES {
        let root = super::root().join("migrations").join(db);
        let mut sql = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "sql"))
            .map(|p| fs::read_to_string(p).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        if db == "sqlite" {
            sql.push_str(include_str!(
                "../../components/store/src/store/retired_ci.rs"
            ));
        }
        let historical = historical(db);
        compare(tables(&sql), &format!("{manifest}{historical}"));
    }
}
