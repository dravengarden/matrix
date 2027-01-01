import { uiSize } from "./ui/tokens/designTokens";
import { selectable, useAgents } from "./agents/useAgents";
import { OptionListFilter } from "./OptionListFilter";
import { ScrollEdges } from "@cowboy/app-shell";
import { useEffect, useId, useRef, useState } from "react";
import { machineAway } from "./machinePresence";
import {
  Alert,
  Box,
  Button,
  Divider,
  IconButton,
  List,
  ListItemButton,
  ListItemText,
  MenuItem,
  MenuList,
  Stack,
  Typography,
} from "@mui/material";
import { ArrowBack, Check, ChevronRight, ExpandMore } from "@mui/icons-material";
import {
  FOLDER_DEFAULT_FIELDS,
  type FolderDefaultKey,
  type ResolvedFolderDefaults,
  resolveFolderDefaults,
} from "./folderDefaults";
import { sessionFolderById, type SessionFoldersValue } from "./sessionFolders";
import type { MachineSummary } from "./protocol";
import { latestProviderEntries, useProviderCatalog } from "./providerCatalog";
import { useSurfaceProfile } from "./surface/SurfaceProfile";
import { useDialogFocus } from "./useDialogInputFocus";
import {
  type DirectoryProjectRow,
  directoryProjectRows,
  directoryProjects,
  findDirectoryProject,
} from "./directoryProjects";
import { hiddenProjectsToggleLabel } from "./hiddenProjectsToggleLabel";
import { ReviewDirectoryPicker } from "./ReviewDirectoryPicker";
import { reviewDirectoryLabel } from "./reviewDirectoryDefault";
import { anyOrchestratorPresetAccepted } from "./accountControls";
import { filterPresetsForAccount } from "./newSessionPreset";
import { useSubscriptionAccounts } from "./subscriptionAccounts";
import { useFolderDefaultsSessions } from "./useFolderDefaultsSessions";

const automatic: Record<FolderDefaultKey, string> = {
  project: "Choose when creating",
  machine: "Choose with project",
  runtime_machine: "Global placement default",
  default_agent_id: "Choose when creating",
  provider: "Claude",
  preset: "Agent recommended preset",
  review_directory: "Automatic · session worktree, then project",
  language_servers: "On",
};

const LANGUAGE_SERVER_CHOICES = [
  {
    value: "on",
    label: "On",
    detail: "Review runs the worktree's configured language servers",
  },
  {
    value: "off",
    label: "Off",
    detail: "Files and Git only; no project code runs",
  },
];

function defaultSource(
  tree: SessionFoldersValue,
  id: string,
  folder: ReturnType<typeof sessionFolderById>,
  effective: ResolvedFolderDefaults,
  key: FolderDefaultKey,
): string {
  const owner = effective.sources[key];
  if (
    owner === id &&
    key === "project" &&
    folder?.project &&
    folder.defaults?.project === undefined
  )
    return "Auto-file project binding";
  return owner === id
    ? "This directory"
    : owner
      ? `Inherited from ${sessionFolderById(tree, owner)?.name ?? "parent directory"}`
      : "Global default";
}

function folderPresetChoices(
  entries: ReturnType<typeof latestProviderEntries>,
  provider: string,
  accounts: ReturnType<typeof useSubscriptionAccounts>["data"],
) {
  return entries
    .filter((entry) => entry.provider_id === provider)
    .flatMap((entry) =>
      filterPresetsForAccount(
        entry.provider_id,
        entry.manifest.configuration.presets,
        anyOrchestratorPresetAccepted(accounts, entry.provider_version, entry.artifact_digest),
      ).map((preset) => ({
        value: `${entry.provider_id}/${preset.id}`,
        label: preset.name,
        detail: preset.detail,
      })),
    );
}

