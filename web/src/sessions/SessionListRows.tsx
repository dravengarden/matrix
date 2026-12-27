import { joinedSession, unavailableLabel } from "../joinedSession";
import { BrowserSection } from "../standaloneBrowser/BrowserSection";
import {
  folderRowDependencies,
  sessionRowDependencies,
  sessionRowFacts,
  sameSessionRowFacts,
  sameFolderRowFacts,
  rowActionsSuppressed,
} from "./sessionListRowFacts";
export {
  folderRowDependencies,
  sessionRowDependencies,
  sessionDragDependencies,
} from "./sessionListRowFacts";
import { SidebarBrowserRow } from "../standaloneBrowser/SidebarBrowserRow";
import { SidebarPinnedDocRow } from "./SidebarPinnedDocRow";
import { MOVE_CHEVRON_WIDTH, MovePickCurrentCaption } from "./SessionMovePickRows";
import { uiHoverRow } from "../ui/primitives/hoverStyles";
import { useUiTokens } from "../ui/primitives/useUiTokens";
import { cssTint, shadeVar } from "../ui/themes/variables";
import { uiSize } from "../ui/tokens/designTokens";
import {
  SessionRowMemo,
  sidebarSortableStyle,
  type SessionListRowStyles,
} from "./sessionListRowStyles";
import { ChevronRight, ExpandMore, ExpandMoreOutlined, MoreVert } from "@mui/icons-material";
import { Box, IconButton, ListItemText, type SxProps, type Theme, Typography } from "@mui/material";
import React, { useRef } from "react";
import { SidebarActionsSuppressed } from "./DesktopSidebarRowChrome";
import { documentNotice } from "../documents/DocumentNotifications";
import { DRAFT_DRAG_TYPE } from "../documents/model";
import { draftRepository } from "../documents/store";
import { type WorkspaceDraftAction, WorkspaceDraftRow } from "../documents/WorkspaceDraft";
import { HintTooltip } from "../HintTooltip";
import type { SessionMeta } from "../protocol";
import { ReliableListItemButton } from "../ReliableListItemButton";
import type { useSessionFoldControl } from "../SessionFoldControl";
import type { SessionFolder, SessionFoldersValue } from "../sessionFolders";
import {
  DesktopSessionRowTitle,
  FolderAttentionContext,
  FolderIdentityTooltip,
  folderIdentityHasInformation,
  SessionFolderTitle,
  SessionRowGrip,
  SessionRowTitle,
} from "../SessionRowTitle";
import type { SessionTreeRow } from "../sessionTree";
import { prefetchSessionRowTail } from "./sessionListActions";
import type { SubscriptionSnapshot } from "../subscriptionAccounts";
import { desktopSize } from "../surface/desktopSize";
import type { useSortable } from "../useSortable";
import { FolderActivityBadges, MovePickLabel } from "./SessionListChrome";
import {
  type SessionChildSummary,
  SessionChildFoldBadge,
  SessionListChildOverflowRow,
  SessionListChildRow,
  SessionRowTrailingControls,
} from "./SessionListChildRows";

import { SessionRowSecondaryMeta } from "./SessionListBadges";
import { DesktopSidebarFolderActions } from "./DesktopSidebarFolderActions";
import type { SessionRowCommand } from "./useSessionListCommands";
import { DelayedNetworkProgress } from "../NetworkActionFeedback";

