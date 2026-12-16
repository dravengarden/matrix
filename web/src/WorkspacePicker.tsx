import { ScrollEdges } from "@cowboy/app-shell";
import { glyphSize } from "./surface/desktopSize";
import { shortcutKey } from "./desktop/commands/imeShortcut";
import { INPUT_PICKER_CLAIMS } from "./desktop/commands/inputPickerNavigation";
import { handleWorkspaceOptionsKey } from "./desktop/commands/workspacePickerKeys";
import { useContext, useLayoutEffect, useMemo, useRef, useState } from "react";
import { readDualStorage, writeDualStorage } from "./storageCompat";
import { SurfaceContext } from "./surface/SurfaceProfile";
import { CockpitTextField } from "./desktop/modalCockpitViews";
import { Action } from "./ui/primitives/Action";
import { DropdownCaret } from "./ui/primitives/DropdownCaret";
import { useUiTokens } from "./ui/primitives/useUiTokens";
import { type MatrixUiTokens, uiSize } from "./ui/tokens/designTokens";
import {
  InputPickerFooter,
  InputPickerSearchBar,
  inputPickerRowSx,
} from "./ui/workbench/InputPickerChrome";
import {
  Box,
  Breadcrumbs,
  Button,
  Checkbox,
  FormControlLabel,
  IconButton,
  InputAdornment,
  MenuItem,
  MenuList,
  Popover,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import {
  Check,
  ChevronRight,
  Close,
  ExpandMore,
  FolderOpenOutlined,
  FolderOutlined,
  Search,
} from "@mui/icons-material";
import {
  visibleWorkspaceEntries,
  workspaceBranch,
  type WorkspaceEntry,
  type WorkspaceBranch,
  workspaceTree,
} from "./workspaceHierarchy";
import { HintTooltip } from "./HintTooltip";
import { hiddenProjectsToggleLabel } from "./hiddenProjectsToggleLabel";

type WorkspaceOption =
  | {
      kind: "entry";
      key: string;
      entry: WorkspaceEntry;
      label: string;
      browsePath?: string[];
      currentParent?: boolean;
    }
  | { kind: "group"; key: string; branch: WorkspaceBranch }
  | { kind: "hidden"; key: string };

function workspaceOptions(
  grouped: boolean,
  branch: WorkspaceBranch,
  pinned: WorkspaceEntry | undefined,
  matches: readonly WorkspaceEntry[],
  showHiddenToggle: boolean,
): WorkspaceOption[] {
  const entryOption = (
    entry: WorkspaceEntry,
    label = entry.label,
    extra?: { browsePath: string[] } | { currentParent: true },
  ): WorkspaceOption => ({ kind: "entry", key: `entry:${entry.value}`, entry, label, ...extra });
  const options: WorkspaceOption[] = grouped
    ? [
        ...(pinned ? [entryOption(pinned)] : []),
        ...branch.entries.map((entry) =>
          entryOption(entry, branch.label || entry.label, { currentParent: true }),
        ),
        ...[...branch.children.values()].map(
          (child): WorkspaceOption =>
            child.entries.length === 1
              ? entryOption(
                  child.entries[0]!,
                  child.label,
                  child.children.size ? { browsePath: child.path } : undefined,
                )
              : { kind: "group", key: `group:${JSON.stringify(child.path)}`, branch: child },
        ),
      ]
    : matches.map((entry) => entryOption(entry));
  if (showHiddenToggle) options.push({ kind: "hidden", key: "hidden" });
  return options;
}

function optionId(key: string): string {
  return `workspace-picker-option-${encodeURIComponent(key)}`;
}


function workspaceOptionRow({
  tokens,
  option,
  value,
  label,
  desktop,
  active,
  hiddenCount,
  showHidden,
  onFocus,
  onActivate,
}: {
  tokens: MatrixUiTokens;
  option: WorkspaceOption;
  value: string;
  label: string;
  desktop: boolean;
  active: boolean;
  hiddenCount: number;
  showHidden: boolean;
  onFocus: () => void;
  onActivate: () => void;
}) {
  const rowSx = desktop ? inputPickerRowSx(tokens, active) : { minHeight: 44, borderRadius: 1.5 };
  const common = {
    id: desktop ? optionId(option.key) : undefined,
    onFocus: desktop ? onFocus : undefined,
    onClick: onActivate,
  };
  if (option.kind === "hidden") {
    return (
      <MenuItem
        key={option.key}
        {...common}
        aria-expanded={showHidden}
        sx={{ gridColumn: "1 / -1", ...rowSx }}
      >
        {hiddenProjectsToggleLabel(hiddenCount, showHidden)}
      </MenuItem>
    );
  }
  const group = option.kind === "group";
  const browsable = group || Boolean(option.browsePath);
  const currentParent = !group && option.currentParent;
  return (
    <MenuItem
      key={option.key}
      {...common}
      selected={!group && option.entry.value === value}
      data-current-directory={currentParent || undefined}
      onKeyDown={
        desktop
          ? undefined
          : (event) => {
              if (event.key === "ArrowRight" && browsable) {
                event.preventDefault();
                onActivate();
              }
            }
      }
      sx={{
        gridColumn: "1 / -1",
        ...rowSx,
        gap: desktop ? uiSize(8) : 1.25,
        whiteSpace: "normal",
        overflowWrap: "anywhere",
        ...(currentParent && !desktop
          ? {
              border: 1,
              borderColor: "divider",
              bgcolor: "action.hover",
              mb: 1,
              "&.Mui-selected": { bgcolor: "action.selected" },
            }
          : {}),
      }}
    >
      {currentParent ? (
        <FolderOpenOutlined fontSize="small" color="primary" />
      ) : (
        <FolderOutlined fontSize="small" sx={{ color: "text.secondary" }} />
      )}
      {group ? (
        <Box sx={{ flex: 1, overflowWrap: "anywhere", whiteSpace: "normal" }}>
          {option.branch.label}
        </Box>
      ) : (
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <Typography component="span" sx={{ fontWeight: currentParent ? 600 : 400 }}>
            {option.label}
          </Typography>
          {option.entry.hidden && (
            <Typography variant="caption" display="block" color="text.secondary">
              Hidden
            </Typography>
          )}
          {currentParent && (
            <Typography variant="caption" display="block" color="text.secondary">
              {option.entry.value === ""
                ? option.entry.help
                : label === "Project"
                  ? "Select this project"
                  : "Use this directory"}
            </Typography>
          )}
        </Box>
      )}
      {!group && option.entry.value === value && <Check fontSize="small" color="primary" />}
      {browsable && <ChevronRight fontSize="small" sx={{ color: "text.secondary" }} />}
    </MenuItem>
  );
}

export function WorkspacePicker({
  entries,
  value,
  onChange,
  label = "Working directory",
  defaultValue,
  configuredDefault,
  onDefaultChange,
  hierarchyPreferenceKey,
  legacyHierarchyPreferenceKey,
  clearable = false,
  cockpit = false,
  compact = false,
}: {
  label?: string;
  clearable?: boolean;
  cockpit?: boolean;
  compact?: boolean;
  hierarchyPreferenceKey?: string;
  legacyHierarchyPreferenceKey?: string;
  entries: readonly WorkspaceEntry[];
  value: string;
  onChange: (value: string) => void;
  defaultValue?: string | undefined;
  configuredDefault?: string | undefined;
  onDefaultChange?: ((value: string) => void) | undefined;
}): React.JSX.Element {
  // Project placement is shared by local and remote execution. Its display
  // preference must not inherit a flat directory picker from an older flow.
  const preferenceKey =
    hierarchyPreferenceKey ??
    (label === "Project" ? "matrix.projectHierarchy" : "matrix.workspaceHierarchy");
  const legacyPreferenceKey =
    legacyHierarchyPreferenceKey ??
    (label === "Project" ? "cowboy.projectHierarchy" : "cowboy.workspaceHierarchy");
  const desktop = useContext(SurfaceContext)?.kind === "desktop";
  const tokens = useUiTokens();
  const menuRef = useRef<HTMLUListElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const go = useRef<number | null>(null);
  const [activeKey, setActiveKey] = useState<string | null>(null);
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const [path, setPath] = useState<string[]>([]);
  const [search, setSearch] = useState("");
  const [showHidden, setShowHidden] = useState(false);
  const [hierarchical, setHierarchical] = useState(
    () => readDualStorage(preferenceKey, legacyPreferenceKey) !== "false",
  );
  const visibleEntries = useMemo(
    () => visibleWorkspaceEntries(entries, value, showHidden),
    [entries, showHidden, value],
  );
  const root = useMemo(() => workspaceTree(visibleEntries), [visibleEntries]);
  const branch = workspaceBranch(root, path);
  const selected = visibleEntries.find((entry) => entry.value === value);
  const hiddenCount = entries.filter((entry) => entry.hidden && entry.value !== value).length;
  const hasGroups = visibleEntries.some(
    (entry) => (entry.hierarchyPath?.length ?? entry.label.split("/").length) > 1,
  );
  const query = search.trim().toLocaleLowerCase();
  const grouped = hierarchical && hasGroups && !query;
  const matches = query
    ? entries.filter(
        (entry) =>
          (entry.value === value && entry.hidden) ||
          `${entry.label}\n${entry.help}`.toLocaleLowerCase().includes(query),
      )
    : visibleEntries;
  const pinnedSelection =
    grouped &&
    selected?.hidden &&
    !branch.entries.includes(selected) &&
    ![...branch.children.values()].some(
      (child) => child.entries.length === 1 && child.entries[0] === selected,
    )
      ? selected
      : undefined;
  const options = workspaceOptions(
    grouped,
    branch,
    pinnedSelection,
    matches,
    !query && hiddenCount > 0,
  );
  const active =
    options.find((option) => option.key === activeKey) ??
    (!query
      ? options.find((option) => option.kind === "entry" && option.entry.value === value)
      : undefined) ??
    options[0];
  const navigate = (next: string[]): void => {
    go.current = null;
    setPath(next);
    setActiveKey(null);
    // Stay in the search field for Control navigation in Insert. A pointer
    // or a Normal-mode folder action still lands on the first child row.
    if (!desktop || document.activeElement !== searchRef.current) {
      requestAnimationFrame(() =>
        menuRef.current?.querySelector<HTMLElement>("[role=menuitem]")?.focus(),
      );
    }
  };
  const changeSearch = (next: string): void => {
    go.current = null;
    setSearch(next);
    setActiveKey(null);
  };
  useLayoutEffect(() => {
    if (desktop && anchor && active) {
      document.getElementById(optionId(active.key))?.scrollIntoView({ block: "nearest" });
    }
  }, [desktop, anchor, active?.key]);
  const openPicker = (element: HTMLElement): void => {
    const selectedPath = selected?.hierarchyPath ?? selected?.label.split("/") ?? [];
    const node = workspaceBranch(root, selectedPath);
    // A selectable parent opens itself; a leaf opens its containing directory.
    setPath(node.children.size > 0 ? node.path : node.path.slice(0, -1));
    changeSearch("");
    setAnchor(element);
  };
  const choose = (id: string): void => {
    onChange(id);
    setAnchor(null);
  };
  const activate = (option: WorkspaceOption | undefined): void => {
    if (!option) return;
    if (option.kind === "group") navigate(option.branch.path);
    else if (option.kind === "entry") {
      if (option.browsePath) navigate(option.browsePath);
      else choose(option.entry.value);
    } else {
      setPath([]);
      setActiveKey(null);
      setShowHidden(!showHidden);
    }
  };
  const onOptionsKeyDown = (event: React.KeyboardEvent, fromSearch: boolean): void =>
    handleWorkspaceOptionsKey(event, {
      fromSearch,
      go,
      jump: (end) => {
        const next = end ? options.at(-1) : options[0];
        if (!next) return;
        setActiveKey(next.key);
        if (!fromSearch) document.getElementById(optionId(next.key))?.focus();
      },
      move: (delta) => {
        const index = active ? options.indexOf(active) : -1;
        const next = options[Math.max(0, Math.min(options.length - 1, index + delta))];
        if (!next) return;
        setActiveKey(next.key);
        if (!fromSearch) document.getElementById(optionId(next.key))?.focus();
      },
      activate: () => activate(active),
      back: () => {
        if (search) {
          changeSearch("");
          searchRef.current?.focus();
        } else if (grouped && branch.path.length) navigate(branch.path.slice(0, -1));
        else setAnchor(null);
      },
      close: () => setAnchor(null),
      focusSearch: () => searchRef.current?.focus(),
      halfPage: () => {
        const list = menuRef.current;
        const height = list?.querySelector<HTMLElement>("[role=menuitem]")?.offsetHeight ?? 0;
        return list && height ? Math.max(1, Math.floor(list.clientHeight / height / 2)) : 8;
      },
    });
  return (
    <>
      <WorkspacePickerTrigger
        label={label}
        selected={selected}
        clearable={clearable && Boolean(value)}
        cockpit={cockpit}
        compact={compact}
        open={Boolean(anchor)}
        onOpen={openPicker}
        onClear={() => choose("")}
      />
      {onDefaultChange && (
        <Stack
          direction="row"
          alignItems="center"
          flexWrap="wrap"
          sx={{ gap: cockpit ? uiSize(4) : 1, mt: cockpit ? 0 : -0.5 }}
        >
          <Typography variant="caption" color="text.secondary" sx={{ mr: "auto" }}>
            Default:{" "}
            {entries.find((entry) => entry.value === defaultValue)?.label ??
              (configuredDefault ? "Unavailable — choose another project" : "Automatic")}{" "}
            · this device
          </Typography>
          {selected &&
            selected.value !== defaultValue &&
            (cockpit ? (
              <Action variant="ghost" onClick={() => onDefaultChange(selected.value)}>
                Use as default
              </Action>
            ) : (
              <Button size="small" onClick={() => onDefaultChange(selected.value)}>
                Use as default
              </Button>
            ))}
          {configuredDefault &&
            (cockpit ? (
              <Action variant="ghost" onClick={() => onDefaultChange("")}>
                Reset default
              </Action>
            ) : (
              <Button size="small" color="inherit" onClick={() => onDefaultChange("")}>
                Reset default
              </Button>
            ))}
        </Stack>
      )}
      <Popover
        open={Boolean(anchor)}
        anchorEl={anchor}
        onClose={() => setAnchor(null)}
        anchorOrigin={{ vertical: "bottom", horizontal: "left" }}
        slotProps={{
          paper: {
            sx: {
              width: anchor?.clientWidth,
              maxWidth: "calc(100vw - 32px)",
              maxHeight: "min(70dvh, 600px)",
              display: "flex",
              flexDirection: "column",
              border: 1,
              borderColor: "divider",
            },
          },
        }}
      >
        <Stack sx={{ p: 1.5, pb: 0.5, gap: 0.5, flexShrink: 0 }}>
          {desktop ? (
            <InputPickerSearchBar
              inputRef={searchRef}
              autoFocus
              value={search}
              placeholder={label === "Project" ? "Search projects" : "Search directories"}
              onChange={(event) => changeSearch(event.target.value)}
              onKeyDown={(event) => onOptionsKeyDown(event, true)}
              inputProps={{
                "aria-label": label === "Project" ? "Search projects" : "Search directories",
                "aria-controls": "workspace-picker-menu",
                "aria-activedescendant": active && optionId(active.key),
                "data-desktop-keys": "own",
                "data-desktop-claims": INPUT_PICKER_CLAIMS,
              }}
            />
          ) : (
            <TextField
              size="small"
              label={label === "Project" ? "Search projects" : "Search directories"}
              slotProps={{
                input: {
                  startAdornment: (
                    <InputAdornment position="start">
                      <Search fontSize="small" />
                    </InputAdornment>
                  ),
                },
              }}
              value={search}
              onChange={(event) => changeSearch(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "ArrowDown") {
                  event.preventDefault();
                  document
                    .querySelector<HTMLElement>("#workspace-picker-menu [role=menuitem]")
                    ?.focus();
                }
                if (event.key === "Enter") event.stopPropagation();
              }}
            />
          )}
          {clearable && value && (
            <Button
              color="inherit"
              size="small"
              onClick={() => choose("")}
              sx={{ alignSelf: "flex-start", minHeight: 44 }}
            >
              Clear selection
            </Button>
          )}
          {hasGroups && (
            <FormControlLabel
              label={label === "Project" ? "Group by machine and directory" : "Group by directory"}
              sx={{
                m: 0,
                alignSelf: "flex-start",
                "& .MuiFormControlLabel-label": {
                  fontSize: "0.875rem",
                  color: "text.secondary",
                },
              }}
              control={
                <Checkbox
                  size="small"
                  sx={{ p: 1.25, ml: -1.25 }}
                  checked={hierarchical}
                  onChange={(_, checked) => {
                    setHierarchical(checked);
                    setPath([]);
                    setActiveKey(null);
                    try {
                      writeDualStorage(preferenceKey, String(checked));
                    } catch {
                      /* optional preference */
                    }
                  }}
                />
              }
            />
          )}
          {grouped && branch.path.length > 0 && (
            <WorkspacePickerBreadcrumbs label={label} path={branch.path} navigate={navigate} />
          )}
        </Stack>
        <MenuList
          ref={menuRef}
          id="workspace-picker-menu"
          autoFocusItem={!desktop}
          aria-label={label === "Project" ? "Projects" : "Working directories"}
          data-desktop-keys={desktop ? "own" : undefined}
          data-desktop-claims={desktop ? INPUT_PICKER_CLAIMS : undefined}
          sx={{
            px: 0.75,
            pb: 0.75,
            overflowY: "auto",
            minHeight: 0,
            display: "grid",
            gridTemplateColumns: "minmax(0, 1fr)",
            gridAutoRows: desktop ? `minmax(${uiSize(32)}, auto)` : "minmax(44px, auto)",
          }}
          onKeyDownCapture={desktop ? (event) => onOptionsKeyDown(event, false) : undefined}
          onKeyDown={
            desktop
              ? undefined
              : (event) => {
                  if (event.key === "Enter") event.stopPropagation();
                  if (event.key === "ArrowLeft" && grouped && branch.path.length) {
                    event.preventDefault();
                    navigate(branch.path.slice(0, -1));
                  }
                }
          }
        >
          {options.map((option) =>
            workspaceOptionRow({
              tokens,
              option,
              value,
              label,
              desktop,
              active: active?.key === option.key,
              hiddenCount,
              showHidden,
              onFocus: () => setActiveKey(option.key),
              onActivate: () => activate(option),
            }),
          )}
          <ScrollEdges />
        </MenuList>
        {clearable && entries.length === 0 && !query && (
          <Typography sx={{ p: 2 }} color="text.secondary">
            No directories available
          </Typography>
        )}
        {query && matches.length === 0 && (
          <Typography sx={{ p: 2 }} color="text.secondary">
            {label === "Project" ? "No matching projects" : "No matching directories"}
          </Typography>
        )}
        {desktop && (
          <InputPickerFooter
            hints={[
              { keys: "⌃J/K", label: "Move" },
              { keys: "⌃D/U", label: "Half page" },
              {
                keys: "⌃H",
                label: search ? "Clear" : grouped && branch.path.length ? "Up" : "Close",
              },
              { keys: "⌃L/↵", label: "Open" },
              { keys: "Esc", label: "Close" },
            ]}
          />
        )}
      </Popover>
    </>
  );
}

