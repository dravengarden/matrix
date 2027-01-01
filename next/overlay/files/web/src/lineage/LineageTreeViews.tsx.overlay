import { cssTint, tokenVar } from "../ui/themes/variables";
import ChevronRightRounded from "@mui/icons-material/ChevronRightRounded";
import SwapHorizRounded from "@mui/icons-material/SwapHorizRounded";
import VisibilityOutlined from "@mui/icons-material/VisibilityOutlined";
import {
  Box,
  Button,
  ButtonBase,
  CircularProgress,
  IconButton,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";

import type { LineageBranch, LineageHop } from "../ancestorHistory";
import { GitForkIcon } from "../GitForkIcon";
import { providerPresentation } from "../providerPresentation";
import type { SessionLinkRow } from "../sessionLinks";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import { UI_RADIUS, uiSize } from "../ui/tokens/designTokens";

export interface SwitcherEntry {
  key: string;
  section: "ancestor" | "current" | "child" | "sibling";
  sessionId: string;
  title: string;
  provider: string;
  kind: string;
  badge?: string | undefined;
  openable: boolean;
  hop?: LineageHop | undefined;
}

export function buildEntries(
  sessionId: string,
  currentTitle: string,
  currentProvider: string,
  hops: readonly LineageHop[],
  branches: readonly LineageBranch[],
): SwitcherEntry[] {
  const entries: SwitcherEntry[] = [];
  for (const hop of [...hops].reverse()) {
    entries.push({
      key: `anc:${hop.session_id}`,
      section: "ancestor",
      sessionId: hop.session_id,
      title: hop.title || hop.session_id,
      provider: hop.provider,
      kind: hop.kind,
      badge: hop.parent_state === "trashed" ? "In Trash" : hop.parent_state === "purged" ? "Archived" : undefined,
      openable: hop.parent_state === "live",
      hop,
    });
  }
  entries.push({
    key: `cur:${sessionId}`,
    section: "current",
    sessionId,
    title: currentTitle || sessionId,
    provider: currentProvider,
    kind: "current",
    badge: "Current",
    openable: false,
  });
  for (const branch of branches) {
    entries.push({
      key: `br:${branch.session_id}`,
      section: branch.relation === "child" ? "child" : "sibling",
      sessionId: branch.session_id,
      title: branch.title || branch.session_id,
      provider: branch.provider,
      kind: branch.kind,
      badge: branch.trashed ? "In Trash" : undefined,
      openable: !branch.trashed,
    });
  }
  return entries;
}

export function isHopPeekable(hop: LineageHop | undefined): hop is LineageHop {
  return Boolean(hop && (hop.history_state === "live" || hop.history_state === "archived"));
}

export function hopToLink(hop: LineageHop): SessionLinkRow {
  return {
    id: hop.session_id,
    kind: hop.kind === "replace" ? "continued" : "forked",
    state: hop.parent_state === "live" ? "open" : hop.parent_state === "trashed" ? "trash" : "deleted",
    title: hop.title || hop.session_id,
    ...(hop.before_seq !== null ? { before: hop.before_seq } : {}),
  };
}

export function entrySubtitle(entry: SwitcherEntry): string {
  const agent = entry.provider ? providerPresentation(entry.provider).agent : "";
  if (entry.section === "current") return agent || "Active session";
  if (entry.section === "ancestor") {
    const role = entry.kind === "replace" ? "Continued from" : "Forked from";
    return [role, agent].filter(Boolean).join(" · ");
  }
  const role = entry.section === "child"
    ? entry.kind === "replace" ? "Continuation" : "Branch"
    : entry.kind === "replace" ? "Sibling handoff" : "Sibling branch";
  return [role, agent].filter(Boolean).join(" · ");
}

export function EntryBadge({ label, active }: { label: string; active: boolean }): React.JSX.Element {
  return (
    <Typography
      component="span"
      variant="caption"
      sx={(theme) => ({
        flexShrink: 0,
        px: 0.9,
        borderRadius: `${UI_RADIUS.inset}px`,
        lineHeight: "1.35rem",
        fontSize: "0.7rem",
        fontWeight: active ? 600 : 500,
        color: active ? "primary.main" : "text.secondary",
        bgcolor: active
          ? cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.22 : 0.12)
          : theme.palette.action.hover,
      })}
    >
      {label}
    </Typography>
  );
}

