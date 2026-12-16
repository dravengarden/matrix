import { RenameLabel, renameSlot, renameSlotSx, sidebarRenameSlot } from "../rename/renameSlots";
import { cssTint, tokenVar } from "../ui/themes/variables";
import {
  ChevronRight,
  ExpandMore,
  FolderOutlined,
  MoreVert,
  OpenInNewOutlined,
  UnfoldLess,
  UnfoldMore,
} from "@mui/icons-material";
import {
  Box,
  Chip,
  CircularProgress,
  IconButton,
  Stack,
  type Theme,
  Typography,
} from "@mui/material";
import type React from "react";
import { memo, Suspense } from "react";
import { HintTooltip } from "../HintTooltip";
import { DelayedNetworkProgress } from "../NetworkActionFeedback";
import type { SessionMeta } from "../protocol";
import { ReliableListItemButton } from "../ReliableListItemButton";
import type { SessionChildOverflowRow, SessionChildRow } from "../sessionTree";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../ui/tokens/designTokens";
import type { summarizeSessionChildren } from "./sessionChildGroups";
import { prefetchSessionRowTail } from "./sessionListActions";
import { sameSessionRowFacts, rowActionsSuppressed } from "./sessionListRowFacts";
import type { SessionListRowsContext } from "./SessionListRows";
import {
  SIDEBAR_CHILD_PEEK_WRAP_QUERY,
  sidebarSortableMemoKey,
  sidebarSortableStyle,
} from "./sessionListRowStyles";
import { DesktopSessionShortcut } from "./SessionListTopBar";
import { DesktopSessionChildFold } from "./DesktopSessionChildFold";
import { DesktopRowProviderIcon, SidebarActionsSuppressed } from "./DesktopSidebarRowChrome";
import { DesktopChildPeekDock } from "./SidebarSessionPeekCard";
import { ChildLeadingGlyph, DesktopChildLeadingGlyph } from "./SessionChildGlyphs";

const MONO = "ui-monospace, SFMono-Regular, Menlo, monospace";

export type SessionChildSummary = ReturnType<typeof summarizeSessionChildren>;