function WorkspacePickerTrigger({
  label,
  selected,
  clearable,
  cockpit,
  compact,
  open,
  onOpen,
  onClear,
}: {
  label: string;
  selected: WorkspaceEntry | undefined;
  clearable: boolean;
  cockpit: boolean;
  compact: boolean;
  open: boolean;
  onOpen: (anchor: HTMLElement) => void;
  onClear: () => void;
}) {
  return (
    <CockpitTextField
      cockpit={cockpit}
      label={label}
      value={selected?.label ?? ""}
      helperText={compact ? undefined : selected?.hidden ? `${selected.help} · Hidden` : (selected?.help ?? "")}
      slotProps={{
        input: {
          readOnly: true,
          endAdornment: (
            <InputAdornment position="end">
              {clearable && (
                <HintTooltip title="Clear selection">
                  <IconButton
                    aria-label={`Clear ${label}`}
                    size="small"
                    sx={{
                      minWidth: cockpit ? uiSize(28) : 44,
                      minHeight: cockpit ? uiSize(28) : 44,
                    }}
                    onKeyDown={(event) => event.stopPropagation()}
                    onClick={(event) => {
                      event.stopPropagation();
                      onClear();
                    }}
                  >
                    <Close fontSize="small" />
                  </IconButton>
                </HintTooltip>
              )}
              {cockpit ? <DropdownCaret open={open} /> : <ExpandMore />}
            </InputAdornment>
          ),
        },
        htmlInput: {
          role: "combobox",
          "aria-expanded": open,
          "aria-haspopup": "menu",
          "aria-controls": open ? "workspace-picker-menu" : undefined,
          style: { cursor: "pointer" },
        },
      }}
      onClick={(event) => {
        onOpen(event.currentTarget);
      }}
      onKeyDown={(event) => {
        const key = shortcutKey(event.nativeEvent);
        if (key !== null && ["Enter", " ", "ArrowDown"].includes(key)) {
          event.preventDefault();
          event.stopPropagation();
          onOpen(event.currentTarget);
        }
      }}
    />
  );
}