export function LineageNodeRail({
  entry,
  hasAbove,
  hasBelow,
}: {
  entry: SwitcherEntry;
  hasAbove: boolean;
  hasBelow: boolean;
}): React.JSX.Element {
  const isCurrent = entry.section === "current";
  const Icon = entry.kind === "replace" ? SwapHorizRounded : GitForkIcon;
  return (
    <Box
      aria-hidden
      data-lineage-rail-node
      sx={{
        position: "relative",
        width: glyphSize(24),
        alignSelf: "stretch",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
      }}
    >
      {hasAbove && (
        <Box
          sx={(theme) => ({
            position: "absolute",
            top: -4,
            bottom: "50%",
            width: "1.5px",
            bgcolor: cssTint(tokenVar("text.primary"), theme.palette.mode === "dark" ? 0.16 : 0.12),
          })}
        />
      )}
      {hasBelow && (
        <Box
          sx={(theme) => ({
            position: "absolute",
            top: "50%",
            bottom: -4,
            width: "1.5px",
            bgcolor: cssTint(tokenVar("text.primary"), theme.palette.mode === "dark" ? 0.16 : 0.12),
          })}
        />
      )}
      <Box
        sx={(theme) => ({
          position: "relative",
          zIndex: 1,
          width: glyphSize(22),
          height: glyphSize(22),
          borderRadius: `${UI_RADIUS.pill}px`,
          display: "grid",
          placeItems: "center",
          bgcolor: isCurrent
            ? cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.24 : 0.14)
            : theme.palette.background.paper,
          border: isCurrent ? "none" : `1px solid ${theme.palette.divider}`,
        })}
      >
        {isCurrent ? (
          <Box sx={{ width: glyphSize(8), height: glyphSize(8), borderRadius: "50%", bgcolor: "primary.main" }} />
        ) : (
          <Icon sx={{ fontSize: glyphSize(13), color: "text.secondary" }} />
        )}
      </Box>
    </Box>
  );
}

