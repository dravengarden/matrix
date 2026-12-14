import { MenuItem, Stack, TextField, Typography } from "@mui/material";
import { SkillCandidateListEditor, SkillNumber, SkillStrings } from "./SkillCandidateListEditor";
import type { DelegationConfig, SkillChoices } from "./cowboySkillsModel";

export function DelegationSkillConfigEditor({
  agents,
  source,
  revision,
  value,
  defaults,
  choices,
  onChange,
}: {
  agents: string[];
  source: string;
  revision: number;
  value: DelegationConfig;
  defaults: DelegationConfig;
  choices: SkillChoices;
  onChange: (value: DelegationConfig) => void;
}) {
  return (
    <Stack spacing={2}>
      <Typography variant="caption" color="text.secondary">
        {source} · revision {revision} · {value.default_max_parallel} parallel tasks by default.{" "}
        {agents.length ? "Bound Agents · " + agents.join(", ") : "No explicit Agent bindings"}.
      </Typography>
      {(["simple", "standard", "complex"] as const).map((tier) => (
        <SkillCandidateListEditor
          key={tier}
          label={tier}
          items={value.executors[tier]}
          choices={choices}
          purpose="delegation"
          onChange={(items) =>
            onChange({ ...value, executors: { ...value.executors, [tier]: items } })
          }
        />
      ))}
      <SkillCandidateListEditor
        label="Auto-selection explicit-only"
        items={value.explicit_only}
        choices={choices}
        purpose="delegation"
        exclusion
        onChange={(explicit_only) => onChange({ ...value, explicit_only })}
      />
      <SkillStrings
        label="Keep in planner"
        values={value.keep_in_planner}
        defaults={defaults.keep_in_planner}
        onChange={(keep_in_planner) => onChange({ ...value, keep_in_planner })}
      />
      <SkillNumber
        label="Quota threshold for auto-selection (%)"
        value={value.quota_min_remaining_percent}
        min={0}
        max={100}
        onChange={(quota_min_remaining_percent) =>
          onChange({ ...value, quota_min_remaining_percent })
        }
      />
      <SkillNumber
        label="Default max parallel tasks"
        value={value.default_max_parallel}
        min={1}
        max={12}
        onChange={(default_max_parallel) => onChange({ ...value, default_max_parallel })}
      />
      {(["availability_fallback", "post_delivery_review"] as const).map((key) => (
        <TextField
          select
          key={key}
          label={key.replaceAll("_", " ")}
          value={value[key]}
          onChange={(e) => onChange({ ...value, [key]: e.target.value })}
        >
          {choices[key].map((item) => (
            <MenuItem key={item} value={item}>
              {item.replaceAll("_", " ")}
            </MenuItem>
          ))}
        </TextField>
      ))}
    </Stack>
  );
}
