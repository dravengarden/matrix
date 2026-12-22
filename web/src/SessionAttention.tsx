import { useHeldWhile } from "./sessions/useHeldWhile";
import { useMemo, useState } from "react";
import { Box, Button, ListItemText, Menu, MenuItem, Tooltip } from "@mui/material";
import PendingActionsOutlined from "@mui/icons-material/PendingActionsOutlined";
import { UI_FONT_FAMILY, UI_RADIUS, UI_TYPE, uiSize } from "./ui/tokens/designTokens";
import { tokenVar } from "./ui/themes/variables";
import { useCallApproval, useCallApprovalSessionIds } from "./callApproval";
import { useAwaitingLive } from "./delegation/useDelegatedInputs";
import type { SessionMeta } from "./protocol";
import { foldedPendingAttention, sessionAttentionLabel } from "./sessionAttentionModel";
import {
  effectiveSessionFolder,
  folderAncestors,
  projectFolderIndex,
  type SessionFoldersValue,
} from "./sessionFolders";
import { groupSessionChildren } from "./sessions/sessionChildGroups";

const REVEAL_DELEGATED_INPUTS_EVENT = "cowboy:reveal-delegated-inputs";

export function SessionActionBadgeView({
  label,
}: {
  label: string | null;
}): React.JSX.Element | null {
  if (!label) return null;
  return (
    <Tooltip title={`${label} · open this session to respond`}>
      <Box
        component="span"
        data-session-action-needed
        role="status"
        sx={{
          display: "inline-flex",
          alignItems: "center",
          gap: 0.35,
          flexShrink: 0,
          color: "text.primary",
          fontSize: UI_TYPE.xs,
          fontWeight: 600,
        }}
      >
        <PendingActionsOutlined sx={{ fontSize: "1em", color: "warning.main" }} />
        {label}
      </Box>
    </Tooltip>
  );
}

export function SessionActionBadge({
  session,
  foldedChildren,
}: {
  session: SessionMeta;
  foldedChildren?: readonly SessionMeta[] | undefined;
}): React.JSX.Element | null {
  const call = useCallApproval(session.id);
  const callsJson = useCallApprovalSessionIds();
  const live = useAwaitingLive();
  const inputs = useMemo(() => {
    const children = foldedChildren ?? [];
    if (children.length === 0) return live ? (session.awaiting?.inputs ?? 0) : 0;
    const callIds = new Set<string>(JSON.parse(callsJson) as string[]);
    const { awaiting: _awaiting, ...withoutAwaiting } = session;
    const effective: SessionMeta = live ? session : withoutAwaiting;
    return foldedPendingAttention(effective, children, callIds);
  }, [session, foldedChildren, callsJson, live]);
  return <SessionActionBadgeView label={sessionAttentionLabel(session, call !== null, inputs)} />;
}

type AttentionEntry = {
  session: SessionMeta;
  label: string;
  targetId: string;
  foldedUnderParent: boolean;
};
type AttentionIndex = { all: AttentionEntry[]; byFolder: Map<string, AttentionEntry[]> };
const globalAttentionCache = new WeakMap<
  readonly SessionMeta[],
  { calls: string; live: boolean; index: AttentionIndex }
>();
const attentionCache = new WeakMap<
  readonly SessionMeta[],
  {
    folders: SessionFoldersValue | undefined;
    calls: string;
    live: boolean;
    index: AttentionIndex;
  }
>();

export function attentionIndex(
  sessions: readonly SessionMeta[],
  folders: SessionFoldersValue | undefined,
  calls: string,
  live: boolean,
): AttentionIndex {
  const cached = folders ? attentionCache.get(sessions) : globalAttentionCache.get(sessions);
  if (
    cached &&
    (!folders || ("folders" in cached && cached.folders === folders)) &&
    cached.calls === calls &&
    cached.live === live
  )
    return cached.index;
  const ids = new Set<string>(JSON.parse(calls) as string[]);
  const projects = folders ? projectFolderIndex(folders) : undefined;
  const folderOf = new Map<string, string | null>();
  if (folders && projects) {
    for (const session of sessions) {
      folderOf.set(session.id, effectiveSessionFolder(session, folders, projects));
    }
  }
  const { parentOf, childrenByParent } = groupSessionChildren(
    sessions,
    folderOf,
    ids,
    folders?.placement,
  );
  const all = sessions.flatMap((session) => {
    const folded = childrenByParent.get(session.id) ?? [];
    const watched = live ? (session.awaiting?.inputs ?? 0) : 0;
    const foldedCount = folded.reduce(
      (count, child) =>
        count +
        (child.attention?.approvals ?? 0) +
        (child.attention?.questions ?? 0) +
        (child.attention?.other ?? 0) +
        Number(ids.has(child.id)),
      0,
    );
    const inputs = folded.length > 0 ? Math.max(0, watched - foldedCount) : watched;
    const label = sessionAttentionLabel(session, ids.has(session.id), inputs);
    if (!label) return [];
    const rootParentId = parentOf.get(session.id);
    return [
      {
        session,
        label,
        targetId: rootParentId ?? session.id,
        foldedUnderParent: rootParentId !== undefined,
      },
    ];
  });
  const byFolder = new Map<string, AttentionEntry[]>();
  if (folders) {
    for (const entry of all) {
      const parent = folderOf.get(entry.session.id);
      if (!parent) continue;
      for (const folder of [parent, ...folderAncestors(folders, parent)]) {
        const entries = byFolder.get(folder) ?? [];
        entries.push(entry);
        byFolder.set(folder, entries);
      }
    }
  }
  const index = { all, byFolder };
  if (folders) attentionCache.set(sessions, { folders, calls, live, index });
  else globalAttentionCache.set(sessions, { calls, live, index });
  return index;
}

