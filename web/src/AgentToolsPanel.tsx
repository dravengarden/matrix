import React, { useState } from "react";
import { ContextRolloverPreferencesSection } from "./ContextRolloverPreferencesSection";
import { Box, Button, MenuItem, Select, Stack, Switch, Typography } from "@mui/material";
import {
  type AgentTools,
  type PolicySource,
  adoptProfile,
  narrowProfile,
  CONCURRENCY_CHOICES,
  agentLabel,
  AUTO,
  fetchAgentTools,
  fetchSessionTools,
  normalizedDefault,
  overridden,
  overrideFor,
  saveAgentTools,
  saveSessionTools,
  subscribeSessionTools,
  useSessionToolsSaving,
  TURN_LIMIT_CHOICES,
  callableTargets,
  targetAllowedForCaller,
  type ToolsCatalog,
  useRemoteDocument,
  withTarget,
} from "./agentTools";
import { useProviderLabels } from "./providerDisplayName";

import { CallTargetCard, Heading, Row, choices } from "./agentTools/AgentToolsPrimitives";
export {
  CallTargetCard,
  Heading,
  PresetChoice,
  Row,
  SectionLabel,
} from "./agentTools/AgentToolsPrimitives";

function ProfileSummary({
  caller,
  calls,
  profiles,
  onNarrow,
  onAdopt,
  disabled,
}: {
  caller: string;
  calls: AgentTools["calls"];
  profiles: PolicySource[] | null | undefined;
  onNarrow: ((profile: PolicySource, concurrency: number) => void) | undefined;
  onAdopt:
    | ((agent: PolicySource["affected_agents"][number], profile: PolicySource) => void)
    | undefined;
  disabled: boolean;
}) {
  return (
    <>
      {" "}
      <Typography variant="caption" color="text.secondary" component="div">
        {agentLabel(caller)} ·{" "}
        {calls.enabled
          ? `${calls.max_concurrent} concurrent calls · ${calls.max_per_turn} per turn`
          : "Calls disabled"}
      </Typography>
      {profiles?.map((profile) => (
        <Box key={`${profile.id}-${profile.revision}`}>
          <Typography variant="caption" component="div">
            {profile.id} · revision {profile.revision} ·{" "}
            {profile.affected_agents.map((a) => a.name).join(", ")}
            {profile.concurrency !== null && ` · concurrency ${profile.concurrency}`}
            {profile.tool_count !== null && ` · ${profile.tool_count} selected tools`}
          </Typography>
          {onNarrow &&
            profile.head?.revision === profile.revision &&
            profile.concurrency !== null &&
            profile.concurrency > 1 && (
              <Button
                size="small"
                disabled={disabled}
                onClick={() => onNarrow(profile, Number(profile.concurrency) - 1)}
              >
                Create revision with concurrency {profile.concurrency - 1}
              </Button>
            )}
          {onAdopt && profile.head && profile.head.revision > profile.revision && (
            <Box>
              <Typography variant="caption" component="div">
                Revision {profile.head.revision} · concurrency {profile.head.concurrency}. Only
                selected Agents will change.
              </Typography>
              {profile.affected_agents.map((agent) => (
                <Button
                  size="small"
                  disabled={disabled}
                  key={agent.id}
                  onClick={() => {
                    if (profile.head) onAdopt(agent, { ...profile, ...profile.head });
                  }}
                >
                  Adopt revision {profile.head?.revision} for {agent.name}
                </Button>
              ))}
            </Box>
          )}
        </Box>
      ))}
    </>
  );
}

interface AgentToolsEditorProps {
  onNarrow?: (profile: PolicySource, concurrency: number) => void;
  onAdopt?: (agent: PolicySource["affected_agents"][number], profile: PolicySource) => void;
  profiles?: PolicySource[] | null;
  /** The agent kind these settings belong to; it never calls itself. */
  caller: string;
  value: AgentTools;
  catalog: ToolsCatalog;
  disabled: boolean;
  onChange: (next: AgentTools) => void;
}

