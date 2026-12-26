mod matcher;
use matcher::names;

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
