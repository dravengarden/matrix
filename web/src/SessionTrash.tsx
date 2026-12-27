import { newServiceOnly, serviceMark } from "./service/serviceFunctions";
import { usePinnedDocLibrary } from "./pinnedDocs/library";
import { dayLabel, rowTitle } from "./TrashItemDetails";
// Sessions Trash chrome (docs/sessions-folders.md#trash), shared by the Mobile
// drawer and the Desktop rail. The Trash is one container pinned after the
// whole Sessions tree. It starts collapsed and only a direct toggle opens it:
// reveal, Focus and Expand all never do. Inside, deleted folders keep their
// structure and every entry shows how long it has left.

import {
  ChatBubbleOutline,
  ChevronRight,
  DeleteOutline,
  DescriptionOutlined,
  ExpandMore,
  FolderOutlined,
  MoreVert,
} from "@mui/icons-material";
import type { SxProps, Theme } from "@mui/material";
import { Box, IconButton, ListItemText, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useMemo, useState } from "react";
import type { DraftMetadata } from "./documents/model";
import { ReliableListItemButton } from "./ReliableListItemButton";
import { useTrashStoreInputs } from "./useSessionTrashController";
import { desktopSize } from "./surface/desktopSize";
import { readDualStorage, writeDualStorage } from "./storageCompat";
import {
  buildTrashTree,
  describeTrashRemaining,
  formatTrashRemaining,
  TRASH_ROOT_KEY,
  TRASH_URGENT_MS,
  staysInTrash,
  trashDeadline,
  type TrashRow,
  type TrashTree,
} from "./trashModel";

const EXPANDED_KEY = "matrix:sessions-trash:expanded";
const LEGACY_EXPANDED_KEY = "cowboy:sessions-trash:expanded";

function readExpanded(): ReadonlySet<string> {
  try {
    const parsed: unknown = JSON.parse(readDualStorage(EXPANDED_KEY, LEGACY_EXPANDED_KEY) ?? "[]");
    return new Set(
      Array.isArray(parsed) ? parsed.filter((key): key is string => typeof key === "string") : [],
    );
  } catch {
    return new Set();
  }
}

/** Open Trash rows on this device. Empty by default: Trash starts closed. */
export function useTrashExpanded(): readonly [
  ReadonlySet<string>,
  (key: string, open?: boolean) => void,
] {
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(readExpanded);
  useEffect(() => {
    writeDualStorage(EXPANDED_KEY, JSON.stringify([...expanded]));
  }, [expanded]);
  const toggle = useCallback((key: string, open?: boolean): void => {
    setExpanded((previous) => {
      const next = new Set(previous);
      if (open ?? !next.has(key)) next.add(key);
      else next.delete(key);
      return next;
    });
  }, []);
  return [expanded, toggle] as const;
}

/** A clock that ticks once a minute while `active`: countdowns read in
 *  minutes at their finest. */
export function useMinuteClock(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return undefined;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(timer);
  }, [active]);
  return now;
}

export function useTrashTree(
  drafts: readonly DraftMetadata[],
  expanded: ReadonlySet<string>,
  retentionDays: number,
): TrashTree {
  const { sessions, liveSessions, folders } = useTrashStoreInputs();
  const pinnedDocs = usePinnedDocLibrary();
  const sessionTitles = useMemo(() => {
    const map = new Map<string, string>();
    for (const s of liveSessions) map.set(s.id, s.title || "Session");
    for (const s of sessions) map.set(s.id, s.title || "Session");
    return map;
  }, [liveSessions, sessions]);
  return useMemo(
    () => buildTrashTree(sessions, folders, drafts, expanded, retentionDays, sessionTitles, pinnedDocs),
    [sessions, folders, drafts, expanded, retentionDays, sessionTitles, pinnedDocs],
  );
}