export function FolderDefaultsEditor({
  id,
  tree,
  machines,
  catalog,
  error,
  onSetDefault,
  field,
  onFieldChange,
  draft = false,
  fill = false,
}: {
  id: string;
  tree: SessionFoldersValue;
  machines: readonly MachineSummary[];
  catalog: ReturnType<typeof useProviderCatalog>["catalog"];
  error?: string | null;
  onSetDefault: (id: string, key: FolderDefaultKey, value: string | null | undefined) => void;
  field: FolderDefaultKey | null;
  onFieldChange: (field: FolderDefaultKey | null) => void;
  draft?: boolean;
  fill?: boolean;
}): React.JSX.Element {
  const folder = sessionFolderById(tree, id);
  const sessions = useFolderDefaultsSessions();
  const { agents } = useAgents();
  const accounts = useSubscriptionAccounts();
  const entries = latestProviderEntries(catalog?.providers ?? []);
  const desktop = useSurfaceProfile().kind === "desktop";
  const [search, setSearch] = useState("");
  const choicesId = useId();
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [showHidden, setShowHidden] = useState(false);
  const content = useRef<HTMLDivElement>(null);
  const previousField = useRef(field);
  useDialogFocus(
    () => (fill ? content.current?.querySelector<HTMLElement>("[data-default-field]") : null),
    desktop && fill,
  );
  useEffect(() => {
    const previous = previousField.current;
    previousField.current = field;
    if (field) setSearch("");
    const frame = requestAnimationFrame(() => {
      if (!field) {
        if (previous) {
          content.current
            ?.querySelector<HTMLElement>(`[data-default-field="${previous}"]`)
            ?.focus();
        }
        return;
      }
      content.current
        ?.querySelector<HTMLElement>(".Mui-selected")
        ?.scrollIntoView({ block: "nearest" });
      if (desktop) {
        content.current
          ?.querySelector<HTMLInputElement>('input[aria-label="Search defaults"]')
          ?.focus();
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [field, desktop]);
  const withoutOverride = { ...folder?.defaults };
  if (field) delete withoutOverride[field];
  const inherited = resolveFolderDefaults(
    {
      ...tree,
      folders: tree.folders.map((entry) =>
        entry.id === id ? { ...entry, defaults: withoutOverride } : entry,
      ),
    },
    id,
  );
  const effective = resolveFolderDefaults(tree, id);
  const projects = directoryProjects(machines, effective.values.machine);
  const projectValue = effective.values.project;
  const selectedProject = findDirectoryProject(projects, projectValue);
  const provider = effective.values.provider ?? "claude-code";
  const choices: Record<FolderDefaultKey, { value: string; label: string; detail?: string }[]> = {
    default_agent_id: (agents ?? []).filter((a) => selectable(a) && !a.variant_of).map((a) => ({ value: a.id, label: a.name, detail: [a.runtime, a.model, a.account_label].filter(Boolean).join(" · ") })),
    review_directory: [],
    language_servers: LANGUAGE_SERVER_CHOICES,
    project: projects,
    machine: machines.filter(m => m.workspaces.length > 0).map((machine) => ({
      value: machine.id,
      label: machine.display_name,
      detail: [
        machine.connected ? "Online" : machineAway(machine),
        effective.values.project && !machine.workspaces.some(
          (p) => p.id === effective.values.project || p.display_name === effective.values.project)
          ? "Project unavailable"
          : "",
      ]
        .filter(Boolean)
        .join(" · "),
    })),
    runtime_machine: machines.filter(m => m.runtime_target !== false).map((machine) => ({
      value: machine.id,
      label: machine.display_name,
      detail: machine.connected ? "Online" : machineAway(machine),
    })),
    provider: entries.map((entry) => ({
      value: entry.provider_id,
      label: entry.manifest.display.name,
    })),
    preset: folderPresetChoices(entries, provider, accounts.data),
  };
  const label = (key: FolderDefaultKey, value: string | null | undefined) =>
    key === "review_directory"
      ? reviewDirectoryLabel(value, machines, sessions)
      : value
        ? ((key === "project"
            ? findDirectoryProject(projects, value)
            : choices[key].find((option) => option.value === value)
          )?.label ?? value)
        : automatic[key];
  const source = (key: FolderDefaultKey) => defaultSource(tree, id, folder, effective, key);
  const openField = (key: FolderDefaultKey) => {
    setSearch("");
    const opened = new Set<string>();
    let cursor: string | null | undefined = selectedProject?.value;
    while (cursor && !opened.has(cursor)) {
      opened.add(cursor);
      cursor = projects.find((project) => project.value === cursor)?.parent;
    }
    // Show the actual hierarchy immediately, including registered parent projects.
    for (const project of projects) {
      if (!project.parent) opened.add(project.value);
    }
    setExpanded(opened);
    onFieldChange(key);
  };
  const back = () => {
    onFieldChange(null);
  };
  const save = (value: string | null | undefined) => {
    if (!field || !folder) return;
    onSetDefault(id, field, value);
    back();
  };
  const presetMismatch =
    effective.values.preset && !effective.values.preset.startsWith(`${provider}/`);
  const missingProject = projectValue && !selectedProject;
  const rows = directoryProjectRows(projects, expanded, search, selectedProject?.value, showHidden);
  const hiddenCount = projects.filter((p) => p.hidden && p !== selectedProject).length;
  const toggleProject = (value: string) => {
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(value)) next.delete(value);
      else next.add(value);
      return next;
    });
  };
  const own = field ? folder?.defaults?.[field] : undefined;
  return (
    <Stack
      ref={content}
      spacing={1.5}
      sx={{
        minHeight: 0,
        flex: 1,
        height: fill
          ? desktop
            ? "min(65dvh, 540px)"
            : "100%"
          : field
            ? "min(54dvh, 440px)"
            : undefined,
      }}
    >
      {!folder ? (
        <Alert severity="error">This directory was removed.</Alert>
      ) : field === "review_directory" ? (
        <>
          <Button startIcon={<ArrowBack />} onClick={back} sx={{ alignSelf: "flex-start" }}>
            {draft ? "Back to folder" : `${folder.name} defaults`}
          </Button>
          <Typography variant="body2" color="text.secondary">
            Choose the code directory Review opens. Sessions inherit this setting unless they
            override it.
          </Typography>
          <ReviewDirectoryPicker
            value={own}
            inherited={inherited.values.review_directory}
            machines={machines}
            sessions={sessions}
            onChange={save}
          />
        </>
      ) : field ? (
        <>
          <Button startIcon={<ArrowBack />} onClick={back} sx={{ alignSelf: "flex-start" }}>
            {draft ? "Back to folder" : `${folder.name} defaults`}
          </Button>
          <Stack spacing={0.5}>
            <Button
              data-default-mode="inherit"
              variant={own === undefined ? "contained" : "text"}
              onClick={() => save(undefined)}
              sx={{ justifyContent: "flex-start" }}
            >
              {inherited.sources[field] === id ? "Use auto-file binding" : "Inherit"} ·{" "}
              {label(field, inherited.values[field])}
            </Button>
            <Button
              data-default-mode="clear"
              variant={own === null ? "contained" : "text"}
              onClick={() => save(null)}
              sx={{ justifyContent: "flex-start" }}
            >
              {field === "project" ? "No project — choose when creating" : "Use global default"}
            </Button>
          </Stack>
          <OptionListFilter
            value={search}
            onChange={setSearch}
            placeholder={`Search ${FOLDER_DEFAULT_FIELDS[field].toLowerCase()}`}
            label="Search defaults"
            fullWidth
            choicesId={desktop ? choicesId : undefined}
          />
          <Typography variant="caption" color="text.secondary">
            Choose a value for this directory
          </Typography>
          <Box
            sx={{
              overflowY: "auto",
              minHeight: 0,
              flex: 1,
              overscrollBehavior: "contain",
            }}
          >
            <MenuList id={choicesId} aria-label={`${FOLDER_DEFAULT_FIELDS[field]} choices`} disablePadding>
              {field === "project"
                ? rows.map((row) =>
                    folderProjectMenuItem(row, {
                      desktop,
                      selected: selectedProject?.value === row.project.value,
                      expanded: expanded.has(row.project.value),
                      onChoose: () => save(row.project.value),
                      onToggle: () => toggleProject(row.project.value),
                    }),
                  )
                : choices[field]
                    .filter((option) =>
                      `${option.label} ${option.detail ?? ""}`
                        .toLocaleLowerCase()
                        .includes(search.trim().toLocaleLowerCase()),
                    )
                    .map((option) => (
                      <MenuItem
                        key={option.value}
                        data-default-value={option.value}
                        selected={effective.values[field] === option.value}
                        onClick={() => save(option.value)}
                        sx={{ py: 1 }}
                      >
                        <ListItemText
                          primary={option.label}
                          secondary={option.detail}
                          slotProps={{
                            primary: { sx: { whiteSpace: "normal" } },
                            secondary: { sx: { whiteSpace: "normal" } },
                          }}
                        />
                        {effective.values[field] === option.value && <Check fontSize="small" />}
                      </MenuItem>
                    ))}
              {field === "project" && !search.trim() && hiddenCount > 0 && (
                <MenuItem
                  aria-expanded={showHidden}
                  onClick={() => setShowHidden(!showHidden)}
                  sx={{ minHeight: 44 }}
                >
                  {hiddenProjectsToggleLabel(hiddenCount, showHidden)}
                </MenuItem>
              )}
            </MenuList>
            {(field === "project"
              ? rows.length === 0 && (search.trim() || hiddenCount === 0)
              : !choices[field].some((option) =>
                  `${option.label} ${option.detail ?? ""}`
                    .toLocaleLowerCase()
                    .includes(search.trim().toLocaleLowerCase()),
                )) && (
              <Typography sx={{ p: 2 }} color="text.secondary">
                No matching choices. Check the Machine connection or choose another default.
              </Typography>
            )}
            <ScrollEdges />
          </Box>
        </>
      ) : (
        <>
          <Typography variant="body2" color="text.secondary">
            {draft
              ? "New sessions and subfolders inherit these settings."
              : "Subdirectories inherit these defaults. Agent defaults apply when creating sessions; Review defaults also follow the directory in existing sessions."}
          </Typography>
          {error && <Alert severity="error">{error}</Alert>}
          {!agents?.length && presetMismatch && !draft && (
            <Alert
              severity="warning"
              action={<Button onClick={() => openField("preset")}>Fix</Button>}
            >
              The model preset belongs to another agent.
            </Alert>
          )}
          {missingProject && (
            <Alert
              severity="warning"
              action={<Button onClick={() => openField("project")}>Choose</Button>}
            >
              The project is unavailable on the selected Machine.
            </Alert>
          )}
          <Box
            sx={{
              overflowY: fill ? "auto" : undefined,
              minHeight: 0,
              flex: 1,
              display: "grid",
              gridTemplateColumns: desktop ? "minmax(0, 1fr) minmax(0, 1fr)" : "minmax(0, 1fr)",
              gap: desktop ? 2 : 0,
              alignContent: "start",
            }}
          >
            {(
              [
                { title: "Workspace", keys: ["project", "machine"] },
                {
                  title: "Agent",
                  keys: agents?.length ? ["default_agent_id", "runtime_machine"] as const : ["provider", "preset", "runtime_machine"] as const,
                },
                {
                  title: "Code browsing",
                  keys: ["review_directory", "language_servers"],
                },
              ] as const
            ).map((group) => (
              <Box key={group.title}>
                <Typography variant="overline" color="text.secondary">
                  {group.title}
                </Typography>
                <List disablePadding>
                  {group.keys.map((key) => (
                    <ListItemButton
                      key={key}
                      data-default-field={key}
                      onClick={() => openField(key)}
                      sx={{ px: 1, py: 0.75, borderRadius: 1 }}
                    >
                      <ListItemText
                        primary={FOLDER_DEFAULT_FIELDS[key]}
                        secondary={`${label(key, effective.values[key])} · ${source(key)}`}
                        slotProps={{
                          secondary: { sx: { overflowWrap: "anywhere" } },
                        }}
                      />
                      <ChevronRight fontSize="small" />
                    </ListItemButton>
                  ))}
                </List>
                <Divider sx={{ my: 1 }} />
              </Box>
            ))}
          </Box>
          <Typography variant="caption" color="text.secondary">
            {draft
              ? "Saved when you create this folder."
              : "Changes save automatically and sync across devices."}
          </Typography>
        </>
      )}
    </Stack>
  );
}

function folderProjectMenuItem(
  { project, depth, branch }: DirectoryProjectRow,
  {
    desktop,
    selected,
    expanded,
    onChoose,
    onToggle,
  }: {
    desktop: boolean;
    selected: boolean;
    expanded: boolean;
    onChoose: () => void;
    onToggle: () => void;
  },
): React.JSX.Element {
  return (
    <MenuItem
      key={project.value}
      data-default-value={project.value}
      selected={selected}
      onClick={onChoose}
      sx={{
        ml: depth * 2.5,
        pl: 0.5,
        py: 0.5,
        gap: 0.5,
        borderLeft: depth ? "1px solid" : undefined,
        borderColor: "divider",
      }}
    >
      {branch ? (
        <IconButton
          size="small"
          sx={{
            width: desktop ? uiSize(32) : 44,
            height: desktop ? uiSize(32) : 44,
            flexShrink: 0,
          }}
          aria-label={`${expanded ? "Collapse" : "Expand"} ${project.label}`}
          aria-expanded={expanded}
          onClick={(event) => {
            event.stopPropagation();
            onToggle();
          }}
        >
          {expanded ? <ExpandMore /> : <ChevronRight />}
        </IconButton>
      ) : (
        <Box sx={{ width: desktop ? 32 : 44, flexShrink: 0 }} />
      )}
      <ListItemText
        primary={project.label}
        secondary={project.hidden ? `${project.detail} · Hidden` : project.detail}
        slotProps={{
          primary: {
            sx: {
              overflowWrap: "anywhere",
              whiteSpace: "normal",
            },
          },
          secondary: {
            sx: {
              overflowWrap: "anywhere",
              whiteSpace: "normal",
            },
          },
        }}
      />
      {selected && <Check fontSize="small" />}
    </MenuItem>
  );
}
