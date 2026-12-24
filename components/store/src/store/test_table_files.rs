//! Which files name a table, for the tests that keep the SQL of a domain in one
//! place.

use std::path::Path;

/// Text without test modules, line breaks and continuations. A module ends
/// at the brace below its first letter; what follows it counts again.
fn production(text: &str) -> String {
    let mut words = Vec::new();
    let mut module_end = None;
    for line in text.lines() {
        if let Some(end) = &module_end {
            if line == end {
                module_end = None;
            }
        } else if line.contains("mod ") && line.ends_with("tests {") {
            let indent = line.len() - line.trim_start().len();
            module_end = Some(format!("{}}}", &line[..indent]));
        } else {
            words.extend(
                line.split(|c: char| c.is_whitespace() || c == '\\')
                    .filter(|word| !word.is_empty()),
            );
        }
    }
    words.join(" ")
}

fn names(tables: &[&str], text: &str) -> bool {
    let text = production(text);
    tables.iter().any(|table| {
        // A list of tables is a way to build a statement. A single word such as
        // "machines" is also the key of many documents.
        table.contains('_') && text.contains(&format!("\"{table}\""))
            || ["FROM", "JOIN", "INTO", "UPDATE"].iter().any(|verb| {
                text.match_indices(&format!("{verb} {table}"))
                    .any(|(at, found)| {
                        let next = text[at + found.len()..].chars().next();
                        next.is_none_or(|c| !c.is_alphanumeric() && c != '_')
                    })
            })
    })
}

/// The files with a statement on one of `tables`, without tests, in order.
pub(super) fn files_naming(tables: &[&str]) -> Vec<String> {
    fn scan(dir: &Path, root: &Path, tables: &[&str], found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_string_lossy();
            if name.contains("test") {
                continue;
            }
            if path.is_dir() {
                scan(&path, root, tables, found);
            } else if name.ends_with(".rs")
                && names(tables, &std::fs::read_to_string(&path).unwrap())
            {
                found.push(name.into_owned());
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    for dir in ["src", "components"] {
        scan(&root.join(dir), &root, tables, &mut found);
    }
    found.sort();
    found
}

#[test]
fn a_statement_is_found_across_lines() {
    assert!(names(
        &["machines"],
        "\"SELECT 1 \\\n   FROM \\\n  machines WHERE\""
    ));
    assert!(names(&["machines"], "INSERT INTO machines(id)"));
    assert!(!names(&["machines"], "FROM other_machines"));
    assert!(!names(&["machines"], "FROM machines_old"));
    assert!(!names(
        &["machines"],
        "fn a() {}\n#[cfg(test)]\nmod tests {\n    UPDATE machines SET\n}\n"
    ));
    assert!(names(
        &["machines"],
        "mod a_tests {\n    fn b() {\n    }\n}\nUPDATE machines SET"
    ));
    assert!(names(&["a_table"], "for table in [\"a_table\"]"));
    assert!(!names(&["machines"], "json!({\"machines\": []})"));
}
