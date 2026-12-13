import {
  Alert,
  Button,
  Card,
  Checkbox,
  Chip,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControlLabel,
  MenuItem,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useEffect, useState } from "react";
import type { Agent, AgentDraft, AgentOptions } from "../api/agents";
import { agentsApi, refreshAgents } from "./useAgents";
import { AutomationStage } from "./AutomationStage";

type Task = { kind: "Create" } | { kind: "Edit" | "Duplicate" | "Archive"; agent: Agent };

function select(
  busy: boolean,
  label: string,
  value: string,
  items: { id: string; label: string }[],
  change: (next: string) => void,
) {
  return (
    <TextField
      select
      slotProps={{ select: { displayEmpty: true }, inputLabel: { shrink: true } }}
      label={label}
      size="small"
      disabled={busy || !items.length}
      value={items.some((i) => i.id === value) ? value : ""}
      onChange={(e) => change(e.target.value)}
    >
      {items.map((i) => (
        <MenuItem key={i.id} value={i.id}>
          {i.label}
        </MenuItem>
      ))}
    </TextField>
  );
}
const choices = (values: string[]) => values.map((id) => ({ id, label: id || "Agent default" }));
async function saveTask(task: Task, draft: AgentDraft) {
  switch (task.kind) {
    case "Create":
      await agentsApi.create(draft);
      break;
    case "Edit":
      return (await agentsApi.edit(task.agent, draft)).staged_automation_revisions?.length ?? 0;
    case "Duplicate":
      await agentsApi.duplicate(task.agent.id, draft.name);
      break;
    case "Archive":
      await agentsApi.archive(task.agent);
      break;
  }
  return 0;
}
function AgentEditor({
  task,
  options,
  close,
}: {
  task: Task;
  options: AgentOptions | undefined;
  close: (saved: boolean, staged?: number) => void;
}) {
  const source = task.kind === "Create" ? undefined : task.agent;
  const [runtime, setRuntime] = useState(source?.runtime ?? "");
  const [backend, setBackend] = useState(source?.backend ?? "");
  const [account, setAccount] = useState(source?.account_id ?? "");
  const [model, setModel] = useState(source?.model ?? "");
  const [effort, setEffort] = useState(source?.effort ?? "");
  const [name, setName] = useState(
    task.kind === "Duplicate" ? task.agent.name + " copy" : (source?.name ?? ""),
  );
  const [allow, setAllow] = useState(source?.allow_session_override ?? false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const backends = options?.backends.filter((b) => b.runtime === runtime) ?? [];
  const selected = backends.find((b) => b.backend === backend);
  const models = selected?.models ?? [];
  const efforts = models.find((m) => m.model === model)?.efforts ?? [];
  const configure = task.kind === "Create" || task.kind === "Edit";
  const valid =
    task.kind === "Archive" ||
    Boolean(
      name.trim() &&
        (!configure ||
          (selected?.accounts.some((a) => a.id === account) && efforts.includes(effort))),
    );
  function chooseBackend(next: string) {
    setBackend(next);
    setAccount("");
    setModel("");
    setEffort("");
  }
  async function save() {
    if (!valid || busy) return;
    setBusy(true);
    const draft: AgentDraft = {
      name: name.trim(),
      runtime,
      backend,
      account_id: account,
      model: model || null,
      effort: effort || null,
      allow_session_override: allow,
    };
    try {
      const staged = await saveTask(task, draft);
      refreshAgents();
      close(true, staged);
    } catch (cause) {
      setError(String(cause));
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      fullWidth
      maxWidth="xs"
      onClose={() => {
        if (!busy) close(false);
      }}
    >
      <DialogTitle>{task.kind} Agent</DialogTitle>
      <DialogContent>
        <Stack spacing={2} sx={{ pt: 1 }}>
          {configure && options && (
            <>
              {select(busy, "Runtime", runtime, choices(options.runtimes), (next) => {
                setRuntime(next);
                chooseBackend(options.backends.find((b) => b.runtime === next)?.backend ?? "");
              })}
              {select(
                busy,
                "Backend",
                backend,
                choices(backends.map((b) => b.backend)),
                chooseBackend,
              )}
              {select(busy, "Account", account, selected?.accounts ?? [], setAccount)}
              {selected && !selected.accounts.length && (
                <Alert severity="info">No compatible accounts for this backend.</Alert>
              )}
              {select(busy, "Model", model, choices(models.map((m) => m.model)), (next) => {
                setModel(next);
                setEffort(models.find((m) => m.model === next)?.efforts[0] ?? "");
              })}
              {select(busy, "Effort", effort, choices(efforts), setEffort)}
            </>
          )}
          {task.kind === "Archive" ? (
            <Typography>Archive {name}? Existing sessions keep their current settings.</Typography>
          ) : (
            <TextField
              label="Name"
              value={name}
              disabled={busy}
              size="small"
              onChange={(e) => setName(e.target.value)}
            />
          )}
          {configure && (
            <FormControlLabel
              control={
                <Checkbox checked={allow} disabled={busy} onChange={(_, v) => setAllow(v)} />
              }
              label="Allow model and effort changes per session"
            />
          )}
          {task.kind === "Edit" && (
            <Typography variant="body2">
              Running sessions keep their current revision until you switch.
            </Typography>
          )}
          {error && <Alert severity="error">{error}</Alert>}
        </Stack>
      </DialogContent>
      <DialogActions>
        <Button disabled={busy} onClick={() => close(false)}>
          Cancel
        </Button>
        <Button variant="contained" disabled={!valid || busy} onClick={() => void save()}>
          {task.kind === "Edit" ? "Save" : task.kind}
        </Button>
      </DialogActions>
    </Dialog>
  );
}

export function AgentsView({
  agents,
  unresolved,
  onTask,
  canConfigure,
}: {
  agents: Agent[];
  unresolved: number;
  onTask: (task: Task) => void;
  canConfigure: boolean;
}) {
  const [showVariants, setShowVariants] = useState(false);
  return (
    <Stack spacing={1.5}>
      {unresolved > 0 && (
        <Alert severity="warning">
          {unresolved} unresolved {unresolved === 1 ? "reference" : "references"} still use legacy
          settings. Check folder defaults and automations.
        </Alert>
      )}
      <Button
        variant="contained"
        sx={{ alignSelf: "flex-start" }}
        disabled={!canConfigure}
        onClick={() => onTask({ kind: "Create" })}
      >
        Create Agent
      </Button>
      {!agents.length && (
        <Typography>
          Create an Agent to reuse a runtime, account and model across sessions.
        </Typography>
      )}
      {agents.some((a) => a.variant_of) && (
        <FormControlLabel
          label="Show variants"
          control={
            <Checkbox checked={showVariants} onChange={(_, checked) => setShowVariants(checked)} />
          }
        />
      )}
      {agents
        .filter((a) => showVariants || !a.variant_of)
        .map((agent) => (
          <Card key={agent.id} variant="outlined" sx={{ p: 1.5 }}>
            <Stack spacing={1}>
              <Stack direction="row" alignItems="center" gap={1}>
                <Typography variant="subtitle1" sx={{ flex: 1, overflowWrap: "anywhere" }}>
                  {agent.name}
                </Typography>
                <Chip
                  size="small"
                  color={agent.usable && !agent.archived ? "success" : "default"}
                  label={agent.archived ? "Archived" : agent.usable ? "Ready" : "Unavailable"}
                />
              </Stack>
              <Stack direction="row" gap={0.75} flexWrap="wrap">
                <Chip size="small" label={agent.runtime} />
                <Chip size="small" label={agent.model || "Default model"} />
                <Chip size="small" label={agent.account_label || "Missing account"} />
                {agent.agent_initiated === false && (
                  <Chip size="small" variant="outlined" label="Owner-started only" />
                )}
              </Stack>
              {!agent.archived && agent.unusable_reason && (
                <Typography color="error" variant="body2">
                  {agent.unusable_reason}
                </Typography>
              )}
              <Stack direction="row" flexWrap="wrap">
                {!agent.archived && (
                  <Button disabled={!canConfigure} onClick={() => onTask({ kind: "Edit", agent })}>
                    Edit
                  </Button>
                )}
                <Button onClick={() => onTask({ kind: "Duplicate", agent })}>Duplicate</Button>
                {!agent.archived && (
                  <Button onClick={() => onTask({ kind: "Archive", agent })}>Archive</Button>
                )}
              </Stack>
            </Stack>
          </Card>
        ))}
    </Stack>
  );
}
export default function AgentsPage({ agents, onClose }: { agents: Agent[]; onClose: () => void }) {
  const [task, setTask] = useState<Task>();
  const [options, setOptions] = useState<AgentOptions>();
  const [error, setError] = useState("");
  const [pending, setPending] = useState(0);
  const [unresolved, setUnresolved] = useState(0);
  const [reload, setReload] = useState(0);
  useEffect(() => {
    let active = true;
    setError("");
    void agentsApi.options().then(
      (data) => {
        if (active) setOptions(data);
      },
      (err) => {
        if (active) setError(String(err));
      },
    );
    void agentsApi
      .report()
      .then((data) => {
        if (active) setUnresolved(data.unresolved.length);
      })
      .catch((err) => {
        if (active) setError(String(err));
      });
    return () => {
      active = false;
    };
  }, [reload]);
  return (
    <Dialog open fullWidth maxWidth="sm" onClose={onClose} aria-labelledby="agents-title">
      <DialogTitle id="agents-title">Agents</DialogTitle>
      <DialogContent dividers>
        <Stack spacing={2}>
          {error && (
            <Alert
              severity="error"
              action={<Button onClick={() => setReload((v) => v + 1)}>Retry</Button>}
            >
              {error}
            </Alert>
          )}
          {pending > 0 && (
            <Alert severity="info">
              {pending} automation {pending === 1 ? "revision needs" : "revisions need"} approval in
              Automations.
            </Alert>
          )}
          <AgentsView
            agents={agents}
            unresolved={unresolved}
            canConfigure={Boolean(options)}
            onTask={setTask}
          />
          {agents.length > 0 && <AutomationStage agents={agents} />}
        </Stack>
        {task && (
          <AgentEditor
            task={task}
            options={options}
            close={(saved, staged) => {
              setTask(undefined);
              if (saved) {
                setPending(staged ?? 0);
                setReload((v) => v + 1);
              }
            }}
          />
        )}
      </DialogContent>
      <DialogActions>
        <Button onClick={onClose}>Close</Button>
      </DialogActions>
    </Dialog>
  );
}
