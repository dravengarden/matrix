import { Box, Button, Stack, TextField, Typography } from "@mui/material";
import { useState } from "react";
import type { PolicySource } from "../agentTools";

type Actions = {
  disabled: boolean;
  onNarrow: ((profile: PolicySource, limit: number) => void) | undefined;
  onAdopt:
    | ((agent: PolicySource["affected_agents"][number], profile: PolicySource) => void)
    | undefined;
};

function Profile({ profile, disabled, onNarrow, onAdopt }: Actions & { profile: PolicySource }) {
  const { head, concurrency, revision, affected_agents: agents } = profile;
  const [limit, setLimit] = useState("");
  const next = Number(limit);
  const valid =
    Number.isSafeInteger(next) && next > 0 && concurrency !== null && next < concurrency;
  const shared = profile.shared !== false;
  // One is the placeholder every generated Agent carries; Tools owns the limit.
  const bound = concurrency !== null && concurrency > 1;
  return (
    <Box sx={{ my: 1 }}>
      <Typography variant="caption" component="div">
        {shared ? "Shared" : "Private"} profile {profile.id} · revision {revision}
        {bound && ` · concurrency ${concurrency}`}
        {profile.tool_count !== null && ` · ${profile.tool_count} selected tools`}
      </Typography>
      {agents.map((a) => (
        <Typography key={a.id} variant="caption" component="div">
          {a.name}
          {bound && ` · effective concurrency ${a.effective_concurrency ?? concurrency}`}
        </Typography>
      ))}
      {!head && <Typography variant="caption">This profile is unavailable for editing.</Typography>}
      {onNarrow && head?.revision === revision && concurrency !== null && concurrency > 1 && (
        <>
          <Stack direction="row" alignItems="center" flexWrap="wrap" gap={1} sx={{ mt: 1 }}>
            <TextField
              label="New concurrency"
              type="number"
              size="small"
              disabled={disabled}
              value={limit}
              onChange={(e) => setLimit(e.target.value)}
              slotProps={{ htmlInput: { min: 1, max: concurrency - 1, step: 1 } }}
            />
            <Button
              size="small"
              disabled={disabled || !valid}
              onClick={() => onNarrow(profile, next)}
            >
              {shared ? "Create shared revision" : "Save private revision"}
            </Button>
          </Stack>
          {valid && (
            <Typography variant="caption" component="div">
              {shared
                ? `Applies only after adoption. Used by ${profile.consumers?.join(", ") ?? agents.map((a) => a.name).join(", ")}.`
                : `Applies to new sessions for ${agents[0]?.name}.`}{" "}
              Concurrency changes from {concurrency} to {next}.
            </Typography>
          )}
        </>
      )}
      {onAdopt && head && head.revision > revision && (
        <>
          <Typography variant="caption" component="div">
            Revision {head.revision} · concurrency {head.concurrency}. Only selected Agents will
            change.
          </Typography>
          {agents.map((agent) => (
            <Button
              size="small"
              disabled={disabled}
              key={agent.id}
              onClick={() => onAdopt(agent, { ...profile, ...head })}
            >
              Adopt revision {head.revision} for {agent.name}
            </Button>
          ))}
        </>
      )}
    </Box>
  );
}
export function PolicyProfiles({ profiles, ...actions }: Actions & { profiles: PolicySource[] }) {
  return (
    <>
      {profiles.map((p) => (
        <Profile key={p.id + "-" + p.revision} profile={p} {...actions} />
      ))}
    </>
  );
}
