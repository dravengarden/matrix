import { FormControlLabel, Stack, Switch, Typography } from "@mui/material";
import { SkillCandidateListEditor, SkillNumber, SkillStrings } from "./SkillCandidateListEditor";
import type { ReviewConfig, SkillChoices } from "./cowboySkillsModel";

export function ReviewSkillConfigEditor({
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
  value: ReviewConfig;
  defaults: ReviewConfig;
  choices: SkillChoices;
  onChange: (value: ReviewConfig) => void;
}) {
  return (
    <Stack spacing={2}>
      <Typography variant="caption" color="text.secondary">
        {source} · revision {revision} · Up to {value.rounds.high_max} high-risk rounds.{" "}
        {agents.length ? "Bound Agents · " + agents.join(", ") : "No explicit Agent bindings"}.
      </Typography>
      {(["routine", "high", "design", "analysis"] as const).map((tier) => (
        <SkillCandidateListEditor
          key={tier}
          label={
            {
              routine: "Routine",
              high: "High risk",
              design: "Design review",
              analysis: "Analysis",
            }[tier]
          }
          items={value.tiers[tier]}
          choices={choices}
          purpose={tier === "analysis" ? "analysis" : "review"}
          onChange={(items) => onChange({ ...value, tiers: { ...value.tiers, [tier]: items } })}
        />
      ))}
      <SkillNumber
        label="Quota conserve threshold (%)"
        value={value.quota_conserve_threshold_percent}
        min={0}
        max={100}
        onChange={(quota_conserve_threshold_percent) =>
          onChange({ ...value, quota_conserve_threshold_percent })
        }
      />
      <SkillCandidateListEditor
        label="Quota conserve routine"
        items={value.quota_conserve_tiers.routine}
        choices={choices}
        purpose="review"
        onChange={(routine) => onChange({ ...value, quota_conserve_tiers: { routine } })}
      />
      <FormControlLabel
        label="Avoid same model family"
        control={
          <Switch
            checked={value.avoid_same_family}
            onChange={(_, checked) => onChange({ ...value, avoid_same_family: checked })}
          />
        }
      />
      <SkillCandidateListEditor
        label="Auto-routing explicit-only"
        items={value.explicit_only}
        choices={choices}
        purpose="analysis"
        exclusion
        onChange={(explicit_only) => onChange({ ...value, explicit_only })}
      />
      <SkillStrings
        label="Availability fallback provider order"
        values={value.availability_fallback_order}
        defaults={choices.providers}
        onChange={(availability_fallback_order) =>
          onChange({ ...value, availability_fallback_order })
        }
      />
      <SkillNumber
        label="High-risk max rounds"
        value={value.rounds.high_max}
        min={1}
        max={3}
        onChange={(high_max) => onChange({ ...value, rounds: { high_max } })}
      />
      <Typography variant="caption">
        Routine: one round. Stop immediately on approval or no critical/high findings.
      </Typography>
      <SkillStrings
        label="Skip categories"
        values={value.default_skip_categories}
        defaults={defaults.default_skip_categories}
        onChange={(default_skip_categories) => onChange({ ...value, default_skip_categories })}
      />
      <SkillStrings
        label="High-risk areas"
        values={value.default_high_risk_areas}
        defaults={defaults.default_high_risk_areas}
        onChange={(default_high_risk_areas) => onChange({ ...value, default_high_risk_areas })}
      />
    </Stack>
  );
}