export function BranchRow({
  entry,
  idx,
  total,
  desktop,
  selected,
  onSelect,
  onOpen,
  onPeek,
}: {
  entry: SwitcherEntry;
  idx: number;
  total: number;
  desktop: boolean;
  selected: boolean;
  onSelect: (index: number) => void;
  onOpen: (entry: SwitcherEntry) => void;
  onPeek: (hop: LineageHop) => void;
}): React.JSX.Element {
  const isCurrent = entry.section === "current";
  const keyboardSelected = desktop && selected;
  const peekable = isHopPeekable(entry.hop);
  const interactive = isCurrent || entry.openable || peekable;
  const rowInner = (
    <>
      <LineageNodeRail entry={entry} hasAbove={idx > 0} hasBelow={idx < total - 1} />
      <Box sx={{ flex: 1, minWidth: 0, py: 0.75 }}>
        <Typography
          variant="body2"
          noWrap
          sx={{
            fontWeight: isCurrent ? 600 : 500,
            lineHeight: 1.35,
            color: interactive ? "text.primary" : "text.secondary",
          }}
        >
          {entry.title}
        </Typography>
        <Typography variant="caption" color="text.secondary" noWrap sx={{ display: "block", lineHeight: 1.35 }}>
          {entrySubtitle(entry)}
        </Typography>
      </Box>
      {entry.badge && <EntryBadge label={entry.badge} active={isCurrent} />}
      {entry.openable && !entry.badge && (
        <ChevronRightRounded sx={{ fontSize: glyphSize(18), color: "text.disabled", flexShrink: 0 }} />
      )}
    </>
  );
  const mainSx = {
    flex: 1,
    minWidth: 0,
    minHeight: desktop ? 46 : 54,
    display: "flex",
    alignItems: "center",
    justifyContent: "flex-start",
    textAlign: "left" as const,
    gap: 1.25,
    pl: 1,
    pr: peekable ? 0.5 : 1.25,
    borderRadius: "12px",
  };
  return (
    <Stack
      component="li"
      direction="row"
      alignItems="center"
      sx={(theme) => ({
        borderRadius: "12px",
        bgcolor: keyboardSelected
          ? cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.16 : 0.09)
          : isCurrent
            ? cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.13 : 0.07)
            : "transparent",
        boxShadow: keyboardSelected
          ? `inset 0 0 0 1px ${cssTint(tokenVar("accent.solid"), 0.38)}`
          : "none",
        transition: "background-color 120ms ease",
        ...(interactive && desktop
          ? {
              "&:hover": {
                bgcolor: cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.14 : 0.07),
              },
            }
          : {}),
      })}
    >
      {interactive ? (
        <ButtonBase
          onMouseEnter={desktop ? (): void => onSelect(idx) : undefined}
          onClick={(): void => onOpen(entry)}
          sx={mainSx}
        >
          {rowInner}
        </ButtonBase>
      ) : (
        <Box sx={{ ...mainSx, opacity: 0.78 }}>{rowInner}</Box>
      )}
      {peekable && (
        <Tooltip title="Peek read-only (p)">
          <IconButton
            size="small"
            aria-label="Peek ancestor"
            onClick={(): void => {
              if (entry.hop) onPeek(entry.hop);
            }}
            sx={{
              width: desktop ? uiSize(34) : 40,
              height: desktop ? uiSize(34) : 40,
              mr: 0.5,
              color: "text.secondary",
              "& .MuiSvgIcon-root": { fontSize: "1.125rem" },
            }}
          >
            <VisibilityOutlined />
          </IconButton>
        </Tooltip>
      )}
    </Stack>
  );
}

export function BranchListBody({
  sessionId,
  desktop,
  entries,
  loading,
  activeIndex,
  onSelectIndex,
  onOpen,
  onPeek,
  onNewFork,
}: {
  sessionId: string;
  desktop: boolean;
  entries: readonly SwitcherEntry[];
  loading: boolean;
  activeIndex: number;
  onSelectIndex: (index: number) => void;
  onOpen: (entry: SwitcherEntry) => void;
  onPeek: (hop: LineageHop) => void;
  onNewFork: () => void;
}): React.JSX.Element {
  return (
    <Box data-lineage-branch-list={sessionId}>
      {loading && entries.length <= 1 && (
        <Stack direction="row" spacing={1} alignItems="center" justifyContent="center" sx={{ py: 2, color: "text.secondary" }}>
          <CircularProgress size={desktopSize(14)} color="inherit" />
          <Typography variant="caption">Loading branches…</Typography>
        </Stack>
      )}
      <Stack component="ul" spacing={0.5} sx={{ listStyle: "none", m: 0, p: 0 }}>
        {entries.map((entry, idx) => (
          <BranchRow
            key={entry.key}
            entry={entry}
            idx={idx}
            total={entries.length}
            desktop={desktop}
            selected={idx === activeIndex}
            onSelect={onSelectIndex}
            onOpen={onOpen}
            onPeek={onPeek}
          />
        ))}
      </Stack>
      <Box sx={{ mt: 1.25, pt: 1.25, borderTop: 1, borderColor: "divider" }}>
        <Button
          fullWidth
          variant="text"
          startIcon={<GitForkIcon />}
          onClick={onNewFork}
          sx={(theme) => ({
            minHeight: 44,
            borderRadius: "12px",
            textTransform: "none",
            fontWeight: 600,
            color: "primary.main",
            bgcolor: cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.14 : 0.08),
            "&:hover": {
              bgcolor: cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.2 : 0.13),
            },
          })}
        >
          New fork or switch agent…
        </Button>
      </Box>
    </Box>
  );
}
