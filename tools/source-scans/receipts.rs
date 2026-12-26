use std::path::Path;
fn files_with(directory: &Path, statements: &[String], found: &mut Vec<String>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_with(&path, statements, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            if statements.iter().any(|statement| text.contains(statement)) {
                found.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
}

/// A move closes the table. Whatever reads it elsewhere would then see an old
/// state without an error.
#[test]
fn the_statements_on_receipts_are_in_known_files() {
    let root = super::root();
    let statements = ["FROM", "INTO", "UPDATE", "JOIN", "TABLE"]
        .map(|verb| format!("{verb} agent_api_{}", "operations"));
    let mut found = Vec::new();
    for directory in ["components", "src"] {
        files_with(&root.join(directory), &statements, &mut found);
    }
    found.sort();
    assert_eq!(
        found,
        [
            // Asks for the mark of the holds in its own statements.
            "account_controls.rs",
            // A test in which the receipt of an open interrupt is gone.
            "actor_tests.rs",
            // The mark of the sign-ins, which a move of the receipts leaves alone.
            "admin.rs",
            "agent_api_operations.rs",
            // Reads the mark of the approvals.
            "approvals.rs",
            "auth_start_tests.rs",
            // A mark for each session that moved by itself.
            "by_session.rs",
            // Reads the mark of the notices.
            "conversation.rs",
            // The catalog's own marks, which a move of the receipts leaves alone.
            "copy.rs",
            // The guards of moved rows look at the marks.
            "fences.rs",
            "file.rs",
            "file_tests.rs",
            "ledger.rs",
            "ledger_place.rs",
            // Tests that read or write the marks of the holds and of the Machines.
            "ledger_tests.rs",
            "ledger_tests.rs",
            "lost_sign_ins.rs",
            "model_audit_tests.rs",
            // Reads the marks of moved work.
            "moved.rs",
            "movement.rs",
            // Checks the Usage move and return marks together.
            "moving.rs",
            // The catalog's tests, which read and break its own marks.
            "orders.rs",
            "place_tests.rs",
            // Reads the mark of the notices, like the catalog its own.
            "projection.rs",
            // Writes the mark of moved tasks, to see that their session stays.
            "reads_tests.rs",
            "receipts_tests.rs",
            "rehearsal_tests.rs",
            // A test of those marks.
            "restored.rs",
            // The way back of the creation receipts reads the mark of their own move.
            "settle.rs",
            // Session purge reads only the outbox move mark to remove retained route receipts.
            "sqlite.rs",
            // A start of the server that finds the mark of an open move.
            "startup.rs",
            // A test that changes the note of the library's move.
            "switch.rs",
            // Takes the mark of the holds out, as in an older copy.
            "test_home.rs",
            // The library's tests with the mark of an open move, and the tests of the local
            // operator and of the alarm with the mark of lost holds.
            "tests.rs",
            "tests.rs",
            "tests.rs",
        ]
    );
}
