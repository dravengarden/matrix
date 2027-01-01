import type { SidebarView } from "./sidebar/sidebarViews";
import { pinnedDocKey } from "../pinnedDocs/model";
import { UI_RADIUS, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import {
  uiFocusControlChromeSx,
  uiFocusItemSx,
  uiFocusSurfaceSx,
  uiFocusTransition,
} from "../ui/primitives/focusStyles";
import { cssTint, tokenVar } from "../ui/themes/variables";
import { ScrollEdges } from "@cowboy/app-shell";
import {
  Add,
  FolderOpenOutlined,
  FolderOutlined,
  KeyboardDoubleArrowRight,
  ListAltOutlined,
} from "@mui/icons-material";
import {
  Box,
  ButtonBase,
  Divider,
  ListSubheader,
  Menu,
  MenuItem,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import { useRef, useState } from "react";
import type { SessionMeta } from "../protocol";
import { ProviderIcon } from "../ProviderIcon";
import { ShortcutKeycap } from "../ShortcutKeycap";
import { desktopSize } from "../surface/desktopSize";
import { DesktopShortcut } from "./commands/DesktopKeycap";
import { shortcutKey } from "./commands/imeShortcut";
import { DESKTOP_SHORTCUTS } from "./commands/workspaceShortcuts";
import {
  DESKTOP_INSET_RADIUS,
  DESKTOP_TOP_STRIP_HEIGHT,
} from "./DesktopEmbeddedControl";
import { useDesktopWorkspace } from "./DesktopWorkspaceController";
import type { RailGroup } from "./sessionsRailGroups";

/** Collapsed Sessions holds top-level folder tiles; a little wider than an edge strip. */
export const DESKTOP_SESSIONS_RAIL_WIDTH = 56;

export function activitySummary(group: RailGroup): string {
  const parts = [
    group.activity.working > 0 ? `${String(group.activity.working)} working` : null,
    group.activity.attention > 0
      ? `${String(group.activity.attention)} ${group.activity.attention === 1 ? "needs" : "need"} attention`
      : null,
    group.activity.live > 0 ? `${String(group.activity.live)} ready` : null,
    `${String(group.sessionCount)} ${group.sessionCount === 1 ? "item" : "items"}`,
  ];
  return parts.filter(Boolean).join(" · ");
}

function GroupBadge({ group }: { group: RailGroup }): React.JSX.Element | null {
  const { attention, working } = group.activity;
  const count = attention > 0 ? attention : working;
  if (count === 0) return null;
  return (
    <Box
      component="span"
      aria-hidden
      sx={{
        position: "absolute",
        top: -6,
        right: -9,
        minWidth: desktopSize(15),
        height: desktopSize(15),
        px: "3px",
        display: "grid",
        placeItems: "center",
        borderRadius: 99,
        fontSize: desktopSize(9.5),
        fontWeight: UI_WEIGHT.overline,
        lineHeight: 1,
        fontVariantNumeric: "tabular-nums",
        color: "common.white",
        bgcolor: attention > 0 ? "warning.main" : "success.main",
        boxShadow: (theme) => `0 0 0 2px ${theme.palette.background.default}`,
      }}
    >
      {count > 9 ? "9+" : count}
    </Box>
  );
}

function RailGroupButton({
  group,
  open,
  onOpen,
}: {
  group: RailGroup;
  open: boolean;
  onOpen: (anchor: HTMLElement) => void;
}): React.JSX.Element {
  const Icon =
    group.kind === "folder"
      ? open
        ? FolderOpenOutlined
        : FolderOutlined
      : ListAltOutlined;
  return (
    <Tooltip
      title={open ? "" : `${group.name} · ${activitySummary(group)}`}
      placement="right"
      enterDelay={300}
    >
      <ButtonBase
        data-desktop-rail-group={group.id}
        data-desktop-item={group.id}
        data-desktop-current={group.current ? "true" : undefined}
        aria-label={`${group.name}: ${activitySummary(group)}`}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-current={group.current ? "true" : undefined}
        onMouseDown={(event): void => event.preventDefault()}
        onClick={(event): void => onOpen(event.currentTarget)}
        sx={{
          position: "relative",
          width: "100%",
          minWidth: 0,
          minHeight: desktopSize(50),
          py: 0.5,
          flexShrink: 0,
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          gap: "3px",
          borderRadius: `${DESKTOP_INSET_RADIUS + 2}px`,
          color: group.current ? "primary.main" : "text.secondary",
          bgcolor: open || group.current ? "action.selected" : "transparent",
          transition: uiFocusTransition("background-color", "color"),
          "&:hover": {
            bgcolor: open ? "action.selected" : "action.hover",
            color: "text.primary",
          },
          "&.Mui-focusVisible, &:focus-visible": {
            ...uiFocusItemSx(true),
            bgcolor: open ? "action.selected" : "action.hover",
          },
        }}
      >
        <Box component="span" sx={{ position: "relative", display: "inline-flex" }}>
          <Icon sx={{ fontSize: desktopSize(22) }} />
          <GroupBadge group={group} />
        </Box>
        <Typography
          component="span"
          sx={{
            width: "100%",
            textAlign: "center",
            fontSize: desktopSize(10.5),
            lineHeight: 1.15,
            fontWeight: group.current ? UI_WEIGHT.strong : UI_WEIGHT.medium,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {group.name}
        </Typography>
      </ButtonBase>
    </Tooltip>
  );
}

function handleRailMenuKeyDown(
  event: React.KeyboardEvent<HTMLElement>,
  onClose: (back: boolean) => void,
): void {
  if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
  const physical = shortcutKey(event.nativeEvent);
  if (physical === null) return;
  const key = physical.length === 1 ? physical.toLowerCase() : physical;
  if (!["j", "k", "h", "l"].includes(key)) return;
  event.preventDefault();
  event.stopPropagation();
  if (key === "h") {
    onClose(true);
    return;
  }
  const items = [
    ...event.currentTarget.querySelectorAll<HTMLElement>(
      "[role='menuitem']:not([aria-disabled='true'])",
    ),
  ];
  const current = items.indexOf(document.activeElement as HTMLElement);
  if (key === "l") {
    items[current]?.click();
    return;
  }
  const next =
    key === "j"
      ? Math.min(items.length - 1, current + 1)
      : Math.max(0, current < 0 ? 0 : current - 1);
  items[next]?.focus();
}

function renderRailGroupSections({
  group,
  activeId,
  onPick,
  onClose,
  renderStatus,
}: {
  group: RailGroup;
  activeId: string | null;
  onPick: (id: string) => void;
  onClose: (back: boolean) => void;
  renderStatus: (session: SessionMeta) => React.ReactNode;
}): React.ReactNode[] {
  return group.sections.flatMap((section) => {
    const items: React.ReactNode[] = [];
    const indent = section.title ? section.depth + 1 : section.depth;
    if (section.title) {
      items.push(
        <ListSubheader
          key={`heading:${section.folder ?? ""}`}
          disableSticky
          sx={{
            display: "flex",
            alignItems: "center",
            gap: 0.75,
            lineHeight: 2.2,
            pl: 2 + section.depth * 1.5,
            bgcolor: "transparent",
            fontSize: desktopSize(12),
            fontWeight: UI_WEIGHT.strong,
          }}
        >
          <FolderOutlined sx={{ fontSize: desktopSize(15) }} />
          {section.title}
        </ListSubheader>,
      );
    }
    for (const session of section.sessions) {
      items.push(
        <MenuItem
          key={session.id}
          selected={session.id === activeId}
          data-desktop-rail-session={session.id}
          onClick={(): void => {
            onPick(session.id);
            onClose(false);
          }}
          sx={{
            gap: 1,
            minHeight: desktopSize(36),
            pl: 2 + indent * 1.5,
            "&.Mui-selected": {
              bgcolor: cssTint(tokenVar("accent.solid"), 0.13),
              color: "primary.main",
              "& .MuiTypography-root": { fontWeight: UI_WEIGHT.strong },
            },
          }}
        >
          <Box
            component="span"
            sx={{
              width: uiSize(12),
              display: "inline-flex",
              justifyContent: "center",
              flexShrink: 0,
            }}
          >
            {renderStatus(session)}
          </Box>
          <ProviderIcon
            provider={session.provider}
            providerVersion={session.provider_version}
            providerDigest={session.provider_generation_digest}
            sx={{
              fontSize: desktopSize(16),
              width: desktopSize(16),
              height: desktopSize(16),
              flexShrink: 0,
            }}
          />
          <Typography variant="body2" noWrap sx={{ flex: 1, minWidth: 0 }}>
            {session.title}
          </Typography>
        </MenuItem>,
      );
    }
    for (const draft of section.drafts ?? []) {
      items.push(
        <MenuItem
          key={`draft:${draft.id}`}
          selected={`draft:${draft.id}` === activeId}
          data-desktop-rail-draft={draft.id}
          onClick={() => {
            onPick(`draft:${draft.id}`);
            onClose(false);
          }}
          sx={{ gap: 1, minHeight: 36, pl: 2 + indent * 1.5 }}
        >
          <Typography component="span" aria-hidden>
            ▤
          </Typography>
          <Typography variant="body2" noWrap sx={{ flex: 1 }}>
            {draft.title}
          </Typography>
          <Typography variant="caption" color="text.secondary">
            Draft
          </Typography>
        </MenuItem>,
      );
    }
    for (const doc of section.pinnedDocs ?? []) {
      items.push(<MenuItem key={pinnedDocKey(doc.id)} selected={pinnedDocKey(doc.id) === activeId}
        data-desktop-rail-pinned-doc={doc.id} onClick={() => { onPick(pinnedDocKey(doc.id)); onClose(false); }}
        sx={{ gap: 1, minHeight: 36, pl: 2 + indent * 1.5 }}>
        <Typography component="span" aria-hidden>▤</Typography>
        <Typography variant="body2" noWrap sx={{ flex: 1 }}>{doc.title}</Typography>
        <Typography variant="caption" color="text.secondary">Review</Typography>
      </MenuItem>);
    }
    return items;
  });
}

function RailGroupMenu({
  group,
  anchor,
  activeId,
  onClose,
  onExited,
  onPick,
  onShowAll,
  renderStatus,
}: {
  group: RailGroup | null;
  anchor: HTMLElement | null;
  activeId: string | null;
  onClose: (back: boolean) => void;
  onExited: () => void;
  onPick: (id: string) => void;
  onShowAll: () => void;
  renderStatus: (session: SessionMeta) => React.ReactNode;
}): React.JSX.Element {
  const empty =
    !group ||
    group.sections.every(
      (section) => section.sessions.length === 0 && !section.drafts?.length && !section.pinnedDocs?.length,
    );
  return (
    <Menu
      open={group !== null && anchor !== null}
      anchorEl={anchor}
      onClose={(_event, reason): void => onClose(reason === "escapeKeyDown")}
      anchorOrigin={{ vertical: "top", horizontal: "right" }}
      transformOrigin={{ vertical: "top", horizontal: "left" }}
      marginThreshold={8}
      slotProps={{
        transition: { onExited },
        paper: {
          "data-desktop-rail-menu": group?.id ?? "",
          sx: {
            ml: 0.75,
            minWidth: 260,
            maxWidth: 360,
            maxHeight: "75vh",
            borderRadius: `${UI_RADIUS.panel}px`,
            bgcolor: tokenVar("surface.panel"),
            ...uiFocusSurfaceSx(),
            "& .MuiMenuItem-root": {
              ...uiFocusItemSx(true, false),
              "&:focus": {
                ...uiFocusItemSx(true),
                bgcolor: tokenVar("accent.bg"),
              },
            },
          },
        } as Record<string, unknown>,
        list: {
          dense: true,
          // The shared Desktop aliases retain this rail's clamped cursor.
          disableListWrap: true,
          onKeyDownCapture: (event: React.KeyboardEvent<HTMLElement>) =>
            handleRailMenuKeyDown(event, onClose),
        },
      }}
    >
      {group && (
        <Box sx={{ px: 2, pt: 0.75, pb: 0.75 }}>
          <Typography variant="subtitle2" fontWeight={UI_WEIGHT.heading} noWrap>
            {group.name}
          </Typography>
          <Typography variant="caption" color="text.secondary" noWrap display="block">
            {activitySummary(group)}
          </Typography>
        </Box>
      )}
      {group && <Divider sx={{ mb: 0.5 }} />}
      {group &&
        renderRailGroupSections({ group, activeId, onPick, onClose, renderStatus })}
      {group && empty && (
        <MenuItem disabled sx={{ fontStyle: "italic", fontSize: desktopSize(13) }}>
          No items in this folder
        </MenuItem>
      )}
      {group && <Divider sx={{ my: 0.5 }} />}
      {group && (
        <MenuItem
          onClick={(): void => {
            onClose(false);
            onShowAll();
          }}
          sx={{ gap: 1, minHeight: 34, color: "text.secondary", fontSize: desktopSize(13) }}
        >
          <KeyboardDoubleArrowRight sx={{ fontSize: desktopSize(16) }} />
          <Box component="span" sx={{ flex: 1 }}>
            Show all sessions
          </Box>
          <DesktopShortcut shortcut={DESKTOP_SHORTCUTS.toggleSessions} compact quiet />
        </MenuItem>
      )}
      {group && (
        <Box
          aria-hidden
          sx={{
            display: "flex",
            alignItems: "center",
            gap: 0.5,
            px: 2,
            pt: 0.5,
            pb: 0.75,
            fontSize: desktopSize(11),
            color: "text.disabled",
          }}
        >
          <ShortcutKeycap keyLabel="J/K" variant="modal" />
          <span>move</span>
          <ShortcutKeycap keyLabel="Enter" variant="modal" sx={{ ml: 0.75 }} />
          <span>open</span>
          <ShortcutKeycap keyLabel="H" variant="modal" sx={{ ml: 0.75 }} />
          <span>back</span>
        </Box>
      )}
    </Menu>
  );
}

function RailNewSessionButton({ onNew }: { onNew: () => void }): React.JSX.Element {
  return (
    <Tooltip
      placement="right"
      enterDelay={250}
      title={
        <Stack direction="row" alignItems="center" spacing={0.75}>
          <span>New Session</span>
          <DesktopShortcut shortcut={DESKTOP_SHORTCUTS.newSession} compact />
        </Stack>
      }
    >
      <ButtonBase
        aria-label="New Session"
        aria-keyshortcuts={DESKTOP_SHORTCUTS.newSession}
        onMouseDown={(event): void => event.preventDefault()}
        onClick={onNew}
        sx={{
          width: desktopSize(36),
          height: desktopSize(36),
          flexShrink: 0,
          borderRadius: `${DESKTOP_INSET_RADIUS + 2}px`,
          color: "text.secondary",
          "&:hover": { color: "primary.main", bgcolor: "action.hover" },
          ...uiFocusControlChromeSx(true),
        }}
      >
        <Add sx={{ fontSize: desktopSize(22) }} />
      </ButtonBase>
    </Tooltip>
  );
}

export interface DesktopSessionsRailViewProps {
  groups: readonly RailGroup[];
  activeId: string | null;
  allowNewSession: boolean;
  onPick: (id: string) => void;
  onNew: () => void;
  onExpand: () => void;
  expandButton: React.ReactNode;
  renderStatus: (session: SessionMeta) => React.ReactNode;
  footer?: React.ReactNode;
  /** Restore Workspace view when expanding from a folder tile. */
  onViewChange?: (view: SidebarView) => void;
}

/** Pure presentational collapsed Sessions rail for production and stories. */
export function DesktopSessionsRailView({
  groups,
  activeId,
  allowNewSession,
  onPick,
  onNew,
  onExpand,
  expandButton,
  renderStatus,
  footer,
  onViewChange,
}: DesktopSessionsRailViewProps): React.JSX.Element {
  const [menu, setMenu] = useState<{ id: string; anchor: HTMLElement } | null>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  const openGroup = menu
    ? (groups.find((group) => group.id === menu.id) ?? null)
    : null;
  return (
    <Box
      component="nav"
      aria-label="Sessions (collapsed)"
      data-desktop-sessions-rail
      data-desktop-pane="sessions"
      sx={{
        width: DESKTOP_SESSIONS_RAIL_WIDTH,
        overflow: "clip",
        flexShrink: 0,
        height: "100%",
        display: "flex",
        flexDirection: "column",
        borderRight: 1,
        borderColor: "divider",
        bgcolor: "background.default",
      }}
    >
      <Box
        data-desktop-sessions-rail-head
        sx={{
          height: DESKTOP_TOP_STRIP_HEIGHT,
          minHeight: DESKTOP_TOP_STRIP_HEIGHT,
          boxSizing: "border-box",
          flexShrink: 0,
          display: "grid",
          placeItems: "center",
          borderBottom: 1,
          borderColor: "divider",
          "@media (display-mode: window-controls-overlay)": {
            WebkitAppRegion: "drag",
            "& > *": { display: "none" },
          },
        }}
      >
        {expandButton}
      </Box>
      <Box
        data-desktop-region="sessions.rail"
        tabIndex={-1}
        sx={{
          outline: "none",
          flex: 1,
          minHeight: 0,
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        <Stack
          alignItems="center"
          spacing={0.5}
          sx={{
            px: "3px",
            flex: 1,
            minHeight: 0,
            overflowY: "auto",
            overflowX: "hidden",
            py: 1,
            scrollbarWidth: "none",
            "&::-webkit-scrollbar": { display: "none" },
          }}
        >
          <Box
            sx={{
              display: "none",
              "@media (display-mode: window-controls-overlay)": { display: "flex" },
            }}
          >
            {expandButton}
          </Box>
          {allowNewSession && <RailNewSessionButton onNew={onNew} />}
          {groups.length > 0 && (
            <Box
              aria-hidden
              sx={{
                width: 24,
                height: "1px",
                bgcolor: "divider",
                my: 0.5,
                flexShrink: 0,
              }}
            />
          )}
          {groups.map((group) => (
            <RailGroupButton
              key={group.id}
              group={group}
              open={menu?.id === group.id}
              onOpen={(anchor): void => setMenu({ id: group.id, anchor })}
            />
          ))}
          <ScrollEdges />
        </Stack>
      </Box>
      {footer && (
        <Box
          data-desktop-sessions-rail-foot
          sx={{
            flexShrink: 0,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            py: 0.5,
            borderTop: 1,
            borderColor: "divider",
          }}
        >
          {footer}
        </Box>
      )}
      <RailGroupMenu
        group={openGroup}
        anchor={menu?.anchor ?? null}
        activeId={activeId}
        onClose={(back): void => {
          returnFocus.current = back ? (menu?.anchor ?? null) : null;
          setMenu(null);
        }}
        onExited={(): void => {
          returnFocus.current?.focus({ preventScroll: true });
          returnFocus.current = null;
        }}
        onPick={onPick}
        onShowAll={() => { onViewChange?.("workspace"); onExpand(); }}
        renderStatus={renderStatus}
      />
    </Box>
  );
}

/** Connected collapsed Sessions rail using the active DesktopWorkspace. */
export function DesktopSessionsRail({
  groups,
  activeId,
  allowNewSession,
  onPick,
  onNew,
  renderStatus,
  footer,
  expandButton,
  onViewChange,
}: {
  groups: readonly RailGroup[];
  activeId: string | null;
  allowNewSession: boolean;
  onPick: (id: string) => void;
  onNew: () => void;
  renderStatus: (session: SessionMeta) => React.ReactNode;
  footer?: React.ReactNode;
  expandButton?: React.ReactNode;
  onViewChange?: ((view: SidebarView) => void) | undefined;
}): React.JSX.Element {
  const workspace = useDesktopWorkspace();
  return (
    <DesktopSessionsRailView
      groups={groups}
      activeId={activeId}
      allowNewSession={allowNewSession}
      onPick={(id): void => {
        onPick(id);
        const target = workspace.collapsedPanes.prompt
          ? "conversation.transcript"
          : "prompt.composer";
        requestAnimationFrame(() => workspace.focusRegion(target));
      }}
      onNew={onNew}
      onExpand={(): void => workspace.togglePane("sessions")}
      expandButton={expandButton}
      renderStatus={renderStatus}
      footer={footer}
      {...(onViewChange ? { onViewChange } : {})}
    />
  );
}
