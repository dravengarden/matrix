use super::StageRevisionInput;
use anyhow::{Result, ensure};

pub(super) fn validate_stage_nul_fields(input: &StageRevisionInput) -> Result<()> {
    for (field, val) in [
        ("slug", input.slug.as_str()),
        ("title", input.title.as_str()),
        ("description", input.description.as_str()),
        (
            "canonical_config_json",
            input.canonical_config_json.as_str(),
        ),
        ("prompt_text", input.prompt_text.as_str()),
        ("context_files_json", input.context_files_json.as_str()),
        ("pinned_files_json", input.pinned_files_json.as_str()),
        ("execution_machine_id", input.execution_machine_id.as_str()),
        ("runtime_machine_id", input.runtime_machine_id.as_str()),
        ("workspace_id", input.workspace_id.as_str()),
        (
            "workspace_canonical_path",
            input.workspace_canonical_path.as_str(),
        ),
    ] {
        ensure!(
            !val.contains('\0'),
            "invalid_payload: field `{field}` contains forbidden NUL byte"
        );
    }
    Ok(())
}