export function deadlineText(at: number): string {
  return new Date(at).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function Countdown({
  trashedAt,
  retentionDays,
  now,
}: {
  trashedAt: number | null;
  retentionDays: number;
  now: number;
}): React.JSX.Element | null {
  if (trashedAt === null) return null;
  const left = Math.max(0, trashDeadline(trashedAt, retentionDays) - now);
  const urgent = left < TRASH_URGENT_MS;
  return (
    <Typography
      component="span"
      variant="caption"
      aria-label={`Deleted permanently in ${describeTrashRemaining(left)}`}
      title={`Deleted permanently on ${deadlineText(trashDeadline(trashedAt, retentionDays))}`}
      sx={{
        flexShrink: 0,
        fontVariantNumeric: "tabular-nums",
        px: 0.75,
        borderRadius: "999px",
        lineHeight: "1.25rem",
        color: urgent ? "warning.main" : "text.secondary",
        bgcolor: (theme) =>
          urgent ? "var(--cb-status-warning-bg)" : theme.palette.action.hover,
      }}
    >
      {formatTrashRemaining(left)}
    </Typography>
  );
}

export interface SessionTrashSectionProps {
  readonly tree: TrashTree;
  readonly expanded: ReadonlySet<string>;
  readonly onToggle: (key: string) => void;
  readonly retentionDays: number;
  readonly now: number;
  readonly desktop: boolean;
  /** The list's own row geometry (indent, guides, Desktop item chrome). */
  readonly rowSx: (depth: number) => SxProps<Theme>;
  readonly onOpenRow: (row: TrashRow) => void;
  readonly onOpenMenu: () => void;
}

/** The Trash container: one header row, then its rows while open. */
function SessionTrashRow({
  row,
  desktop,
  retentionDays,
  now,
  rowSx,
  iconSx,
  onToggle,
  onOpenRow,
}: {
  row: TrashRow;
  desktop: boolean;
  retentionDays: number;
  now: number;
  rowSx: (depth: number) => unknown;
  iconSx: object;
  onToggle: (key: string) => void;
  onOpenRow: (row: TrashRow) => void;
}): React.JSX.Element {
  return (
    <ReliableListItemButton
      key={row.key}
      data-desktop-item={row.key}
      aria-expanded={row.kind === "trash-folder" ? row.expanded : undefined}
      onActivate={(): void => {
        if (row.kind === "trash-folder") onToggle(row.key);
        else onOpenRow(row);
      }}
      sx={[rowSx(row.depth + 1) as object, { opacity: 0.88 }]}
    >
      <Box
        className="matrix-session-grip matrix-folder-chevron"
        aria-hidden
        sx={{
          width: desktopSize(44),
          height: desktopSize(desktop ? 32 : 44),
          flexShrink: 0,
          display: "grid",
          placeItems: "center",
          color: "text.secondary",
        }}
      >
        {row.kind === "trash-folder" ? (
          row.expanded ? (
            <ExpandMore sx={{ fontSize: "1.5rem" }} />
          ) : (
            <ChevronRight sx={{ fontSize: "1.5rem" }} />
          )
        ) : null}
      </Box>
      <ListItemText
        primary={
          <Stack direction="row" spacing={0.75} alignItems="center" sx={{ minWidth: 0 }}>
            {row.kind === "trash-folder" ||
            (row.kind === "trash-draft" && row.draft.kind === "folder") ? (
              <FolderOutlined sx={iconSx} />
            ) : row.kind === "trash-draft" || row.kind === "trash-pinned-doc" ? (
              <DescriptionOutlined sx={iconSx} />
            ) : (
              <ChatBubbleOutline sx={iconSx} />
            )}
            <Typography variant="body2" noWrap sx={{ minWidth: 0, color: "text.secondary" }}>
              {rowTitle(row)}
            </Typography>
            {row.kind === "trash-folder" && (
              <Typography
                variant="caption"
                color="text.disabled"
                sx={{ flexShrink: 0, fontVariantNumeric: "tabular-nums" }}
              >
                {row.itemCount}
              </Typography>
            )}
          </Stack>
        }
        secondary={row.origin ? `from ${row.origin}` : undefined}
        slotProps={{
          primary: { component: "div" },
          secondary: { noWrap: true, sx: { fontSize: "0.75rem" } },
        }}
      />
      {row.kind === "trash-session" && row.session.trash_kept ? (
        <Typography variant="caption" color="warning.main" sx={{ flexShrink: 0 }}>
          Kept
        </Typography>
      ) : !row.sharesDeadline && !(row.kind === "trash-session" && staysInTrash(row.session)) && (
        <Countdown trashedAt={row.trashedAt} retentionDays={retentionDays} now={now} />
      )}
      <IconButton
        className="matrix-session-actions"
        aria-label={`Trash item actions ${rowTitle(row)}`}
        onClick={(event): void => {
          event.stopPropagation();
          onOpenRow(row);
        }}
        sx={{ ml: 0.5, width: desktopSize(44), height: desktopSize(44), flexShrink: 0 }}
      >
        <MoreVert sx={{ fontSize: "1.5rem" }} />
      </IconButton>
    </ReliableListItemButton>
  );
}

export function SessionTrashSection({
  tree,
  expanded,
  onToggle,
  retentionDays,
  now,
  desktop,
  rowSx,
  onOpenRow,
  onOpenMenu,
}: SessionTrashSectionProps): React.JSX.Element {
  const open = expanded.has(TRASH_ROOT_KEY);
  const iconSx = { fontSize: "1.25rem", flexShrink: 0, color: "text.secondary" } as const;
  return (
    <>
      <ReliableListItemButton
        data-desktop-item={TRASH_ROOT_KEY}
        data-session-trash-root
        {...serviceMark("page.trash")}
        aria-expanded={open}
        onActivate={(): void => onToggle(TRASH_ROOT_KEY)}
        sx={[rowSx(0) as object, { mt: 0.5, borderTop: 1, borderColor: "divider" }]}
      >
        <Box
          className="matrix-session-grip matrix-folder-chevron"
          aria-hidden
          sx={{
            width: desktopSize(44),
            height: desktopSize(44),
            flexShrink: 0,
            display: "grid",
            placeItems: "center",
            color: "text.secondary",
          }}
        >
          {open ? (
            <ExpandMore sx={{ fontSize: "1.5rem" }} />
          ) : (
            <ChevronRight sx={{ fontSize: "1.5rem" }} />
          )}
        </Box>
        <ListItemText
          primary={
            <Stack direction="row" spacing={0.75} alignItems="center" sx={{ minWidth: 0 }}>
              <DeleteOutline fontSize="medium" sx={{ flexShrink: 0, color: "text.secondary" }} />
              <Typography variant="body2" noWrap sx={{ minWidth: 0, fontWeight: 600 }}>
                Trash
              </Typography>
              {tree.entries > 0 && (
                <Typography
                  variant="caption"
                  color="text.secondary"
                  sx={{ flexShrink: 0, fontVariantNumeric: "tabular-nums" }}
                >
                  {tree.entries}
                </Typography>
              )}
            </Stack>
          }
          slotProps={{ primary: { component: "div" } }}
        />
        {!open && tree.soonest !== null && tree.soonest - now < TRASH_URGENT_MS && (
          <Typography variant="caption" color="warning.main" sx={{ flexShrink: 0, mr: 0.5 }}>
            {formatTrashRemaining(Math.max(0, tree.soonest - now))}
          </Typography>
        )}
        <IconButton
          className="matrix-session-actions"
          aria-label="Trash actions"
          onClick={(event): void => {
            event.stopPropagation();
            onOpenMenu();
          }}
          sx={{ ml: 0.5, width: desktopSize(44), height: desktopSize(44), flexShrink: 0 }}
        >
          <MoreVert sx={{ fontSize: "1.5rem" }} />
        </IconButton>
      </ReliableListItemButton>
      {open && tree.rows.length === 0 && (
        <Box sx={[rowSx(1) as object, { py: 1, color: "text.disabled" }]}>
          <Typography variant="caption" sx={{ fontStyle: "italic" }}>
            {newServiceOnly()
              ? "Trash is empty. Sessions stay here until you restore them."
              : `Trash is empty. Deleted sessions, documents and folders stay here for ${dayLabel(retentionDays)}.`}
          </Typography>
        </Box>
      )}
      {open &&
        tree.rows.map((row) => (
          <SessionTrashRow
            key={row.key}
            row={row}
            desktop={desktop}
            retentionDays={retentionDays}
            now={now}
            rowSx={rowSx}
            iconSx={iconSx}
            onToggle={onToggle}
            onOpenRow={onOpenRow}
          />
        ))}
    </>
  );
}

/** The live folder an item inside a trashed folder returns to. */
export { TrashItemSheet, TrashMenuSheet, useTrashRetention } from "./SessionTrashSheets";
export { TrashItemDetails } from "./TrashItemDetails";
