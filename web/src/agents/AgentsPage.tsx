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
import type {
  Agent,
  AgentDraft,
  AgentOptions,
  ReplacementSelection,
  ReplacementPreview,
} from "../api/agents";
import { agentsApi, refreshAgents } from "./useAgents";
import { AutomationStage } from "./AutomationStage";

type Task = { kind: "Create" } | { kind: "Edit" | "Replace" | "Archive"; agent: Agent };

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

    case "Archive":
      await agentsApi.archive(task.agent);
      break;
  }
  return 0;
}
export function ReplacementPlan({
  plan,
  runtime,
  account,
  selection,
  setSelection,
  busy,
  back,
}: {
  plan: ReplacementPreview;
  runtime: string;
  account: string;
  selection: ReplacementSelection;
  setSelection: (value: ReplacementSelection) => void;
  busy: boolean;
  back: () => void;
}) {
  return (
    <>
      <Alert severity="info">
        {plan.adopt
          ? `Use existing ${plan.adopt.name} (${plan.adopt.id}, revision ${plan.adopt.revision}, ${plan.adopt.model ?? "default model"}, ${plan.adopt.effort ?? "default effort"}) with slug`
          : "Create"}{" "}
        {plan.slug} on {runtime} with account {account}. Existing sessions and aliases stay with the
        original Agent.
      </Alert>
      <Typography>
        Aliases remaining on the original Agent —{" "}
        {Object.keys(plan.inputs.aliases).join(", ") || "None"}
      </Typography>
      {(["folders", "routes", "automations"] as const).map((kind) => (
        <Stack key={kind}>
          <Typography>
            Move {kind} ({Object.keys(plan.inputs[kind]).length})
          </Typography>
          {Object.keys(plan.inputs[kind]).map((id) => (
            <FormControlLabel
              key={id}
              label={id}
              control={
                <Checkbox
                  disabled={busy}
                  checked={selection[kind].includes(id)}
                  onChange={(_, checked) =>
                    setSelection({
                      ...selection,
                      [kind]: checked
                        ? [...selection[kind], id]
                        : selection[kind].filter((v) => v !== id),
                    })
                  }
                />
              }
            />
          ))}
        </Stack>
      ))}
      <Typography>Selected automations will need fresh approval.</Typography>
      <Button disabled={busy} onClick={back}>
        Back to settings
      </Button>
    </>
  );
}
async function submit(
  task: Task,
  draft: AgentDraft,
  operation: string,
  plan: ReplacementPreview | undefined,
  selection: ReplacementSelection,
) {
  if (task.kind !== "Replace") return saveTask(task, draft);
  if (!plan) return agentsApi.previewReplacement(task.agent, draft, operation);
  return (await agentsApi.replace(task.agent, draft, operation, plan.preview, selection))
    .staged_automation_revisions.length;
}
function useAgentEditor({
  task,
  options,
  close,
}: {
  task: Task;
  options: AgentOptions | undefined;
  close: (saved: boolean, staged?: number) => void;
}) {
  const source = task.kind === "Create" ? undefined : task.agent;
  const [operation] = useState(() => crypto.randomUUID());
  const [plan, setPlan] = useState<ReplacementPreview>();
  const [selection, setSelection] = useState<ReplacementSelection>({
    folders: [],
    routes: [],
    automations: [],
  });
  const [runtime, setRuntime] = useState(source?.runtime ?? "");
  const [backend, setBackend] = useState(source?.backend ?? "");
  const [account, setAccount] = useState(source?.account_id ?? "");
  const [model, setModel] = useState(source?.model ?? "");
  const [effort, setEffort] = useState(source?.effort ?? "");
  const [name, setName] = useState(
    task.kind === "Replace" ? task.agent.name + " replacement" : (source?.name ?? ""),
  );
  const [allow, setAllow] = useState(source?.allow_session_override ?? false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const backends = options?.backends.filter((b) => b.runtime === runtime) ?? [];
  const selected = backends.find((b) => b.backend === backend);
  const models = selected?.models ?? [];
  const efforts = models.find((m) => m.model === model)?.efforts ?? [];
  const configure = task.kind !== "Archive";
  const fixed = busy || task.kind === "Edit";
  const valid =
    task.kind === "Archive" ||
    Boolean(
      name.trim() &&
        (task.kind !== "Replace" ||
          account !== source?.account_id ||
          runtime !== source?.runtime) &&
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
    setError("");
    try {
      const result = await submit(
        task,
        {
          name: name.trim(),
          runtime,
          backend,
          account_id: account,
          model: model || null,
          effort: effort || null,
          allow_session_override: allow,
        },
        operation,
        plan,
        selection,
      );
      if (typeof result !== "number") {
        setSelection({ folders: [], routes: [], automations: [] });
        setPlan(result);
        return;
      }
      refreshAgents();
      close(true, result);
    } catch (cause) {
      if ("agent" in task && task.agent && String(cause).includes("conflict")) {
        const previous = task.agent;
        const latest = await agentsApi.get(previous.id).catch((error: unknown) => {
          setError(String(error));
          return undefined;
        });
        if (!latest) return;
        const fields = (Object.keys(previous) as (keyof Agent)[]).filter(
          (k) => previous[k] !== latest[k],
        );
        setError(
          "Agent changed. Your draft is preserved. Changed fields · " +
            (fields.join(", ") || "revision"),
        );
        refreshAgents();
      } else setError(String(cause));
    } finally {
      setBusy(false);
    }
  }
  return {
    plan,
    selection,
    setSelection,
    setPlan,
    busy,
    configure,
    selected,
    fixed,
    backends,
    models,
    efforts,
    error,
    save,
    valid,
    fields: {
      runtime,
      setRuntime,
      chooseBackend,
      backend,
      account,
      setAccount,
      model,
      setModel,
      setEffort,
      effort,
      name,
      setName,
      allow,
      setAllow,
    },
  };
}
function AgentEditor(props: Parameters<typeof useAgentEditor>[0]) {
  const { task, options, close } = props;
  const {
    plan,
    selection,
    setSelection,
    setPlan,
    busy,
    configure,
    selected,
    fixed,
    backends,
    models,
    efforts,
    error,
    save,
    valid,
    fields,
  } = useAgentEditor(props);
  const {
    runtime,
    setRuntime,
    chooseBackend,
    backend,
    account,
    setAccount,
    model,
    setModel,
    setEffort,
    effort,
    name,
    setName,
    allow,
    setAllow,
  } = fields;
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
          {plan && (
            <ReplacementPlan
              plan={plan}
              runtime={runtime}
              account={selected?.accounts.find((item) => item.id === account)?.label ?? account}
              selection={selection}
              setSelection={setSelection}
              busy={busy}
              back={() => setPlan(undefined)}
            />
          )}
          {!plan && configure && options && (
            <>
              {select(fixed, "Runtime", runtime, choices(options.runtimes), (next) => {
                setRuntime(next);
                chooseBackend(options.backends.find((b) => b.runtime === next)?.backend ?? "");
              })}
              {select(
                fixed,
                "Backend",
                backend,
                choices(backends.map((b) => b.backend)),
                chooseBackend,
              )}
              {select(fixed, "Account", account, selected?.accounts ?? [], setAccount)}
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
              disabled={busy || Boolean(plan)}
              size="small"
              onChange={(e) => setName(e.target.value)}
            />
          )}
          {!plan && configure && (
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
          {task.kind === "Edit"
            ? "Save"
            : task.kind === "Replace"
              ? plan
                ? "Confirm replacement"
                : "Preview replacement"
              : task.kind}
        </Button>
      </DialogActions>
    </Dialog>
  );
}

function RenameSlug({ agent }: { agent: Agent }) {
  const [slug, setSlug] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function rename() {
    setBusy(true);
    setError("");
    try {
      const proposal = await agentsApi.slug(agent, slug || undefined);
      if (slug) {
        refreshAgents();
        setSlug("");
      } else setSlug(proposal.slug);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Stack>
      <Button disabled={busy || Boolean(slug && slug === agent.slug)} onClick={() => void rename()}>
        {slug ? (slug === agent.slug ? "Slug unchanged" : "Use " + slug) : "Preview slug"}
      </Button>
      {slug && (
        <Button disabled={busy} onClick={() => setSlug("")}>
          Cancel
        </Button>
      )}
      {error && <Alert severity="error">{error}</Alert>}
    </Stack>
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
                  {agent.slug ? agent.slug + " · " + agent.name : agent.name}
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
                {!agent.archived && (
                  <Button
                    disabled={!canConfigure}
                    onClick={() => onTask({ kind: "Replace", agent })}
                  >
                    Replace Agent
                  </Button>
                )}
                {!agent.archived && <RenameSlug key={agent.revision} agent={agent} />}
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
