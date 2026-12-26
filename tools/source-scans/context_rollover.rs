#[path = "../../components/store/src/context_rollover/boundary_updates.rs"]
mod boundary_updates;
use boundary_updates::BOUNDARY_UPDATES;

#[test]
fn no_marker_literal_outside_the_clear_and_boundary_owners() {
    // Rust release R1 owns these predicates; the web predicate moves in R3.
    fn scan(root: &std::path::Path, violations: &mut Vec<String>) {
        for entry in std::fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy();
            if path.is_dir() {
                if !name.contains("test") && name != "target" {
                    scan(&path, violations);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs") && !name.contains("test") {
                if path.ends_with("components/store/src/context_rollover/boundary_updates.rs")
                    || path.ends_with("src/migration_policy.rs")
                {
                    continue;
                }
                let source = std::fs::read_to_string(&path).unwrap();
                let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
                for (number, line) in production.lines().enumerate() {
                    let line = line.trim_start();
                    if line.starts_with("//") {
                        continue;
                    }
                    for marker in BOUNDARY_UPDATES {
                        if line.contains(&format!("\"{marker}\""))
                            || line.contains(&format!("'{marker}'"))
                        {
                            violations.push(format!("{}:{}: {marker}", path.display(), number + 1));
                        }
                    }
                }
            }
        }
    }
    let repo = super::root();
    let mut violations = Vec::new();
    scan(&repo.join("src"), &mut violations);
    scan(&repo.join("components"), &mut violations);
    assert!(violations.is_empty(), "{violations:?}");
}
