/// Ratchet test: forbids raw `is_subagent_child(` or `subagent_parent_id.is_some()` /
/// `subagent_parent_id.is_none()` child-gate checks outside `is_orchestrated_child` and
/// Stage 2 subagent-specific modules so Stage 2 and Stage 3 child gates can never drift.
#[test]
fn orchestrated_child_gate_ratchet_forbids_raw_subagent_only_guards() {
    let manifest_dir = super::root();
    let allowlisted_suffixes = [
        "components/store/src/model.rs",
        "src/core/hub_subagents.rs",
        "components/server-runtime/src/server/subagents.rs",
        "components/server-runtime/src/server/subagents/reconcile.rs",
    ];
    let forbidden = [
        "is_subagent_child(",
        "subagent_parent_id.is_some()",
        "subagent_parent_id.is_none()",
    ];
    let mut stack = vec![manifest_dir.join("src"), manifest_dir.join("components")];
    let mut violations = Vec::new();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().and_then(|n| n.to_str()) == Some("target") {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let rel = path
                .strip_prefix(manifest_dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if allowlisted_suffixes.iter().any(|s| rel == *s) {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            for (lineno, line) in content.lines().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                for pat in forbidden {
                    if line.contains(pat) {
                        violations.push(format!("{rel}:{}: {trimmed}", lineno + 1));
                    }
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "Found raw subagent-only gate checks outside allowlist; use `is_orchestrated_child` instead:\n{}",
        violations.join("\n")
    );
}