export interface SessionListRowsContext {
  desktop: boolean;
  mobileDrawer: boolean;
  allowNewSession: boolean;
  sessions: SessionMeta[];
  sessionFolders: SessionFoldersValue;
  activeId: string | null;
  deletingSessionIds: ReadonlySet<string>;
  handedOff: ReadonlySet<string>;
  accounts: SubscriptionSnapshot | undefined;
  pinned: boolean;
  setPinned: (pinned: boolean) => void;
  movePicking: boolean;
  movePrefix: string;
  moveCurrentFolder?: string | null | undefined;
  moveLabelOf: (folder: string | null) => string | undefined;
  performMove: (folder: string | null) => void;
  sessionLabelsShown: boolean;
  jumpLabels: ReadonlyMap<SessionMeta, string>;
  sortable: ReturnType<typeof useSortable>;
  dropFolderName: string | null;
  dropHighlight: (row: SessionTreeRow, key: string) => "header" | "body" | null;
  fold: ReturnType<typeof useSessionFoldControl>;
  styles: SessionListRowStyles;
  menuAnchor: { row: SessionMeta; el: HTMLElement } | null;
  setMenuAnchor: (next: { row: SessionMeta; el: HTMLElement } | null) => void;
  folderMenu: { folder: SessionFolder; el: HTMLElement } | null;
  setFolderMenu: (next: { folder: SessionFolder; el: HTMLElement } | null) => void;
  setFolderCollapsed: (ids: readonly string[], value: boolean) => void;
  revealMovedRow: (key: string, folder: string | null) => void;
  rowLive: React.MutableRefObject<{
    onPick: (id: string) => void;
    onRequestInfo: (s: SessionMeta) => void;
    activeId: string | null;
    runRowCommand: (command: SessionRowCommand, rowKey: string, el: HTMLElement) => void;
  }>;
  scrollingRef: React.MutableRefObject<boolean>;
  hoverPrefetchTimer: React.MutableRefObject<ReturnType<typeof setTimeout> | undefined>;
  onPick: (id: string) => void;
  onDraftAction: (action: WorkspaceDraftAction) => void;
  onNewInFolder?: ((folder: string | null) => void) | undefined;
  childrenByParent: ReadonlyMap<string, readonly SessionMeta[]>;
  childSummaries: ReadonlyMap<string, SessionChildSummary>;
  expandedParentIds: ReadonlySet<string>;
  toggleChildExpanded: (parentId: string) => void;
  toggleChildShowAll: (parentId: string) => void;
  detachChildSession: (sessionId: string) => void;
}

function SessionFolderRowTrailing({
  row,
  ctx,
}: {
  row: Extract<SessionTreeRow, { kind: "folder" }>;
  ctx: SessionListRowsContext;
}): React.JSX.Element {
  const f = row.folder;
  const { desktop } = ctx;
  return (
    <Box
      data-menu-open={ctx.folderMenu?.folder.id === f.id ? "true" : undefined}
      className="matrix-folder-trailing"
      sx={desktop ? undefined : { display: "contents" }}
    >
      <FolderActivityBadges activity={row.activity} total={row.sessionCount} />
      <Box className="matrix-row-actions" sx={desktop ? undefined : { display: "contents" }}>
        <HintTooltip title="" placement="left" enterDelay={600} enterNextDelay={600}>
          <IconButton
            disableRipple={desktop}
            className="matrix-session-actions"
            aria-label={`folder actions ${f.name}`}
            data-menu-open={ctx.folderMenu?.folder.id === f.id ? "true" : undefined}
            onClick={(e): void => {
              e.stopPropagation();
              ctx.setFolderMenu({ folder: f, el: e.currentTarget });
            }}
            sx={{
              ml: 0.5,
              width: desktopSize(44),
              height: desktopSize(44),
              flexShrink: 0,
              position: "relative",
            }}
          >
            <MoreVert sx={{ fontSize: "1.5rem" }} />
          </IconButton>
        </HintTooltip>
      </Box>
    </Box>
  );
}

const SessionListFolderRow = React.memo(
  function SessionListFolderRow({
    row,
    rowKey,
    ctx,
    sharedLive,
    deps,
  }: {
    row: Extract<SessionTreeRow, { kind: "folder" }>;
    rowKey: string;
    ctx: SessionListRowsContext;
    sharedLive?: React.RefObject<SessionListRowsContext> | undefined;
    deps: readonly unknown[];
  }): React.JSX.Element {
    const localLive = useRef(ctx);
    localLive.current = ctx;
    const live = sharedLive ?? localLive;
    const content = (
      <SessionRowMemo
        deps={deps}
        render={() => <FolderRowContent row={row} rowKey={rowKey} ctx={ctx} live={live} />}
      />
    );
    return (
      <SidebarActionsSuppressed.Provider value={rowActionsSuppressed(ctx)}>
        {content}
      </SidebarActionsSuppressed.Provider>
    );
  },
  (previous, next) =>
    Boolean(next.sharedLive) &&
    sameFolderRowFacts(previous.deps, next.deps) &&
    rowActionsSuppressed(previous.ctx) === rowActionsSuppressed(next.ctx),
);

