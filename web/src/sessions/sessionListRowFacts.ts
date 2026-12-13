import type { SessionMeta } from "../protocol";
import { jsonValueEqual, sameAppChromeSessions, sameDesktopRowSessionMeta } from "../sessionIdentity";
import type { SessionTreeRow } from "../sessionTree";
import type { SessionListRowsContext } from "./SessionListRows";
import { sidebarSortableMemoKey } from "./sessionListRowStyles";

export function folderRowDependencies(
  row: Extract<SessionTreeRow, { kind: "folder" }>,
  rowKey: string,
  ctx: SessionListRowsContext,
): readonly unknown[] {
  const f = row.folder;
  const { styles, sortable, desktop } = ctx;
  return [
    f,
    row.depth,
    row.expanded,
    row.sessionCount,
    row.activity.working,
    row.activity.attention,
    row.activity.live,
    desktop,
    styles,
    ctx.movePicking,
    ctx.movePrefix,
    ctx.moveLabelOf(f.id),
    ctx.moveCurrentFolder === f.id,
    ctx.dropHighlight(row, rowKey),
    sidebarSortableMemoKey(sortable, rowKey, desktop),
    ctx.folderMenu?.folder.id === f.id,
    ctx.allowNewSession,
    Boolean(ctx.onNewInFolder),
  ];
}

export function sessionDragDependencies(
  ctx: Pick<SessionListRowsContext, "sortable" | "desktop" | "dropFolderName">,
  id: string,
): readonly unknown[] {
  const dragging = ctx.sortable.draggingId === id;
  return [
    dragging,
    dragging ? ctx.dropFolderName : null,
    sidebarSortableMemoKey(ctx.sortable, id, ctx.desktop),
  ];
}

export function sessionRowDependencies(
  row: Extract<SessionTreeRow, { kind: "session" }>,
  ctx: SessionListRowsContext,
  facts: Omit<ReturnType<typeof sessionRowFacts>, "foldedChildren"> & {
    foldedChildren?: readonly SessionMeta[] | undefined;
  },
): readonly unknown[] {
  const { deleting, jumpLabel, pulse, childSummary, childrenExpanded, childAttentionSig } = facts;
  const s = row.session;
  const { activeId, desktop } = ctx;
  return [
    s,
    s.id === activeId,
    ctx.handedOff.has(s.id),
    deleting,
    jumpLabel,
    desktop,
    row.depth,
    ...sessionDragDependencies(ctx, s.id),
    ctx.dropHighlight(row, s.id),
    pulse === undefined ? null : (pulse as { animation?: string }).animation,
    ctx.accounts,
    ctx.mobileDrawer,
    ctx.movePicking,
    childSummary?.tasks ?? 0,
    childSummary?.forks ?? 0,
    childSummary?.active ?? 0,
    childSummary?.attention ?? 0,
    childrenExpanded,
    childAttentionSig,
    ctx.menuAnchor?.row.id === s.id,
    ctx.styles,
    facts.foldedChildren,
  ];
}

export function sessionRowFacts(
  row: Extract<SessionTreeRow, { kind: "session" }>,
  ctx: SessionListRowsContext,
) {
  const s = row.session;
  const { activeId } = ctx;
  const deleting = ctx.deletingSessionIds.has(s.id) || s.closing === true;
  const jumpLabel = ctx.sessionLabelsShown ? ctx.jumpLabels.get(s) : undefined;
  const pulse = ctx.fold.pulseSx(s.id);
  const childSummary = ctx.childSummaries.get(s.id);
  const foldedChildren = ctx.childrenByParent.get(s.id);
  const childrenExpanded =
    childSummary !== undefined &&
    (ctx.expandedParentIds.has(s.id) ||
      (activeId !== null && (foldedChildren?.some((child) => child.id === activeId) ?? false)));
  const childAttentionSig = foldedChildren
    ? foldedChildren
        .map(
          (c) =>
            `${c.id}:${c.attention?.approvals ?? 0}:${c.attention?.questions ?? 0}:${c.attention?.other ?? 0}`,
        )
        .join(",")
    : "";
  return {
    deleting,
    jumpLabel,
    pulse,
    childSummary,
    foldedChildren,
    childrenExpanded,
    childAttentionSig,
  };
}

export function rowActionsSuppressed(ctx: SessionListRowsContext): boolean {
  return ctx.pinned || ctx.movePicking || Boolean(ctx.sortable.drag);
}

/** Only chrome metadata participates in the boundary. The row's own live
 * subscriptions still deliver context, account, approval and cache changes. */
export function sameSessionRowFacts(
  previous: readonly unknown[],
  next: readonly unknown[],
): boolean {
  if (previous.length !== next.length) return false;
  const oldSession = previous[0] as SessionMeta;
  const newSession = next[0] as SessionMeta;
  const desktop = next[5] === true && previous[5] === true;
  const oldChildren = previous.at(-1) as readonly SessionMeta[] | undefined;
  const newChildren = next.at(-1) as readonly SessionMeta[] | undefined;
  const sameSession =
    oldSession === newSession ||
    (desktop
      ? sameDesktopRowSessionMeta(oldSession, newSession)
      : sameAppChromeSessions([oldSession], [newSession]));
  return (
    sameSession &&
    (oldChildren === newChildren || sameAppChromeSessions(oldChildren ?? [], newChildren ?? [])) &&
    sameDependencyRange(previous, next, previous.length - 1)
  );
}

export function sameFolderRowFacts(
  previous: readonly unknown[],
  next: readonly unknown[],
): boolean {
  return (
    jsonValueEqual(previous[0], next[0]) && sameDependencyRange(previous, next, previous.length)
  );
}

function sameDependencyRange(
  previous: readonly unknown[],
  next: readonly unknown[],
  end: number,
): boolean {
  if (previous.length !== next.length) return false;
  for (let index = 1; index < end; index++) {
    if (!Object.is(previous[index], next[index])) return false;
  }
  return true;
}