export function SessionChildFoldBadge({
  parentId,
  summary,
  expanded,
  desktop,
  onToggle,
}: {
  parentId: string;
  summary: SessionChildSummary;
  expanded: boolean;
  desktop: boolean;
  onToggle: (parentId: string) => void;
}): React.JSX.Element | null {
  const total = summary.tasks + summary.forks;
  if (total === 0) return null;
  const tone = summary.attention > 0 ? "warning" : summary.active > 0 ? "active" : "idle";
  const label = `${expanded ? "Collapse" : "Expand"} ${String(total)} linked ${total === 1 ? "session" : "sessions"}`;
  const trigger = (event: React.SyntheticEvent): void => {
    event.preventDefault();
    event.stopPropagation();
    onToggle(parentId);
  };
  if (desktop)
    return (
      <DesktopSessionChildFold
        parentId={parentId}
        summary={summary}
        expanded={expanded}
        tone={tone}
        label={label}
        trigger={trigger}
      />
    );
  return (
    <Box
      component="span"
      role="button"
      tabIndex={0}
      data-session-child-fold={parentId}
      data-session-child-fold-tone={tone}
      aria-expanded={expanded}
      aria-label={label}
      onPointerDown={(event): void => {
        event.stopPropagation();
      }}
      onClick={trigger}
      onKeyDown={(event): void => {
        if (event.key === "Enter" || event.key === " ") trigger(event);
      }}
      sx={(theme: Theme) => {
        const dark = theme.palette.mode === "dark";
        const palette =
          tone === "warning"
            ? {
                color: theme.palette.warning.main,
                bgcolor: cssTint(tokenVar("status.warning.solid"), dark ? 0.2 : 0.12),
                borderColor: cssTint(tokenVar("status.warning.solid"), dark ? 0.45 : 0.35),
              }
            : tone === "active"
              ? {
                  color: theme.palette.primary.main,
                  bgcolor: cssTint(tokenVar("accent.solid"), dark ? 0.18 : 0.1),
                  borderColor: cssTint(tokenVar("accent.solid"), dark ? 0.42 : 0.3),
                }
              : {
                  color: theme.palette.text.secondary,
                  bgcolor: theme.palette.action.hover,
                  borderColor: theme.palette.divider,
                };
        return {
          display: "inline-flex",
          alignItems: "center",
          gap: desktop ? uiSize(3) : "3px",
          px: desktop ? uiSize(5) : "6px",
          height: desktop ? uiSize(18) : `max(22px, ${glyphSize(22)})`,
          borderRadius: `${UI_RADIUS.inset}px`,
          border: "1px solid",
          fontFamily: MONO,
          fontSize: desktop ? UI_TYPE.xs : "0.7rem",
          fontWeight: UI_WEIGHT.strong,
          lineHeight: 1,
          flexShrink: 0,
          cursor: "pointer",
          userSelect: "none",
          whiteSpace: "nowrap",
          touchAction: "manipulation",
          ...palette,
          "&:hover": {
            bgcolor:
              tone === "warning"
                ? cssTint(tokenVar("status.warning.solid"), dark ? 0.28 : 0.18)
                : tone === "active"
                  ? cssTint(tokenVar("accent.solid"), dark ? 0.26 : 0.16)
                  : theme.palette.action.selected,
          },
          "&:focus-visible": {
            outline: `2px solid ${theme.palette.primary.main}`,
            outlineOffset: 1,
          },
        };
      }}
    >
      {summary.tasks > 0 && (
        <Box component="span" sx={{ display: "inline-flex", alignItems: "center", gap: "2px" }}>
          {summary.active > 0 && (
            <CircularProgress
              data-session-child-fold-spinner="true"
              size={desktopSize(9)}
              thickness={6}
              disableShrink
              color="inherit"
              aria-hidden
              sx={{ flexShrink: 0 }}
            />
          )}
          <span>↳ {summary.tasks}</span>
        </Box>
      )}
      {summary.forks > 0 && (
        <Box component="span" sx={{ display: "inline-flex", alignItems: "center" }}>
          ⑂ {summary.forks}
        </Box>
      )}
      {expanded ? (
        <ExpandMore sx={{ fontSize: "0.875rem", ml: "-1px" }} />
      ) : (
        <ChevronRight sx={{ fontSize: "0.875rem", ml: "-1px" }} />
      )}
    </Box>
  );
}

function showTaskIdCue(title: string, taskId: string | undefined): boolean {
  const trimmed = taskId?.trim();
  if (!trimmed) return false;
  return !title.toLowerCase().includes(trimmed.toLowerCase());
}

function buildChildRowSx({
  row,
  ctx,
  deleting,
  pulse,
}: {
  row: SessionChildRow;
  ctx: SessionListRowsContext;
  deleting: boolean;
  pulse: unknown;
}): Record<string, unknown> {
  const { desktop, styles } = ctx;
  if (desktop)
    return {
      ...styles.flushRowSx,
      ...styles.rowIndentSx(row.depth, 6, 6),
      minHeight: uiSize(26),
      py: uiSize(3),
      pr: uiSize(6),
      gap: uiSize(4),
      containerType: "inline-size",
      containerName: "sidebar-child-row",
      // At large scale/narrow width the Peek slot gets its own meta lane.
      // Keep child identity and the existing Detach target on the first line.
      flexWrap: "wrap",
      "& > [data-sidebar-peek-host]": {
        [SIDEBAR_CHILD_PEEK_WRAP_QUERY]: {
          flexBasis: "100%",
        },
      },
      fontSize: UI_TYPE.base,
      borderRadius: `${UI_RADIUS.tail}px`,
      ...(deleting && { pointerEvents: "none", opacity: 0.55 }),
      ...(pulse as Record<string, unknown> | undefined),
    };
  return {
    ...styles.flushRowSx,
    ...styles.treeGuideSx(row.depth),
    ...styles.rowIndentSx(row.depth, 10, 8),
    minHeight: 40,
    py: 0.5,
    pr: styles.ROW_END_PR,
    gap: 0.75,
    "@media (pointer: fine) and (hover: hover)": {
      ...(styles.rowIndentSx(row.depth, 10, 8)[
        "@media (pointer: fine) and (hover: hover)"
      ] as Record<string, unknown>),
      pr: 0,
      py: 0.125,
      minHeight: 28,
    },
    ...(deleting && { pointerEvents: "none", opacity: 0.55 }),
    ...(pulse as Record<string, unknown> | undefined),
  };
}