type FolderContentProps = {
  row: Extract<SessionTreeRow, { kind: "folder" }>;
  rowKey: string;
  ctx: SessionListRowsContext;
  live: React.RefObject<SessionListRowsContext>;
};

export function DesktopFolderActionsWithHint({
  folders,
  getFolders,
  ...props
}: React.ComponentProps<typeof DesktopSidebarFolderActions> & {
  folders?: SessionFoldersValue | undefined;
  getFolders?: (() => SessionFoldersValue) | undefined;
}) {
  const { row } = props;
  return (
    <DesktopSidebarFolderActions
      {...props}
      hasInformationGain={(anchor) => {
        const title = anchor.querySelector<HTMLElement>("[data-desktop-folder-title]");
        return folderIdentityHasInformation(row, getFolders?.() ?? folders) ||
          !!title && title.scrollWidth > title.clientWidth;
      }}
      tooltipContent={() => (
        <FolderIdentityTooltip row={row} folders={getFolders?.() ?? folders} copyPaths />
      )}
    />
  );
}

function FolderRowContent({ row, rowKey, ctx, live }: FolderContentProps): React.JSX.Element {
  const f = row.folder;
  const { styles, sortable, desktop } = ctx;
  const tokens = useUiTokens();
  const destination = ctx.movePicking && ctx.moveLabelOf(f.id) !== undefined;
  return (
    <ReliableListItemButton
      disableRipple={desktop}
      key={rowKey}
      data-haptic="selection"
      data-desktop-item={rowKey}
      data-desktop-folder-row="true"
      data-desktop-pin-active={desktop && ctx.pinned ? "true" : undefined}
      data-session-list-main-row={desktop ? "true" : undefined}
      data-row-depth={row.depth}
      data-drop-highlight={ctx.dropHighlight(row, rowKey) ?? undefined}
      data-move-pick-dim={
        ctx.movePicking && ctx.moveLabelOf(f.id) === undefined ? "true" : undefined
      }
      aria-disabled={ctx.movePicking && !destination ? true : undefined}
      data-drop-target={ctx.dropHighlight(row, rowKey) === "header" ? "true" : undefined}
      aria-expanded={row.expanded}
      ref={sortable.registerItem(rowKey)}
      style={
        desktop
          ? ({
              ...sidebarSortableStyle(sortable, rowKey, desktop),
              "--sidebar-row-indent": styles.rowIndentSx(row.depth).ml,
            } as React.CSSProperties)
          : sortable.itemStyle(rowKey)
      }
      onDragOver={(event) => {
        if (event.dataTransfer.types.includes(DRAFT_DRAG_TYPE)) {
          event.preventDefault();
          event.dataTransfer.dropEffect = "move";
        }
      }}
      onDrop={(event) => {
        const id = event.dataTransfer.getData(DRAFT_DRAG_TYPE);
        if (!id) return;
        event.preventDefault();
        event.stopPropagation();
        void draftRepository()
          .document(id)
          .hydrate()
          .then(() => draftRepository().document(id).change({ type: "move", parent_id: f.id }))
          .then(() => live.current.revealMovedRow(`draft:${id}`, f.id))
          .catch((error: Error) => documentNotice(error.message));
      }}
      onActivate={(): void => {
        if (!ctx.movePicking) live.current.setFolderCollapsed([f.id], row.expanded);
        else if (destination) live.current.performMove(f.id);
      }}
      sx={
        desktop
          ? destination
            ? uiHoverRow(tokens, false)
            : undefined
          : {
              ...styles.flushRowSx,
              ...styles.treeGuideSx(row.depth),
              ...styles.dropHighlightSx(ctx.dropHighlight(row, rowKey)),
              ...styles.rowIndentSx(row.depth),
              pr: styles.ROW_END_PR,
              "@media (pointer: fine) and (hover: hover)": {
                ...(styles.rowIndentSx(row.depth)[
                  "@media (pointer: fine) and (hover: hover)"
                ] as Record<string, unknown>),
                pr: 0,
                py: 0.25,
              },
            }
      }
    >
      <FolderRowIdentity row={row} ctx={ctx} live={live} />
      {desktop ? (
        <DesktopFolderActionsWithHint
          row={row}
          folders={ctx.sessionFolders}
          canCreate={ctx.allowNewSession && Boolean(ctx.onNewInFolder)}
          movePicking={ctx.movePicking}
          getFolders={() => live.current.sessionFolders}
          onNew={() => live.current.onNewInFolder?.(f.id)}
          onMenu={(el) => live.current.setFolderMenu({ folder: f, el })}
          runCommand={(command, el) => ctx.rowLive.current.runRowCommand(command, rowKey, el)}
        />
      ) : (
        <SessionFolderRowTrailing row={row} ctx={ctx} />
      )}
      {ctx.movePicking && ctx.moveCurrentFolder === f.id && <MovePickCurrentCaption />}
    </ReliableListItemButton>
  );
}

