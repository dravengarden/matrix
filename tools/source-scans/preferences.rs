use std::path::Path;
/// A statement elsewhere would use the rows a move leaves behind.
#[test]
fn only_these_files_name_the_preference_tables() {
    fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, root, found);
            } else if path.extension().is_some_and(|kind| kind == "rs")
                && std::fs::read_to_string(&path)
                    .unwrap()
                    .contains("user_preference")
            {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                found.push(name.into_owned());
            }
        }
    }
    let root = super::store_src().join("store");
    let mut found = Vec::new();
    scan(&root, &root, &mut found);
    found.sort();
    assert_eq!(
        found,
        [
            // Its test damages a document.
            "p10_management/tests.rs",
            "preferences.rs",
            "preferences/home_write.rs",
            "preferences/sequence.rs",
            "preferences/session_supervisor.rs",
            "preferences/skills.rs",
            "preferences/source.rs",
            "preferences/superagent_tests.rs",
            "storage_contract_tests/schema.rs",
        ]
    );
}