function WorkspacePickerBreadcrumbs({
  label,
  path,
  navigate,
}: {
  label: string;
  path: string[];
  navigate: (path: string[]) => void;
}): React.JSX.Element {
  return (
    <Breadcrumbs
      aria-label={label === "Project" ? "Project path" : "Directory path"}
      separator={<ChevronRight sx={{ fontSize: glyphSize(16), color: "text.secondary" }} />}
      sx={{
        px: 0.5,
        bgcolor: "action.hover",
        borderRadius: 1.5,
        "& .MuiBreadcrumbs-separator": { mx: 0.25 },
        "& .MuiBreadcrumbs-li": { minWidth: 0, maxWidth: "100%" },
        "& .MuiButton-root": {
          minWidth: 0,
          minHeight: 44,
          px: 1,
          textTransform: "none",
          fontSize: "0.875rem",
          overflowWrap: "anywhere",
        },
      }}
    >
      <Button size="small" onClick={() => navigate([])}>
        {label === "Project" ? "All projects" : "All directories"}
      </Button>
      {path.map((part, index) =>
        index === path.length - 1 ? (
          <Typography
            key={index}
            aria-current="location"
            sx={{
              px: 1,
              py: 1.25,
              fontSize: "0.875rem",
              fontWeight: 600,
              overflowWrap: "anywhere",
            }}
          >
            {part}
          </Typography>
        ) : (
          <Button key={index} size="small" onClick={() => navigate(path.slice(0, index + 1))}>
            {part}
          </Button>
        ),
      )}
    </Breadcrumbs>
  );
}