function FolderRowIdentity({ row, ctx, live }: Pick<FolderContentProps, "row" | "ctx" | "live">) {
  const { desktop } = ctx;
  const title = (
    <SessionFolderTitle
      row={row}
      desktop={desktop}
      movePicking={ctx.movePicking}
      sessions={ctx.sessions}
      folders={ctx.sessionFolders}
      onPick={(id) => ctx.rowLive.current.onPick(id)}
      getFolders={() => live.current.sessionFolders}
    />
  );
  return (
    <>
      <Box
        className="matrix-session-grip matrix-folder-chevron"
        aria-hidden={!ctx.movePicking}
        sx={{
          width: desktop ? MOVE_CHEVRON_WIDTH : desktopSize(44),
          height: desktop ? uiSize(13.5) : desktopSize(44),
          flexShrink: 0,
          display: "grid",
          placeItems: "center",
          color: "text.secondary",
        }}
      >
        {ctx.movePicking ? (
          ctx.moveLabelOf(row.folder.id) && (
            <MovePickLabel label={ctx.moveLabelOf(row.folder.id)!} typed={ctx.movePrefix} />
          )
        ) : desktop ? (
          <ExpandMoreOutlined
            sx={{ fontSize: uiSize(13.5), transform: row.expanded ? undefined : "rotate(-90deg)" }}
          />
        ) : row.expanded ? (
          <ExpandMore sx={{ fontSize: "1.5rem" }} />
        ) : (
          <ChevronRight sx={{ fontSize: "1.5rem" }} />
        )}
      </Box>
      {desktop ? (
        title
      ) : (
        <ListItemText primary={title} slotProps={{ primary: { component: "div" } }} />
      )}
    </>
  );
}

function buildSessionRowSx({
  row,
  s,
  ctx,
  deleting,
  pulse,
}: {
  row: Extract<SessionTreeRow, { kind: "session" }>;
  s: SessionMeta;
  ctx: SessionListRowsContext;
  deleting: boolean;
  pulse: SxProps<Theme> | undefined;
}): Record<string, unknown> {
  const { desktop, sortable, styles } = ctx;
  return {
    ...styles.flushRowSx,
    ...styles.treeGuideSx(row.depth),
    ...styles.dropHighlightSx(ctx.dropHighlight(row, s.id)),
    ...styles.rowIndentSx(row.depth),
    pr: styles.ROW_END_PR,
    ...(desktop && {
      minHeight: uiSize(30),
      py: uiSize(4),
      pr: uiSize(6),
    }),
    "@media (pointer: fine) and (hover: hover)": {
      ...(styles.rowIndentSx(row.depth)["@media (pointer: fine) and (hover: hover)"] as Record<
        string,
        unknown
      >),
      pr: desktop ? uiSize(6) : 0,
      py: desktop ? uiSize(4) : 0.25,
    },
    ...(deleting && { pointerEvents: "none", opacity: 0.55 }),
    ...(pulse as Record<string, unknown> | undefined),
    ...(sortable.drag?.id === s.id && {
      bgcolor: "background.paper",
      boxShadow: (t: Theme) =>
        `0 8px 24px ${cssTint(shadeVar(t.palette.mode), t.palette.mode === "dark" ? 0.5 : 0.18)}`,
      "&::before": { display: "none" },
    }),
  };
}

