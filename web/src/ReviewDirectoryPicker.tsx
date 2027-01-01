import { uiSize } from "./ui/tokens/designTokens";
import { ScrollEdges } from "@cowboy/app-shell";
import { useId, useState } from "react";
import { machineAway } from "./machinePresence";
import {
  Box,
  IconButton,
  InputAdornment,
  List,
  ListItemButton,
  ListItemText,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { Check, ChevronRight, ExpandMore, Search } from "@mui/icons-material";
import type { MachineSummary, SessionMeta } from "./protocol";
import { hiddenProjectsToggleLabel } from "./hiddenProjectsToggleLabel";
import { reviewDirectoryLabel } from "./reviewDirectoryDefault";
import { reviewDirectoryRows } from "./reviewDirectoryRows";
import { useSurfaceProfile } from "./surface/SurfaceProfile";

function ReviewDirectoryMode({ id, title, description, selected, next, desktop, onChange }: {
  id: string; title: string; description: string; selected: boolean; next: string | null | undefined;
  desktop: boolean; onChange: (value: string | null | undefined) => void;
}) {
  return (
    <ListItemButton
      data-review-directory={id}
      selected={selected}
      onClick={() => onChange(next)}
      sx={{
        borderRadius: 1,
        minHeight: desktop ? 44 : 52,
        px: 1,
        py: 0.25,
        gap: 1,
      }}
    >
      <ListItemText
        primary={title}
        secondary={description}
        slotProps={{
          primary: { variant: "body2", fontWeight: 600 },
          secondary: { sx: { fontSize: "0.75rem" } },
        }}
      />
      {selected && <Check color="primary" fontSize="small" />}
    </ListItemButton>
  );
}

/** One picker for directory creation, directory defaults and session overrides. */
export function ReviewDirectoryPicker(
  { value, inherited, machines, sessions = [], onChange }: {
    value: string | null | undefined;
    inherited: string | null | undefined;
    machines: readonly MachineSummary[];
    sessions?: readonly SessionMeta[];
    onChange: (value: string | null | undefined) => void;
  },
): React.JSX.Element {
  const desktop = useSurfaceProfile().kind === "desktop";
  const [query, setQuery] = useState("");
  const choicesId = useId();
  const [collapsed, setCollapsed] = useState(new Set<string>());
  const [showHidden, setShowHidden] = useState(false);
  const groups = machines.map((machine) => ({
    machine,
    ...reviewDirectoryRows(machine, sessions, collapsed, query, value, showHidden),
  }));
  const hiddenCount = groups.reduce((total, group) => total + group.hiddenCount, 0);
  const mode = (id: string, title: string, description: string, selected: boolean, next: string | null | undefined) =>
    <ReviewDirectoryMode {...{ id, title, description, selected, next, desktop, onChange }} />;
  const choice = (
    id: string,
    name: string,
    detail: string,
    depth = 0,
    branch = false,
  ) => {
    const expanded = !collapsed.has(id);
    return (
      <Box
        key={id}
        sx={{
          display: "flex",
          ml: depth * 2,
          borderLeft: depth ? "1px solid" : undefined,
          borderColor: "divider",
        }}
      >
        {branch && (
          <IconButton
            aria-label={`${expanded ? "Collapse" : "Expand"} ${name}`}
            aria-expanded={expanded}
            sx={{
              width: desktop ? uiSize(32) : 44,
              height: desktop ? uiSize(40) : 48,
              flexShrink: 0,
            }}
            onClick={() =>
              setCollapsed((previous) => {
                const next = new Set(previous);
                if (expanded) next.add(id);
                else next.delete(id);
                return next;
              })}
          >
            {expanded
              ? <ExpandMore fontSize="small" />
              : <ChevronRight fontSize="small" />}
          </IconButton>
        )}
        <ListItemButton
          role={desktop ? "option" : undefined}
          aria-selected={desktop ? value === id : undefined}
          selected={value === id}
          data-review-directory={id}
          onClick={() => onChange(id)}
          sx={{
            minWidth: 0,
            minHeight: desktop ? 40 : 48,
            px: 1,
            py: 0.5,
            gap: 1,
            borderRadius: 1,
          }}
        >
          <ListItemText
            primary={name}
            secondary={detail}
            slotProps={{
              primary: { variant: "body2" },
              secondary: {
                sx: { overflowWrap: "anywhere", fontSize: "0.7rem" },
              },
            }}
          />
          {value === id && <Check fontSize="small" color="primary" />}
        </ListItemButton>
      </Box>
    );
  };
  return (
    <Stack
      spacing={1}
      sx={{ minHeight: 0, flex: 1 }}
      data-review-directory-picker
    >
      <Stack spacing={0.25}>
        {mode(
          "inherit",
          "Inherit",
          reviewDirectoryLabel(inherited, machines, sessions),
          value === undefined,
          undefined,
        )}
        {mode(
          "automatic",
          "Automatic",
          "This session’s worktree, then project",
          value === null,
          null,
        )}
        {mode(
          "project",
          "Associated project",
          "Main checkout of this session’s project",
          value === "project",
          "project",
        )}
      </Stack>
      <TextField
        size="small"
        autoFocus={desktop}
        value={query}
        onChange={(event) => setQuery(event.target.value)}
        placeholder="Find a project or worktree"
        slotProps={{
          htmlInput: { "aria-label": "Find a Review directory", ...(desktop ? { "aria-controls": choicesId } : {}) },
          input: {
            startAdornment: (
              <InputAdornment position="start">
                <Search fontSize="small" />
              </InputAdornment>
            ),
          },
        }}
      />
      <Box
        id={choicesId}
        role={desktop ? "listbox" : undefined}
        aria-label={desktop ? "Review directories" : undefined}
        data-desktop-option-list={desktop ? "" : undefined}
        data-desktop-list-wrap="false"
        sx={{
          overflowY: "auto",
          minHeight: 0,
          flex: 1,
          maxHeight: "min(42dvh, 420px)",
          overscrollBehavior: "contain",
        }}
      >
        {groups.filter(({ rows }) => rows.length > 0).map(({ machine, rows }) => (
          <Box key={machine.id}>
            <Typography variant="overline" color="text.secondary" sx={{ px: 1 }}>
              {machine.display_name}
              {machine.connected ? "" : ` · ${machineAway(machine)}`}
            </Typography>
            <List disablePadding role={desktop ? "group" : undefined} aria-label={`${machine.display_name} code directories`}>
              {rows.map(({ entry, depth, branch }) =>
                choice(
                  entry.id,
                  entry.name,
                  [entry.kind, entry.path, entry.hidden ? "Hidden" : ""].filter(Boolean).join(" · "),
                  depth,
                  branch,
                )
              )}
            </List>
          </Box>
        ))}
        {groups.every(({ rows }) => rows.length === 0) && (query.trim() || hiddenCount === 0) && (
          <Typography variant="body2" color="text.secondary" sx={{ p: 1 }}>
            No matching directories.
          </Typography>
        )}
        {!query.trim() && hiddenCount > 0 && (
          <ListItemButton
            data-desktop-option={desktop ? "" : undefined}
            aria-expanded={showHidden}
            onClick={() => setShowHidden(!showHidden)}
            sx={{ minHeight: desktop ? 44 : 48, borderRadius: 1 }}
          >
            <ListItemText primary={hiddenProjectsToggleLabel(hiddenCount, showHidden)} />
          </ListItemButton>
        )}
        <ScrollEdges />
      </Box>
    </Stack>
  );
}
