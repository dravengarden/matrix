use std::collections::BTreeSet;
use std::path::Path;
fn files_with(directory: &Path, statements: &[String], found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if !path.ends_with("tests") {
                files_with(&path, statements, found);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs")
            && !path.ends_with("tests.rs")
        {
            let text = std::fs::read_to_string(&path).unwrap();
            if statements.iter().any(|statement| text.contains(statement)) {
                found.insert(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
}

/// A move closes the tables. Whatever reads them elsewhere would then see an old
/// state without an error.
#[test]
fn the_statements_on_the_journals_are_in_known_files() {
    let root = super::root();
    let statements: Vec<_> = ["FROM", "INTO", "UPDATE", "JOIN", "TABLE"]
        .iter()
        .flat_map(|verb| ["install", "uninstall"].map(|kind| format!("{verb} plugin_{kind}_")))
        .collect();
    let mut found = BTreeSet::new();
    for directory in ["components", "src"] {
        files_with(&root.join(directory), &statements, &mut found);
    }
    let known = [
        // The journals.
        "fill.rs",
        "plugin_installations.rs",
        "plugin_operations.rs",
        // Admission of an Agent's next session.
        "advance.rs",
        // The guards of the purge.
        "queries.rs",
        "session_work.rs",
        // Only their tests.
        "pg.rs",
        "prompt_dispatches.rs",
        "session_marks_tests.rs",
        "upgrade_api.rs",
    ];
    assert_eq!(found, known.map(str::to_owned).into());
}