function SessionRowIdentity({
  session,
  ctx,
  deleting,
  foldedChildren,
  childSummary,
  childrenExpanded,
  jumpLabel,
}: {
  session: SessionMeta;
  ctx: SessionListRowsContext;
  deleting: boolean;
  foldedChildren: readonly SessionMeta[] | undefined;
  childSummary: SessionChildSummary | undefined;
  childrenExpanded: boolean;
  jumpLabel: string | undefined;
}) {
  const active = session.id === ctx.activeId;
  const grip = !joinedSession(session.id) && (
    <SessionRowGrip
      desktop={ctx.desktop}
      deleting={deleting}
      sessionId={session.id}
      sortable={ctx.sortable}
    />
  );
  if (ctx.desktop) {
    const showActions = !joinedSession(session.id) && !jumpLabel && !deleting;
    return (
      <DesktopSessionRowTitle
        session={session}
        active={active}
        grip={grip}
        accounts={ctx.accounts}
        foldedChildren={foldedChildren}
        childSummary={childSummary}
        handedOff={ctx.handedOff.has(session.id)}
        actions={deleting ? <DelayedNetworkProgress size={uiSize(14)} /> : null}
        runCommand={
          showActions
            ? (command, el) => ctx.rowLive.current.runRowCommand(command, session.id, el)
            : undefined
        }
        foldControl={
          childSummary && (
            <SessionChildFoldBadge
              parentId={session.id}
              summary={childSummary}
              expanded={childrenExpanded}
              desktop
              onToggle={ctx.toggleChildExpanded}
            />
          )
        }
      />
    );
  }
  const meta = unavailableLabel(session.history_unavailable) ?? (
    <SessionRowSecondaryMeta
      session={session}
      accounts={ctx.accounts}
      handedOff={ctx.handedOff}
      foldedChildren={foldedChildren}
      onRequestInfo={() => ctx.rowLive.current.onRequestInfo(session)}
    />
  );
  return (
    <>
      {grip}
      <ListItemText
        sx={{ my: 0.25, minWidth: 0 }}
        primary={<SessionRowTitle session={session} active={active} />}
        secondary={meta}
        slotProps={{
          primary: { component: "div" },
          secondary: { component: "div", noWrap: true, variant: "caption" },
        }}
      />
    </>
  );
}

const SessionListSessionRow = React.memo(
  function SessionListSessionRow({
    row,
    ctx,
    facts,
    deps,
  }: {
    row: Extract<SessionTreeRow, { kind: "session" }>;
    ctx: SessionListRowsContext;
    facts: ReturnType<typeof sessionRowFacts>;
    deps: readonly unknown[];
    sharedLive?: React.RefObject<SessionListRowsContext> | undefined;
  }): React.JSX.Element {
    return (
      <SidebarActionsSuppressed.Provider value={rowActionsSuppressed(ctx)}>
        <SessionRowMemo
          deps={deps}
          equals={sameSessionRowFacts}
          render={() => <SessionRowContent row={row} ctx={ctx} {...facts} />}
        />
      </SidebarActionsSuppressed.Provider>
    );
  },
  (previous, next) =>
    Boolean(next.sharedLive) &&
    sameSessionRowFacts(previous.deps, next.deps) &&
    rowActionsSuppressed(previous.ctx) === rowActionsSuppressed(next.ctx),
);