function ChildRowTrailingControls({
  row,
  ctx,
  deleting,
  menuOpen,
}: {
  row: SessionChildRow;
  ctx: SessionListRowsContext;
  deleting: boolean;
  menuOpen: boolean;
}): React.JSX.Element {
  const s = row.session;
  const { desktop } = ctx;
  return (
    <>
      {desktop && !deleting && (
        <HintTooltip
          title="Detach to top-level"
          placement="right"
          enterDelay={500}
          enterNextDelay={500}
        >
          <IconButton
            disableRipple={desktop}
            data-session-child-detach={s.id}
            data-rename-yield=""
            data-desktop-claims="Enter"
            aria-label={`Detach ${s.title} to top-level`}
            onPointerDown={(event): void => {
              event.stopPropagation();
            }}
            onClick={(event): void => {
              event.stopPropagation();
              ctx.detachChildSession(s.id);
            }}
            sx={{
              width: uiSize(18),
              height: uiSize(18),
              padding: 0,
              "& .MuiSvgIcon-root": { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm },
              flexShrink: 0,
              borderRadius: `${UI_RADIUS.tail}px`,
              color: tokenVar("text.muted"),
              "&:hover": { bgcolor: tokenVar("accent.bg"), color: tokenVar("accent.solid") },
            }}
          >
            <OpenInNewOutlined
              sx={{ fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm }}
            />
          </IconButton>
        </HintTooltip>
      )}
      <HintTooltip
        title={desktop && !deleting ? "More actions" : ""}
        detail={desktop ? "M move to · R rename" : "M move to · I rename"}
        shortcut="S"
        placement="right"
        enterDelay={600}
        enterNextDelay={600}
      >
        <IconButton
          disableRipple={desktop}
          className="matrix-session-actions"
          data-rename-yield={desktop ? "" : undefined}
          data-desktop-claims={desktop ? "Enter" : undefined}
          data-desktop-session-more={desktop ? "true" : undefined}
          aria-label={deleting ? `Deleting ${s.title}` : `row actions ${s.id}`}
          aria-haspopup={desktop ? "menu" : undefined}
          aria-expanded={desktop ? menuOpen : undefined}
          disabled={deleting}
          data-menu-open={menuOpen ? "true" : undefined}
          onPointerDown={(event): void => {
            event.stopPropagation();
          }}
          onClick={(event): void => {
            event.stopPropagation();
            if (deleting) return;
            if (desktop) {
              event.currentTarget.closest<HTMLElement>("[data-desktop-item]")?.focus({
                preventScroll: true,
              });
            }
            ctx.setMenuAnchor({ row: s, el: event.currentTarget });
          }}
          sx={{
            width: desktop ? uiSize(18) : desktopSize(36),
            height: desktop ? uiSize(18) : desktopSize(36),
            flexShrink: 0,
            position: "relative",
            // Retain the explicit detach target and the S row command when
            // large type leaves insufficient space for a second button.
            ...(desktop &&
              !deleting && {
                "@container sidebar-child-row (max-width: calc(10em + 8px))": { display: "none" },
              }),
          }}
        >
          {deleting ? (
            <DelayedNetworkProgress size={desktop ? uiSize(13.5) : desktopSize(16)} />
          ) : (
            <MoreVert
              sx={
                desktop
                  ? { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm }
                  : { fontSize: "1.25rem" }
              }
            />
          )}
        </IconButton>
      </HintTooltip>
    </>
  );
}

type ChildProps = { row: SessionChildRow; ctx: SessionListRowsContext };