export function AgentToolsEditor({
  caller,
  value,
  catalog,
  disabled,
  onChange,
  profiles,
  onNarrow,
  onAdopt,
}: AgentToolsEditorProps): React.JSX.Element {
  useProviderLabels();
  const calls = value.calls;
  const setCalls = (next: Partial<AgentTools["calls"]>): void => {
    const merged = { ...calls, ...next };
    onChange({
      ...value,
      calls: { ...merged, default: normalizedDefault(merged) },
    });
  };
  const targets = callableTargets(caller, catalog);
  const allowed = calls.targets
    .map((target) => target.agent)
    .filter((agent) => targetAllowedForCaller(agent, caller));
  const names = targets.map((target) => agentLabel(target.agent));
  return (
    <Box data-agent-tools-editor sx={{ color: "text.primary" }}>
      <Heading>Agent calls</Heading>
      <ProfileSummary
        caller={caller}
        calls={calls}
        profiles={profiles}
        onNarrow={onNarrow}
        onAdopt={onAdopt}
        disabled={disabled}
      />
      <Row
        label="Allow calls"
        description={`Let this agent ask ${
          names.length > 0 ? names.join(" or ") : "another agent"
        } for a read-only review when it judges a change risky. Most tasks need none; off costs no tokens.`}
      >
        <Switch
          checked={calls.enabled}
          disabled={disabled}
          onChange={(_, checked): void => setCalls({ enabled: checked })}
          slotProps={{ input: { "aria-label": "Allow agent calls" } }}
        />
      </Row>
      {targets.length > 1 && (
        <Row label="Default agent" description="Auto tries the allowed agents in order">
          <Select
            size="small"
            value={normalizedDefault(calls)}
            disabled={disabled || !calls.enabled}
            onChange={(event): void => setCalls({ default: String(event.target.value) })}
            inputProps={{ "aria-label": "Default called agent" }}
            sx={{ minWidth: 128 }}
          >
            <MenuItem value={AUTO}>Auto</MenuItem>
            {allowed.map((agent) => (
              <MenuItem key={agent} value={agent}>
                {agentLabel(agent)}
              </MenuItem>
            ))}
          </Select>
        </Row>
      )}
      <Stack spacing={1} sx={{ py: 0.75 }} data-call-targets>
        {targets.map(({ agent, presets, options = [] }) => {
          const target = calls.targets.find((candidate) => candidate.agent === agent);
          return (
            <CallTargetCard
              key={agent}
              agent={agent}
              presets={presets}
              options={options}
              allowed={target !== undefined}
              choice={target}
              disabled={disabled || !calls.enabled}
              onAllowed={(allowedNow): void =>
                setCalls({
                  targets: withTarget(calls.targets, agent, allowedNow, target),
                })
              }
              onChoice={(choice): void =>
                setCalls({
                  targets: withTarget(calls.targets, agent, true, choice),
                })
              }
            />
          );
        })}
      </Stack>
      <Row label="Concurrent calls" description="Running at once from one session">
        <Select
          size="small"
          value={calls.max_concurrent}
          disabled={disabled || !calls.enabled}
          onChange={(event): void => setCalls({ max_concurrent: Number(event.target.value) })}
          inputProps={{ "aria-label": "Concurrent call limit" }}
        >
          {choices(CONCURRENCY_CHOICES, calls.max_concurrent).map((limit) => (
            <MenuItem key={limit} value={limit}>
              {limit}
            </MenuItem>
          ))}
        </Select>
      </Row>
      <Row
        label="Calls per turn"
        description="Calls allowed after each of your prompts; notices do not reset it"
      >
        <Select
          size="small"
          value={calls.max_per_turn}
          disabled={disabled || !calls.enabled}
          onChange={(event): void => setCalls({ max_per_turn: Number(event.target.value) })}
          inputProps={{ "aria-label": "Calls per turn" }}
        >
          {choices(TURN_LIMIT_CHOICES, calls.max_per_turn).map((limit) => (
            <MenuItem key={limit} value={limit}>
              {limit}
            </MenuItem>
          ))}
        </Select>
      </Row>
      {calls.images !== undefined && (
        <>
          <Row label="Images" description="Let agents generate or edit images through a call">
            <Switch
              checked={calls.images}
              disabled={disabled || !calls.enabled}
              onChange={(_, checked): void => setCalls({ images: checked })}
              slotProps={{ input: { "aria-label": "Image calls" } }}
            />
          </Row>
          <Row
            label="Use this agent's own account"
            description="Image calls may also run on this agent's family, which spends its quota"
          >
            <Switch
              checked={calls.self_images ?? false}
              disabled={disabled || !calls.enabled || !calls.images}
              onChange={(_, checked): void => setCalls({ self_images: checked })}
              slotProps={{ input: { "aria-label": "Image calls on this agent's own account" } }}
            />
          </Row>
        </>
      )}
      <Heading>Memory</Heading>
      <Row label="Memory tools" description="Search and record shared memory">
        <Switch
          checked={value.memory.tools}
          disabled={disabled}
          onChange={(_, checked): void =>
            onChange({ ...value, memory: { ...value.memory, tools: checked } })
          }
          slotProps={{ input: { "aria-label": "Memory tools" } }}
        />
      </Row>
      <Row label="Automatic recall" description="Relevant memory before each turn">
        <Switch
          checked={value.memory.recall}
          disabled={disabled}
          onChange={(_, checked): void =>
            onChange({
              ...value,
              memory: { ...value.memory, recall: checked },
            })
          }
          slotProps={{ input: { "aria-label": "Memory automatic recall" } }}
        />
      </Row>
      <Typography variant="caption" color="text.secondary" sx={{ display: "block", pb: 1 }}>
        The memory backend is the Plugin installed on the session's runtime Machine. Changes apply
        when the session's agent next starts.
      </Typography>
    </Box>
  );
}