type SessionContentProps = {
  row: Extract<SessionTreeRow, { kind: "session" }>;
  ctx: SessionListRowsContext;
  deleting: boolean;
  jumpLabel: string | undefined;
  pulse: SxProps<Theme> | undefined;
  childSummary: SessionChildSummary | undefined;
  foldedChildren: readonly SessionMeta[] | undefined;
  childrenExpanded: boolean;
};

function SessionRowContent({
  row,
  ctx,
  deleting,
  jumpLabel,
  pulse,
  childSummary,
  foldedChildren,
  childrenExpanded,
}: SessionContentProps) {
  const s = row.session;
  const { desktop, activeId, sortable } = ctx;
  return (
    <ReliableListItemButton
      disableRipple={desktop}
      key={s.id}
      {...(desktop && !joinedSession(s.id) && !deleting && !ctx.movePicking ? sortable.rowDragProps(s.id) : {})}
      data-haptic="selection"
      data-desktop-item={s.id}
      data-desktop-session-row={desktop ? "true" : undefined}
      data-desktop-pin-active={desktop && ctx.pinned ? "true" : undefined}
      data-session-list-main-row={desktop ? "true" : undefined}
      data-row-depth={row.depth}
      data-drop-highlight={ctx.dropHighlight(row, s.id) ?? undefined}
      data-dragging-row={sortable.drag?.id === s.id ? "true" : undefined}
      data-session-has-children={desktop && foldedChildren?.length ? "true" : undefined}
      data-desktop-current={desktop && s.id === activeId ? "true" : undefined}
      data-session-deleting={deleting ? "true" : undefined}
      aria-busy={deleting || undefined}
      aria-disabled={deleting || undefined}
      ref={sortable.registerItem(s.id)}
      style={
        desktop
          ? ({
              ...sidebarSortableStyle(sortable, s.id, desktop),
              "--sidebar-row-indent": ctx.styles.rowIndentSx(row.depth).ml,
            } as React.CSSProperties)
          : sortable.itemStyle(s.id)
      }
      selected={s.id === activeId}
      onPointerEnter={
        desktop
          ? (event): void => {
              if (
                ctx.scrollingRef.current ||
                event.pointerType !== "mouse" ||
                s.id === ctx.rowLive.current.activeId
              )
                return;
              clearTimeout(ctx.hoverPrefetchTimer.current);
              ctx.hoverPrefetchTimer.current = setTimeout(() => {
                if (!ctx.scrollingRef.current) prefetchSessionRowTail(s.id);
              }, 350);
            }
          : undefined
      }
      onPointerLeave={
        desktop ? (): void => clearTimeout(ctx.hoverPrefetchTimer.current) : undefined
      }
      onActivate={(): void => {
        if (deleting || ctx.movePicking) return;
        ctx.setPinned(false);
        ctx.rowLive.current.onPick(s.id);
      }}
      sx={desktop ? pulse : buildSessionRowSx({ row, s, ctx, deleting, pulse })}
    >
      <SessionRowIdentity
        session={s}
        ctx={ctx}
        deleting={deleting}
        foldedChildren={foldedChildren}
        childSummary={childSummary}
        childrenExpanded={childrenExpanded}
        jumpLabel={jumpLabel}
      />
      {!joinedSession(s.id) && <SessionRowTrailingControls
        s={s}
        ctx={ctx}
        deleting={deleting}
        jumpLabel={jumpLabel}
        childSummary={childSummary}
        childrenExpanded={childrenExpanded}
      />}
    </ReliableListItemButton>
  );
}

