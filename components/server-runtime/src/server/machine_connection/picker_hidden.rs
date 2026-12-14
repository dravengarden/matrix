use crate::machine_protocol::MachineWorkspace;

pub(super) fn matches(project_id: &str, pattern: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        project_id.starts_with(prefix)
    } else {
        project_id == pattern
    }
}

pub(super) fn matching_ids(workspaces: &[MachineWorkspace], patterns: &[String]) -> Vec<String> {
    workspaces
        .iter()
        .filter(|workspace| {
            patterns
                .iter()
                .any(|pattern| matches(&workspace.id, pattern))
        })
        .map(|workspace| workspace.id.clone())
        .collect()
}

#[cfg(test)]
mod tests;