/** A session's tools: its agent kind's defaults with this session's changes. */
export function SessionToolsSection({
  sessionId,
  disabled = false,
  heading = true,
}: {
  sessionId: string;
  disabled?: boolean;
  /** False when the surrounding layout already titles this section. */
  heading?: boolean;
}): React.JSX.Element {
  useProviderLabels();
  const sharedSaving = useSessionToolsSaving(sessionId);
  const { value, error, saving, save } = useRemoteDocument(
    () => fetchSessionTools(sessionId),
    sessionId,
    (receive) => subscribeSessionTools(sessionId, receive),
  );
  return (
    <Box data-session-tools sx={{ py: heading ? 1.5 : 0 }}>
      <Stack direction="row" alignItems="center" justifyContent="space-between">
        <Typography variant="overline" color="text.secondary" sx={{ letterSpacing: 0.8 }}>
          {heading ? "Tools" : ""}
        </Typography>
        {value &&
          (overridden(value.override) ? (
            <Button
              size="small"
              disabled={saving || sharedSaving || disabled}
              onClick={(): void => save(() => saveSessionTools(sessionId, { schema: 1 }))}
            >
              Use {agentLabel(value.agent)} defaults
            </Button>
          ) : (
            <Typography variant="caption" color="text.secondary">
              {agentLabel(value.agent)} defaults
            </Typography>
          ))}
      </Stack>
      {error && (
        <Typography variant="caption" color="error">
          {error}
        </Typography>
      )}
      {value && (
        <AgentToolsEditor
          caller={value.agent}
          value={value.effective}
          catalog={value.catalog}
          disabled={saving || sharedSaving || disabled}
          onChange={(next): void => {
            const override = overrideFor(value.defaults, next);
            save(() => saveSessionTools(sessionId, override), {
              ...value,
              effective: next,
              override,
            });
          }}
        />
      )}
    </Box>
  );
}

/** Defaults per agent kind; every session of that kind inherits them. */
export function AgentToolsSettings(): React.JSX.Element {
  useProviderLabels();
  const { value, error, saving, save } = useRemoteDocument(fetchAgentTools, "agent-tools");
  const [selected, setSelected] = useState<string | null>(null);
  const agents = value?.agents ?? [];
  const current = agents.find((entry) => entry.agent === selected) ?? agents[0];
  return (
    <Box data-agent-tools-settings sx={{ px: 1.5, pb: 1 }}>
      <Typography variant="caption" color="text.secondary" sx={{ display: "block", pt: 1 }}>
        Defaults for every session of an agent kind. A session can change them in its Tools.
      </Typography>
      {error && (
        <Typography variant="caption" color="error">
          {error}
        </Typography>
      )}
      {current && value && (
        <>
          <Row label="Agent">
            <Select
              size="small"
              value={current.agent}
              onChange={(event): void => setSelected(String(event.target.value))}
              inputProps={{ "aria-label": "Agent kind" }}
              sx={{ minWidth: 168 }}
            >
              {agents.map((entry) => (
                <MenuItem key={entry.agent} value={entry.agent}>
                  {agentLabel(entry.agent)}
                </MenuItem>
              ))}
            </Select>
            {current.customized && (
              <Button
                size="small"
                disabled={saving}
                onClick={(): void =>
                  save(async () => {
                    const saved = await saveAgentTools(current.agent, null);
                    return {
                      ...value,
                      agents: agents.map((entry) =>
                        entry.agent === saved.agent ? { ...entry, ...saved } : entry,
                      ),
                    };
                  })
                }
              >
                Reset
              </Button>
            )}
          </Row>
          <AgentToolsEditor
            caller={current.agent}
            profiles={current.profiles ?? null}
            onNarrow={(profile, n) => save(() => narrowProfile(profile, n))}
            onAdopt={(agent, profile) => save(() => adoptProfile(agent, profile))}
            value={current.settings}
            catalog={value.catalog}
            disabled={saving}
            onChange={(next): void => {
              const optimistic = {
                ...value,
                agents: agents.map((entry) =>
                  entry.agent === current.agent
                    ? { ...entry, settings: next, customized: true }
                    : entry,
                ),
              };
              save(async () => {
                const saved = await saveAgentTools(current.agent, next);
                return {
                  ...value,
                  agents: agents.map((entry) =>
                    entry.agent === saved.agent ? { ...entry, ...saved } : entry,
                  ),
                };
              }, optimistic);
            }}
          />
        </>
      )}
      <ContextRolloverPreferencesSection />
    </Box>
  );
}