export function renderSessionTreeRow(
  row: SessionTreeRow,
  rowKey: string,
  ctx: SessionListRowsContext,
  desktopRows?: {
    live: React.RefObject<SessionListRowsContext>;
    attention: ((folder: string) => React.ContextType<typeof FolderAttentionContext>) | NonNullable<React.ContextType<typeof FolderAttentionContext>>;
  },
): React.JSX.Element | null {
  const sharedLive = desktopRows?.live;
  if (row.kind === "pinned_doc") return <SidebarPinnedDocRow key={rowKey} row={row} ctx={ctx} />;
  if (row.kind === "browser" && joinedSession(ctx.activeId ?? undefined)) return null;
  if (row.kind === "browser" && "browsers" in row) return <BrowserSection key={rowKey} row={row} ctx={ctx} />;
  if (row.kind === "browser") return <SidebarBrowserRow key={rowKey} row={row} ctx={ctx} />;
  if (row.kind === "session-child") return <SessionListChildRow key={rowKey} row={row} ctx={ctx} />;
  if (row.kind === "session-child-overflow") {
    return <SessionListChildOverflowRow key={rowKey} row={row} rowKey={rowKey} ctx={ctx} />;
  }
  if (row.kind === "empty") {
    return (
      <Box
        component="li"
        key={rowKey}
        data-session-folder-empty={row.folder}
        ref={ctx.sortable.registerItem(rowKey)}
        style={ctx.sortable.itemStyle(rowKey)}
        sx={{
          ...ctx.styles.treeGuideSx(row.depth),
          ...ctx.styles.dropHighlightSx(ctx.dropHighlight(row, rowKey)),
          position: "relative",
          listStyle: "none",
          display: "flex",
          alignItems: "center",
          minHeight: ctx.desktop ? uiSize(28) : 36,
          ...ctx.styles.rowIndentSx(row.depth, 18, 12),
          pr: ctx.styles.ROW_END_PR,
          color: "text.disabled",
          "@media (pointer: fine) and (hover: hover)": {
            ...(ctx.styles.rowIndentSx(row.depth, 18, 12)[
              "@media (pointer: fine) and (hover: hover)"
            ] as Record<string, unknown>),
            minHeight: ctx.desktop ? uiSize(28) : 30,
          },
        }}
      >
        <Typography variant="caption" sx={{ fontStyle: "italic" }}>
          {ctx.sortable.drag ? "Drop here to file into this folder" : "Empty — drag a session here"}
        </Typography>
      </Box>
    );
  }
  if (row.kind === "folder") {
    const folder = (
      <SessionListFolderRow
        key={rowKey}
        row={row}
        rowKey={rowKey}
        ctx={ctx}
        sharedLive={sharedLive}
        deps={folderRowDependencies(row, rowKey, ctx)}
      />
    );
    // Attention is independently live, but its context propagation is bounded
    // to the folder rather than traversing every mounted session row.
    const attention = desktopRows?.attention ?? {
      sessions: ctx.sessions,
      folders: ctx.sessionFolders,
      onPick: ctx.onPick,
    };
    return (
      <FolderAttentionContext.Provider
        key={rowKey}
        value={typeof attention === "function" ? attention(row.folder.id) : attention}
      >
        {folder}
      </FolderAttentionContext.Provider>
    );
  }
  if (row.kind === "draft") {
    return (
      <WorkspaceDraftRow
        key={`draft:${row.draft.id}`}
        draft={row.draft}
        selected={ctx.activeId === `draft:${row.draft.id}`}
        sortable={ctx.sortable}
        desktop={ctx.desktop}
        onPick={() => {
          if (!ctx.movePicking) ctx.onPick(`draft:${row.draft.id}`);
        }}
        onAction={ctx.onDraftAction}
        sx={{
          ...ctx.styles.flushRowSx,
          ...ctx.styles.treeGuideSx(row.depth),
          ...ctx.styles.dropHighlightSx(ctx.dropHighlight(row, `draft:${row.draft.id}`)),
          ...ctx.styles.rowIndentSx(row.depth),
          pr: ctx.desktop ? uiSize(6) : 0,
        }}
      />
    );
  }
  const facts = sessionRowFacts(row, ctx);
  return (
    <SessionListSessionRow
      key={row.session.id}
      row={row}
      ctx={ctx}
      facts={facts}
      sharedLive={sharedLive}
      deps={sessionRowDependencies(row, ctx, facts)}
    />
  );
}