function childFacts({ row, ctx }: ChildProps) {
  const s = row.session;
  const pulse = ctx.fold.pulseSx(s.id);
  return [
    s, s.id === ctx.activeId, ctx.deletingSessionIds.has(s.id), row.relation,
    // The child glyph reads status directly, unlike the subscribed root glyph.
    row.needsAttention, ctx.desktop, s.status, row.depth, row.parentId, ctx.styles,
    ctx.desktop ? ctx.accounts : undefined, ctx.desktop && ctx.handedOff.has(s.id),
    sidebarSortableMemoKey(ctx.sortable, s.id, ctx.desktop), ctx.menuAnchor?.row.id === s.id,
    ctx.mobileDrawer, (pulse as { animation?: string } | undefined)?.animation,
    ctx.pinned, rowActionsSuppressed(ctx), undefined,
  ];
}

export const SessionListChildRow = memo(function SessionListChildRow({ row, ctx }: ChildProps) {
  const s = row.session;
  const { desktop, activeId } = ctx;
  const deleting = ctx.deletingSessionIds.has(s.id) || s.closing === true;
  const menuOpen = ctx.menuAnchor?.row.id === s.id;
  const pulse = ctx.fold.pulseSx(s.id);
  const selected = s.id === activeId;
  const taskIdCue = showTaskIdCue(s.title, s.delegation_task_id)
    ? s.delegation_task_id?.trim()
    : undefined;
  return (
    <SidebarActionsSuppressed.Provider value={rowActionsSuppressed(ctx)}>
      <ReliableListItemButton
        disableRipple={desktop}
        key={s.id}
        data-haptic="selection"
        data-desktop-item={s.id}
        data-desktop-session-row={desktop ? "true" : undefined}
        data-desktop-pin-active={desktop && ctx.pinned ? "true" : undefined}
        data-desktop-current={desktop && selected ? "true" : undefined}
        data-session-child-row={s.id}
        data-session-child-parent={row.parentId}
        data-session-parent-id={desktop ? row.parentId : undefined}
        data-session-child-relation={row.relation}
        data-session-child-attention={row.needsAttention ? "true" : undefined}
        data-session-deleting={deleting ? "true" : undefined}
        aria-busy={deleting || undefined}
        aria-disabled={deleting || undefined}
        ref={ctx.sortable.registerItem(s.id)}
        style={sidebarSortableStyle(ctx.sortable, s.id, desktop)}
        selected={selected}
        onPointerEnter={
          desktop
            ? (event): void => {
                if (
                  ctx.scrollingRef.current ||
                  event.pointerType !== "mouse" ||
                  s.id === ctx.rowLive.current.activeId
                ) {
                  return;
                }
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
          if (deleting) return;
          ctx.setPinned(false);
          ctx.rowLive.current.onPick(s.id);
        }}
        sx={buildChildRowSx({ row, ctx, deleting, pulse })}
      >
        <ChildRowBody desktop={desktop}>
          <ChildRowTitle row={row} desktop={desktop} selected={selected} taskIdCue={taskIdCue} />
          <ChildRowTrailingControls row={row} ctx={ctx} deleting={deleting} menuOpen={menuOpen} />
        </ChildRowBody>
        {desktop && !deleting && (
          <DesktopChildPeekDock
            session={s}
            active={selected}
            accounts={ctx.accounts}
            handedOff={ctx.handedOff.has(s.id)}
          />
        )}
      </ReliableListItemButton>
    </SidebarActionsSuppressed.Provider>
  );
}, (prev, next) => sameSessionRowFacts(childFacts(prev), childFacts(next)));

function ChildRowBody({ desktop, children }: { desktop: boolean; children: React.ReactNode }) {
  return desktop ? (
    <Box sx={{ flex: "1 1 0", minWidth: 0, display: "flex", alignItems: "center", gap: uiSize(4) }}>
      {children}
    </Box>
  ) : (
    <>{children}</>
  );
}

