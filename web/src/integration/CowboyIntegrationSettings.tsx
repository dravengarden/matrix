import { PolicyProfiles } from "./PolicyProfiles";
import { useRemoteDocument, fetchAgentTools, narrowProfile, adoptProfile } from "../agentTools";
import { Alert, Box, Button, Chip, Stack, Typography } from "@mui/material";
import { useState } from "react";
import { ReviewSkillConfigEditor } from "./ReviewSkillConfigEditor";
import { DelegationSkillConfigEditor } from "./DelegationSkillConfigEditor";
import type { SkillDirectory, SkillConfigs } from "./cowboySkillsModel";
import { useCowboySkills } from "./useCowboySkills";

function Directory({ data }: { data: SkillDirectory }) {
  return (
    <Stack spacing={2}>
      <Typography variant="h6">Matrix Skills</Typography>
      {data.skills.map((skill) => (
        <Box key={skill.id} sx={{ borderBottom: 1, borderColor: "divider", pb: 1 }}>
          <Stack direction="row" gap={1} flexWrap="wrap">
            <Chip label={skill.slash_command} size="small" />
            <Chip label={skill.config_group} size="small" />
            <Chip
              label={
                skill.id === "perf" || skill.id === "upgrade"
                  ? "Read-only built-in"
                  : skill.config_group === "review" && data.routing_source.review === "legacy_tools"
                    ? "Legacy Tools"
                    : "Skills config"
              }
              size="small"
            />
          </Stack>
          <Typography>{skill.description}</Typography>
          <details>
            <summary>SKILL.md</summary>
            <Typography variant="caption" sx={{ overflowWrap: "anywhere" }}>
              {skill.uri} · {skill.digest.slice(0, 19)}
            </Typography>
            <Box component="pre" sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>
              {skill.skill_md}
            </Box>
          </details>
        </Box>
      ))}
    </Stack>
  );
}

function ConfigEditors({
  data,
  disabled,
  save,
}: {
  data: SkillDirectory;
  disabled: boolean;
  save: (changes: Partial<SkillConfigs>) => void;
}) {
  const profiles = useRemoteDocument(fetchAgentTools, "skill-policy-profiles");
  const bindings = (group: keyof SkillConfigs) => {
    const ids = data.bound_agent_ids?.[group] ?? [];
    const rows =
      profiles.value?.agents
        .flatMap((a) => a.profiles ?? [])
        .filter((p) => p.affected_agents.some((a) => ids.includes(a.id))) ?? [];
    if (!ids.length) return null;
    return (
      <>
        {profiles.error && (
          <Alert
            severity="error"
            action={<Button onClick={() => profiles.save(fetchAgentTools)}>Reload</Button>}
          >
            {profiles.error}
          </Alert>
        )}
        <PolicyProfiles
          profiles={[...new Map(rows.map((p) => [p.id + "-" + p.revision, p])).values()]}
          disabled={disabled || profiles.saving}
          onNarrow={(p, n) => profiles.save(() => narrowProfile(p, n))}
          onAdopt={(a, p) => profiles.save(() => adoptProfile(a, p))}
        />
      </>
    );
  };
  const [review, setReview] = useState(data.configs.review);
  const [delegation, setDelegation] = useState(data.configs.delegation);
  return (
    <Stack
      spacing={3}
      component="fieldset"
      disabled={disabled}
      sx={{ border: 0, p: 0, m: 0, minWidth: 0 }}
    >
      <Typography variant="h6">Review Skill Config</Typography>
      {bindings("review")}
      <ReviewSkillConfigEditor
        source={data.routing_source.review === "legacy_tools" ? "Legacy Tools" : "Skill Config"}
        revision={data.revision}
        agents={data.affected_agents?.review ?? []}
        value={review}
        defaults={data.defaults.review}
        choices={data.choices}
        onChange={setReview}
      />
      <Stack direction="row">
        <Button onClick={() => setReview(data.defaults.review)}>Reset to defaults</Button>
        <Button variant="contained" onClick={() => save({ review })}>
          Save review
        </Button>
      </Stack>
      <Typography variant="h6">Delegation Skill Config</Typography>
      {bindings("delegation")}
      <DelegationSkillConfigEditor
        source={"Skill Config"}
        revision={data.revision}
        agents={data.affected_agents?.delegation ?? []}
        value={delegation}
        defaults={data.defaults.delegation}
        choices={data.choices}
        onChange={setDelegation}
      />
      <Stack direction="row">
        <Button onClick={() => setDelegation(data.defaults.delegation)}>Reset to defaults</Button>
        <Button variant="contained" onClick={() => save({ delegation })}>
          Save delegation
        </Button>
      </Stack>
    </Stack>
  );
}

export function CowboyIntegrationSettings() {
  const { data, busy, pending, error, save, reload } = useCowboySkills();
  return (
    <Stack spacing={2}>
      <Typography color="text.secondary">
        Invoke a skill explicitly with /matrix:&lt;skill&gt;. Legacy /cowboy:&lt;skill&gt; aliases
        still work. Config sets defaults and priority policies; your explicit prompt always wins.
      </Typography>
      {error && <Alert severity="error">{error}</Alert>}
      {!data ? (
        <Button onClick={() => void reload()}>Load Matrix Skills</Button>
      ) : (
        <>
          <Directory data={data} />
          <ConfigEditors
            key={`${data.dataset}:${data.revision}`}
            data={data}
            disabled={busy || !!pending}
            save={(changes) => void save(changes)}
          />
          {pending && (
            <Button disabled={busy} onClick={() => void save(pending.changes)}>
              Retry save
            </Button>
          )}
        </>
      )}
    </Stack>
  );
}
