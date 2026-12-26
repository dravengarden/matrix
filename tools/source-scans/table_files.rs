use std::path::Path;
#[path = "../../components/store/src/store/test_table_files/matcher.rs"]
mod matcher;
use matcher::names;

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
    let root = super::root();
    let mut found = Vec::new();
    for dir in ["src", "components"] {
        scan(&root.join(dir), root, tables, &mut found);
    }
    found.sort();
    found
}