function ChildRowTitle({
  row,
  desktop,
  selected,
  taskIdCue,
}: {
  row: SessionChildRow;
  desktop: boolean;
  selected: boolean;
  taskIdCue: string | undefined;
}) {
  const s = row.session;
  const title = (
    <Typography
      data-desktop-row-title={desktop ? true : undefined}
      {...(desktop ? sidebarRenameSlot(s.id) : renameSlot(s.id, "sidebar"))}
      variant="body2"
      noWrap
      sx={{
        ...renameSlotSx,
        flex: 1,
        minWidth: 0,
        fontSize: desktop ? UI_TYPE.sm : "0.875rem",
        fontWeight: desktop
          ? selected
            ? UI_WEIGHT.strong
            : UI_WEIGHT.medium
          : selected
            ? 600
            : 450,
        color: selected || row.needsAttention ? "text.primary" : "text.secondary",
      }}
    >
      <RenameLabel>{s.title}</RenameLabel>
    </Typography>
  );
  return (
    <Stack
      direction="row"
      alignItems="center"
      spacing={desktop ? 0 : 0.625}
      sx={{ flex: 1, minWidth: 0, ...(desktop && { gap: uiSize(4), overflow: "hidden" }) }}
    >
      {desktop ? <DesktopChildLeadingGlyph row={row} /> : <ChildLeadingGlyph row={row} />}
      {desktop && <DesktopRowProviderIcon session={s} size={13.5} />}
      {taskIdCue && (
        <Box
          component="span"
          data-session-child-task-id={taskIdCue}
          data-rename-yield={desktop ? "" : undefined}
          sx={{
            fontFamily: desktop ? UI_FONT_FAMILY.mono : MONO,
            fontSize: desktop ? UI_TYPE.xs : "0.6875rem",
            fontWeight: 650,
            color: "text.secondary",
            flexShrink: 0,
            ...(desktop && {
              "@container sidebar-child-row (max-width: calc(10em + 8px))": { display: "none" },
            }),
          }}
        >
          {taskIdCue}
        </Box>
      )}
      {desktop ? (
        <HintTooltip
          title={s.title}
          detail={taskIdCue ? `Task ${taskIdCue}` : undefined}
          placement="right"
          enterDelay={500}
        >
          {title}
        </HintTooltip>
      ) : (
        title
      )}
      {!desktop &&
        row.relation === "forked" &&
        (row.needsAttention || s.status === "busy" || s.status === "starting") && (
          <Box
            component="span"
            aria-hidden
            sx={{
              fontFamily: MONO,
              fontSize: "0.6875rem",
              color: "text.secondary",
              flexShrink: 0,
            }}
          >
            ⑂
          </Box>
        )}
    </Stack>
  );
}

type OverflowProps = {
  row: SessionChildOverflowRow;
  rowKey: string;
  ctx: SessionListRowsContext;
};

function overflowFacts({ row, rowKey, ctx }: OverflowProps) {
  return [
    undefined, rowKey, row.parentId, row.hiddenCount, row.expandedAll, ctx.desktop,
    row.depth, ctx.styles, ctx.toggleChildShowAll,
    sidebarSortableMemoKey(ctx.sortable, rowKey, ctx.desktop), undefined,
  ];
}

