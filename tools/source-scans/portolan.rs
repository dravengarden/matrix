#[path = "../../src/portolan/tables.rs"]
mod manifests;
use manifests::{TABLES, compare, historical};
use std::{collections::BTreeSet, fs};

/// Comments and texts say nothing about tables.
fn code(mut sql: &str) -> String {
    let mut out = String::new();
    while let Some(first) = sql.chars().next() {
        let end = if let Some(comment) = sql.strip_prefix("/*") {
            comment.find("*/").map(|at| at + 4)
        } else if sql.starts_with("--") {
            Some(sql.find('\n').unwrap_or(sql.len()))
        } else if first == '\'' {
            // A doubled quote reads as two texts next to each other.
            sql[1..].find('\'').map(|at| at + 2)
        } else {
            None
        };
        if let Some(end) = end {
            out.push(' ');
            sql = &sql[end..];
        } else {
            out.push(first);
            sql = &sql[first.len_utf8()..];
        }
    }
    out
}

/// What follows these words, in any case and with any space between them.
fn after<'a>(mut sql: &'a str, words: &[&str]) -> Option<&'a str> {
    for word in words {
        let start = sql.get(..word.len())?;
        let rest = &sql[word.len()..];
        sql = rest.trim_start();
        if !start.eq_ignore_ascii_case(word) || sql.len() == rest.len() {
            return None;
        }
    }
    Some(sql)
}

fn name(sql: &str) -> Option<&str> {
    let close = match sql.chars().next()? {
        '"' => '"',
        '`' => '`',
        '[' => ']',
        _ => {
            let end = sql.find(|c: char| !c.is_alphanumeric() && c != '_');
            return Some(&sql[..end.unwrap_or(sql.len())]).filter(|name| !name.is_empty());
        }
    };
    sql[1..].split_once(close).map(|(name, _)| name)
}

fn tables(sql: &str) -> BTreeSet<String> {
    let sql = code(sql);
    let mut before = ' ';
    let mut found = BTreeSet::new();
    for (at, now) in sql.char_indices() {
        let inside = before.is_alphanumeric() || before == '_';
        before = now;
        if inside {
            continue;
        }
        let here = &sql[at..];
        // Only ALTER TABLE has RENAME TO.
        let named = after(here, &["create", "table"])
            .map(|rest| after(rest, &["if", "not", "exists"]).unwrap_or(rest))
            .or_else(|| after(here, &["rename", "to"]));
        found.extend(named.and_then(name).map(str::to_owned));
    }
    found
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
