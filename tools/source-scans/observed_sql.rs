#[test]
fn sqlite_observe_store_queries_use_boundary() {
    fn inspect(path: &std::path::Path) {
        if path.is_dir() {
            for child in std::fs::read_dir(path).unwrap() {
                inspect(&child.unwrap().path());
            }
        } else if path.extension().is_some_and(|e| e == "rs")
            && path.file_name().unwrap() != "observed_sql.rs"
        {
            let text = std::fs::read_to_string(path).unwrap();
            for factory in [
                "sqlx::query(",
                "sqlx::query::<",
                "sqlx::query_as(",
                "sqlx::query_as::<",
                "sqlx::query_scalar(",
                "sqlx::query_scalar::<",
            ] {
                assert!(
                    !text.contains(factory),
                    "unobserved store query in {}",
                    path.display()
                );
            }
        }
    }
    let root = super::store_src();
    inspect(&root.join("store.rs"));
    inspect(&root.join("store"));
}