export const SessionListChildOverflowRow = memo(function SessionListChildOverflowRow({
  row, rowKey, ctx,
}: OverflowProps) {
  const { desktop, styles } = ctx;
  const showFewer = row.expandedAll && row.hiddenCount === 0;
  const label = showFewer ? "Show fewer" : `Show ${String(row.hiddenCount)} more`;
  return (
    <ReliableListItemButton
      disableRipple={desktop}
      key={rowKey}
      data-haptic="selection"
      data-desktop-item={rowKey}
      data-session-child-overflow={row.parentId}
      data-expanded-all={row.expandedAll ? "true" : "false"}
      ref={ctx.sortable.registerItem(rowKey)}
      style={ctx.sortable.itemStyle(rowKey)}
      onActivate={(): void => ctx.toggleChildShowAll(row.parentId)}
      sx={{
        ...styles.flushRowSx,
        ...styles.treeGuideSx(row.depth),
        ...styles.rowIndentSx(row.depth, desktop ? 6 : 10, desktop ? 6 : 8),
        minHeight: desktop ? uiSize(24) : 36,
        py: desktop ? uiSize(3) : 0.25,
        pr: styles.ROW_END_PR,
        gap: desktop ? uiSize(4) : 0.5,
        color: "text.secondary",
        "@media (pointer: fine) and (hover: hover)": {
          ...(styles.rowIndentSx(row.depth, desktop ? 6 : 10, desktop ? 6 : 8)[
            "@media (pointer: fine) and (hover: hover)"
          ] as Record<string, unknown>),
          pr: desktop ? uiSize(6) : 0,
          py: desktop ? uiSize(3) : 0.125,
          minHeight: desktop ? uiSize(24) : 24,
        },
      }}
    >
      {showFewer ? (
        <UnfoldLess sx={{ fontSize: "0.875rem", flexShrink: 0 }} />
      ) : (
        <UnfoldMore sx={{ fontSize: "0.875rem", flexShrink: 0 }} />
      )}
      <Typography
        variant="caption"
        noWrap
        sx={{ fontWeight: 550, ...(desktop && { fontSize: UI_TYPE.sm }) }}
      >
        {label}
      </Typography>
    </ReliableListItemButton>
  );
}, (prev, next) => sameSessionRowFacts(overflowFacts(prev), overflowFacts(next)));

export function SessionRowTrailingControls({
  s,
  ctx,
  deleting,
  jumpLabel,
  childSummary,
  childrenExpanded,
}: {
  s: SessionMeta;
  ctx: SessionListRowsContext;
  deleting: boolean;
  jumpLabel: string | undefined;
  childSummary: SessionChildSummary | undefined;
  childrenExpanded: boolean;
}): React.JSX.Element {
  const { desktop, sortable } = ctx;
  return (
    <>
      {sortable.drag?.id === s.id && (
        <Chip
          size="small"
          color="primary"
          icon={
            ctx.dropFolderName ? (
              <FolderOutlined sx={{ fontSize: "0.95rem !important" }} />
            ) : undefined
          }
          label={ctx.dropFolderName ?? "Global · top level"}
          data-session-drop-destination
          sx={{
            position: "absolute",
            top: -10,
            right: 48,
            zIndex: 1,
            boxShadow: 2,
            pointerEvents: "none",
            maxWidth: "9rem",
            height: "1.5rem",
            fontSize: "0.75rem",
            fontWeight: 650,
            "& .MuiChip-label": { overflow: "hidden", textOverflow: "ellipsis" },
          }}
        />
      )}
      {!desktop && childSummary && (
        <SessionChildFoldBadge
          parentId={s.id}
          summary={childSummary}
          expanded={childrenExpanded}
          desktop={desktop}
          onToggle={ctx.toggleChildExpanded}
        />
      )}
      {jumpLabel && (
        <Suspense fallback={null}>
          <DesktopSessionShortcut label={jumpLabel} />
        </Suspense>
      )}
      {!desktop && (
        <HintTooltip
          title={desktop && !deleting ? "Actions" : ""}
          detail="M move to · I rename"
          shortcut="S"
          placement="left"
          enterDelay={600}
          enterNextDelay={600}
        >
          <IconButton
            disableRipple={desktop}
            className="matrix-session-actions"
            aria-label={deleting ? `Deleting ${s.title}` : `row actions ${s.id}`}
            disabled={deleting}
            data-menu-open={ctx.menuAnchor?.row.id === s.id ? "true" : undefined}
            onClick={(e): void => {
              e.stopPropagation();
              if (deleting) return;
              ctx.setMenuAnchor({ row: s, el: e.currentTarget });
            }}
            sx={{
              ml: 0.5,
              width: desktopSize(44),
              height: desktopSize(44),
              flexShrink: 0,
              position: "relative",
            }}
          >
            {deleting ? (
              <DelayedNetworkProgress size={desktopSize(18)} />
            ) : (
              <MoreVert sx={{ fontSize: "1.5rem" }} />
            )}
          </IconButton>
        </HintTooltip>
      )}
    </>
  );
}
