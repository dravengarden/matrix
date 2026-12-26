#[test]
fn sqlite_observe_no_store_pragma_can_replace_the_handler() {
    fn inspect(path: &std::path::Path) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                inspect(&path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !source.to_ascii_lowercase().contains("pragma busy_timeout"),
                    "busy timeout PRAGMA outside observing guard: {}",
                    path.display()
                );
            }
        }
    }
    inspect(&super::store_src().join("store"));
}