// In-source Bun checks run with the row mapper suite. Vite drops this branch.
if (import.meta.env.NODE_ENV === "test" && "require" in import.meta) {
  const { test, expect } = (import.meta as ImportMeta & { require(id: string): {
    test(name: string, run: () => Promise<void>): void;
    expect(value: unknown): { toBe(value: unknown): void; toEqual(value: unknown): void };
  } }).require("bun:test");
  const session = (id: string): SessionMeta => ({ id, provider: "codex", cwd: "/", title: id, status: "starting" });
  const folders = {
    folders: ["a", "b"].map((id, position) => ({ id, name: id, position, parent: null, project: id })),
    placement: { root: "a", child: "a", planner: "b" },
  };
  test("[ci-count] pending creation stays first across the authoritative delta", async () => {
    const { displayedSessionOrder } = await import("../sessionTree");
    const { withPendingSession } = await import("../app/useAppChromeStore");
    const pending = session("new");
    const rows = [session("root")];
    const confirmed = [...rows, session("new")];
    for (const list of [rows, confirmed]) {
      expect(displayedSessionOrder(withPendingSession(list, pending)).map(s => s.id)).toEqual(["new", "root"]);
    }
    expect(withPendingSession(confirmed, pending)).toBe(confirmed);
  });
  test("[ci-count] creation previews folder and Global without overriding a patch", async () => {
    const { createdPlacement } = await import("../app/useAppChromeStore");
    const { effectiveSessionFolder } = await import("../sessionFolders");
    const row = { ...session("new"), workspace_name: "a" };
    const preview = createdPlacement(folders, row.id, "b");
    expect(effectiveSessionFolder(row, preview)).toBe("b");
    expect(effectiveSessionFolder(row, createdPlacement(folders, row.id, null))).toBe(null);
    expect(createdPlacement(preview, row.id, null)).toBe(preview);
  });
  test("[ci-count] spawn invalidates zero unrelated child and folder wrappers or attention providers", async () => {
    const { folderAttentionValues } = await import("../desktop/sidebar/useNavigatorState");
    const { buildSessionTree, sessionTreeRowKey } = await import("../sessionTree");
    const base = [session("planner"), session("root"), { ...session("child"), parent_session_id: "root" }];
    const ctx = { desktop: true, sessionFolders: folders, sessions: base, moveLabelOf: () => undefined,
      dropHighlight: () => null, sortable: { itemStyle: () => ({}) }, fold: { pulseSx: () => undefined },
      deletingSessionIds: new Set(), handedOff: new Set() } as unknown as SessionListRowsContext;
    const live = { current: ctx };
    let previous: ReturnType<typeof folderAttentionValues> = new Map();
    function wrappers(sessions: SessionMeta[], sessionFolders: SessionFoldersValue) {
      const tree = buildSessionTree(sessions, sessionFolders, new Set(), [], [], { expandedParents: new Set(["root"]) });
      live.current = { ...ctx, sessions, sessionFolders };
      const values = folderAttentionValues(live, tree.folderOf, previous);
      previous = values;
      const attention = (id: string) => values.get(id)?.value ?? null;
      return tree.rows.filter(row => row.kind === "session-child" || (row.kind === "folder" && row.folder.id === "a"))
        .map(row => renderSessionTreeRow(row, sessionTreeRowKey(row), live.current, { live, attention })!);
    }
    const first = wrappers(base, folders);
    const next = wrappers([...base, { ...session("new"), parent_session_id: "planner" }], {
      ...folders, placement: { ...folders.placement, new: "b" },
    });
    expect(first.length).toBe(2);
    type Props = { value?: unknown; children?: React.ReactElement };
    for (const [index, before] of first.entries()) {
      const after = next[index]!;
      expect((before.props as Props).value).toBe((after.props as Props).value);
      const a = (before.props as Props).children ?? before;
      const b = (after.props as Props).children ?? after;
      expect((a.type as unknown as { compare(a: unknown, b: unknown): boolean }).compare(a.props, b.props)).toBe(true);
    }
  });
}