/** The same persistent inbox is available globally and on a collapsed folder.
 * It navigates to the existing decision dock; approval never happens in a row. */
export function SessionAttentionMenu({
  sessions,
  onPick,
  folder,
  folders,
  compact = false,
  hold = false,
}: {
  sessions: readonly SessionMeta[];
  onPick: (id: string) => void;
  folder?: string;
  folders?: SessionFoldersValue;
  /** The inset Desktop folder row already names the folder and total. */
  compact?: boolean;
  /** While someone reads the list below, the inbox neither opens nor gives up
   * its row; the rows and folders carry their own badges meanwhile. */
  hold?: boolean;
}): React.JSX.Element | null {
  const calls = useCallApprovalSessionIds();
  const live = useAwaitingLive();
  const index = attentionIndex(sessions, folders, calls, live);
  const pending = folder && folders ? (index.byFolder.get(folder) ?? []) : index.all;
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const shown = useHeldWhile(hold, pending.length > 0);
  if (!(hold ? shown : pending.length > 0)) return null;
  return (
    <Box
      component="span"
      onClick={(event) => event.stopPropagation()}
      sx={{
        flexShrink: 0,
        ...(pending.length === 0 && { visibility: "hidden" }),
      }}
    >
      <Button
        size="small"
        color="inherit"
        startIcon={<PendingActionsOutlined sx={{ color: "warning.main" }} />}
        data-session-attention-inbox={folder ?? "all"}
        data-desktop-claims={compact ? "Enter" : undefined}
        aria-haspopup="menu"
        aria-expanded={anchor !== null}
        aria-label={`${pending.length} sessions need action${folder ? " in this folder" : ""}`}
        onClick={(event) => setAnchor(event.currentTarget)}
        sx={{
          minWidth: 0,
          minHeight: 44,
          fontSize: UI_TYPE.xs,
          whiteSpace: "nowrap",
          "@media (pointer: fine)": { minHeight: 32 },
          // In a folder row the target reaches past the text instead of making
          // the row, and everything below it, taller.
          ...(folder && !compact && { my: "-8px" }),
          ...(compact && {
            minHeight: uiSize(16),
            height: uiSize(16),
            px: uiSize(3),
            py: 0,
            borderRadius: `${UI_RADIUS.tail}px`,
            fontFamily: UI_FONT_FAMILY.mono,
            color: tokenVar("status.warning.fg"),
            bgcolor: tokenVar("status.warning.bg"),
            "& .MuiButton-startIcon": { ml: 0, mr: uiSize(2) },
            "@media (pointer: fine)": { minHeight: uiSize(16) },
          }),
        }}
      >
        {compact ? pending.length : <>{pending.length} need action</>}
      </Button>
      {anchor !== null && (
        <Menu anchorEl={anchor} open onClose={() => setAnchor(null)}>
          {pending.map(({ session, label, targetId, foldedUnderParent }) => (
            <MenuItem
              key={session.id}
              data-session-attention-session={session.id}
              data-session-attention-target={targetId}
              onClick={() => {
                setAnchor(null);
                onPick(targetId);
                if (foldedUnderParent) {
                  globalThis.dispatchEvent(
                    new CustomEvent(REVEAL_DELEGATED_INPUTS_EVENT, {
                      detail: { sessionId: targetId },
                    }),
                  );
                }
              }}
            >
              <ListItemText primary={session.title} secondary={label} />
            </MenuItem>
          ))}
        </Menu>
      )}
    </Box>
  );
}
