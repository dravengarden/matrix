#[test]
fn projection_agent_column_writers_are_in_the_mirror_inventory() {
    use std::path::Path;
    fn inspect(root: &Path, path: &Path, violations: &mut Vec<String>) {
        let relative = path.strip_prefix(root).unwrap().to_string_lossy();
        let source = std::fs::read_to_string(path).unwrap();
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let normalized = production.split_whitespace().collect::<Vec<_>>().join(" ");
        let fields = [
            "provider",
            "provider_account_id",
            "provider_version",
            "provider_generation_digest",
            "provider_auth_generation",
            "provider_behavior",
            "config_preferences",
            "execution_binding",
            "agent_session_id",
        ];
        let inserts = normalized.matches("INSERT INTO sessions").count();
        let updates = normalized
            .split("UPDATE sessions")
            .skip(1)
            .filter(|statement| {
                let sql = statement.split('"').next().unwrap_or_default();
                let sets = sql.split(" WHERE ").next().unwrap_or_default();
                fields.iter().any(|field| {
                    sets.contains(&format!("{field}=")) || sets.contains(&format!("{field} ="))
                })
            })
            .count();
        let expected = match relative.as_ref() {
            "store.rs" | "store/sqlite.rs" => (0, 3),
            "store/colocated_binding.rs" | "store/session_export/give_back.rs" => (0, 1),
            "store/provider_reload.rs" => (0, 4),
            "store/session_metadata.rs" | "store/sqlite/session_metadata.rs" => (1, 2),
            "store/provider_accounts/portable.rs" => (1, 0),
            "store/provider_accounts/logins/native_admission.rs" => (1, 1),
            _ => (0, 0),
        };
        if (inserts, updates) != expected
            || expected != (0, 0)
                && !(production.contains("mirror_") || production.contains("$mirror"))
        {
            violations.push(format!(
                "{relative}: found {inserts} inserts, {updates} updates; expected {expected:?}"
            ));
        }
    }
    fn scan(root: &Path, dir: &Path, violations: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy();
            if p.is_dir() {
                if !name.contains("test") {
                    scan(root, &p, violations);
                }
            } else if p.extension().is_some_and(|ext| ext == "rs")
                && !name.contains("test")
                && !p.ends_with("session_agents/advance.rs")
            {
                inspect(root, &p, violations);
            }
        }
    }
    let root = super::store_src();
    let mut violations = Vec::new();
    inspect(&root, &root.join("store.rs"), &mut violations);
    scan(&root, &root.join("store"), &mut violations);
    assert!(violations.is_empty(), "{violations:?}");
}
