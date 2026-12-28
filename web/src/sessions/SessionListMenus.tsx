import { type ServiceFunction, serviceMark } from "../service/serviceFunctions";
import {
  ArticleOutlined,
  BedtimeOutlined,
  ChatBubbleOutlineOutlined,
  Check as CheckIcon,
  DeleteOutline,
  DriveFileMoveOutlined,
  DriveFileRenameOutline,
  ForkRightOutlined,
  InfoOutlined,
  NorthEastRounded,
  NotificationsOffOutlined,
  NotificationsOutlined,
  Refresh as RefreshIcon,
  Settings as SettingsIcon,
  UnfoldLess,
  UnfoldMore,
} from "@mui/icons-material";
import {
  Box,
  Divider,
  ListItemIcon,
  ListItemText,
  ListSubheader,
  Menu,
  MenuItem,
  type MenuItemProps,
  type MenuListProps,
} from "@mui/material";
import type React from "react";
import { useRef } from "react";
import { flushSync } from "react-dom";
import { desktopImeOwnsKey } from "../desktop/commands/imeShortcut";
import { useDesktopLeaderOptional } from "../desktop/commands/leaderContext";
import { workspaceCommandKey } from "../desktop/commands/workspaceCommandKey";
import { moveMenuHalfPage } from "../desktop/commands/menuNavigation";
import { inputPickerMotionKey } from "../desktop/commands/inputPickerNavigation";
import { joinedSession } from "../joinedSession";
import { isManagedChild } from "../managedCalls";
import { requestPickSession } from "../sessionPickRequest";
import { openSessionSettings, requestNewFrom } from "../sessionSettingsOpen";
import { Keycap, KeyScope, useUiTokens } from "../ui";
import { UI_ICON, UI_RADIUS, UI_TYPE, uiSize } from "../ui/tokens/designTokens";
import { desktopSessionMenuAnchor } from "./DesktopSidebarRowChrome";
import type { SessionListOverlaysProps } from "./SessionListOverlays";

function MobileSessionViewModeAndTrash({
  menuAnchor,
  setMenuAnchor,
  menuProjection,
  setMenuProjection,
  onRequestDelete,
}: Pick<
  SessionListOverlaysProps,
  "setMenuAnchor" | "menuProjection" | "setMenuProjection" | "onRequestDelete"
> & {
  menuAnchor: NonNullable<SessionListOverlaysProps["menuAnchor"]>;
}): React.JSX.Element {
  const mark = (fn: ServiceFunction) => serviceMark(fn, menuAnchor.row.id, menuAnchor.row);
  return (
    <>
      <Divider />
      <ListSubheader sx={{ lineHeight: "32px", bgcolor: "transparent" }}>View mode</ListSubheader>
      {(
        [
          { v: "history", label: "Conversation" },
          { v: "explore", label: "Page view" },
        ] as const
      ).map((opt) => {
        const current = menuProjection === opt.v;
        return (
          <MenuItem
            key={opt.v}
            selected={current}
            {...(opt.v === "explore" ? mark("conversation.pages") : {})}
            onClick={(): void => setMenuProjection(opt.v)}
          >
            <ListItemIcon>{current ? <CheckIcon fontSize="medium" /> : null}</ListItemIcon>
            <ListItemText primary={opt.label} />
          </MenuItem>
        );
      })}
      <Divider />
      <MenuItem
        {...mark("session.trash")}
        onClick={(): void => {
          onRequestDelete(menuAnchor.row);
          setMenuAnchor(null);
        }}
        sx={{ color: "error.main" }}
      >
        <ListItemIcon>
          <DeleteOutline fontSize="medium" color="error" />
        </ListItemIcon>
        <ListItemText primary="Move to Trash" />
      </MenuItem>
    </>
  );
}

export function MobileSessionMenu(props: SessionListOverlaysProps): React.JSX.Element | null {
  const {
    desktop,
    menuAnchor,
    setMenuAnchor,
    menuHandedOff,
    menuSessionMuted,
    toggleMenuSessionNotifications,
    menuHibernate,
    hibernateMenuSession,
    menuProjection,
    setMenuProjection,
    requestRenameFromMenu,
    folderOf,
    parentOf,
    detachChildSession,
    moveItem,
    setMovePicker,
    onRequestInfo,
    onRequestDelete,
  } = props;
  if (desktop || menuAnchor === null) return null;
  const row = menuAnchor.row;
  const mark = (fn: ServiceFunction) => serviceMark(fn, row.id, row);
  return (
    <Menu
      anchorEl={menuAnchor.el}
      open
      onClose={(): void => setMenuAnchor(null)}
      slotProps={{ paper: { sx: { minWidth: 180 } } }}
    >
      <MenuItem
        {...mark("session.info")}
        onClick={(): void => {
          onRequestInfo(menuAnchor.row);
          setMenuAnchor(null);
        }}
      >
        <ListItemIcon>
          <InfoOutlined fontSize="medium" />
        </ListItemIcon>
        <ListItemText primary="Info" />
      </MenuItem>
      <MenuItem {...mark("session.rename")} onClick={requestRenameFromMenu}>
        <ListItemIcon>
          <DriveFileRenameOutline fontSize="medium" />
        </ListItemIcon>
        <ListItemText primary="Rename" />
      </MenuItem>
      <MenuItem
        {...mark("session.move")}
        onClick={(): void => {
          setMovePicker({ kind: "session", id: menuAnchor.row.id });
          setMenuAnchor(null);
        }}
      >
        <ListItemIcon>
          <DriveFileMoveOutlined fontSize="medium" />
        </ListItemIcon>
        <ListItemText primary="Move to folder…" />
      </MenuItem>
      {parentOf.has(menuAnchor.row.id) && (
        <MenuItem
          data-session-menu-detach
          {...mark("session.detach")}
          onClick={(): void => {
            const id = menuAnchor.row.id;
            setMenuAnchor(null);
            detachChildSession(id);
          }}
        >
          <ListItemIcon>
            <NorthEastRounded fontSize="medium" />
          </ListItemIcon>
          <ListItemText primary="Detach to top-level" />
        </MenuItem>
      )}
      {!menuHandedOff && !menuAnchor.row.system && !isManagedChild(menuAnchor.row) && (
        <MenuItem
          data-session-new-from
          {...mark("session.fork")}
          onClick={(): void => {
            const row = menuAnchor.row;
            setMenuAnchor(null);
            requestPickSession(row.id, row);
            requestNewFrom(row.id);
          }}
        >
          <ListItemIcon>
            <ForkRightOutlined fontSize="medium" />
          </ListItemIcon>
          <ListItemText primary="Replace or fork" />
        </MenuItem>
      )}
      {folderOf.get(menuAnchor.row.id) && (
        <MenuItem
          {...mark("session.move")}
          onClick={(): void => {
            moveItem({ kind: "session", id: menuAnchor.row.id }, null);
            setMenuAnchor(null);
          }}
        >
          <ListItemIcon>
            <DriveFileMoveOutlined fontSize="medium" />
          </ListItemIcon>
          <ListItemText primary="Move to Global" secondary="Outside all folders" />
        </MenuItem>
      )}
      <MenuItem {...mark("session.mute")} onClick={toggleMenuSessionNotifications}>
        <ListItemIcon>
          {menuSessionMuted ? (
            <NotificationsOutlined fontSize="medium" />
          ) : (
            <NotificationsOffOutlined fontSize="medium" />
          )}
        </ListItemIcon>
        <ListItemText primary={menuSessionMuted ? "Unmute notifications" : "Mute notifications"} />
      </MenuItem>
      {menuHibernate && (
        <MenuItem
          disabled={menuHibernate === "busy"}
          {...mark("session.hibernate")}
          onClick={hibernateMenuSession}
        >
          <ListItemIcon>
            <BedtimeOutlined fontSize="medium" />
          </ListItemIcon>
          <ListItemText
            primary="Hibernate"
            secondary={
              menuHibernate === "busy"
                ? "Available after the current turn"
                : joinedSession(row.id)
                  ? "Free its memory; resumes with your next message"
                  : "Free its memory; resumes when opened"
            }
          />
        </MenuItem>
      )}
      <MobileSessionViewModeAndTrash
        menuAnchor={menuAnchor}
        setMenuAnchor={setMenuAnchor}
        menuProjection={menuProjection}
        setMenuProjection={setMenuProjection}
        onRequestDelete={onRequestDelete}
      />
    </Menu>
  );
}

/** Let MUI own focus, disabled-row semantics and dismissal, with the same
 * compact icon/label/keycap layout for every action. Pass through autoFocus
 * and selected so MenuList can choose the initial item. */
function DesktopSessionMenuItem({
  icon,
  children,
  "data-session-shortcut": shortcut,
  ...props
}: MenuItemProps & { icon?: React.ReactNode; "data-session-shortcut": string }) {
  return (
    <MenuItem {...props} data-session-shortcut={shortcut}>
      <Box
        component="span"
        aria-hidden
        sx={{ display: "inline-flex", width: UI_ICON.md, flexShrink: 0 }}
      >
        {icon}
      </Box>
      <Box component="span" sx={{ flex: 1 }}>
        {children}
      </Box>
      <Keycap
        keys={shortcut.toUpperCase()}
        size="xs"
        state={props.disabled ? "inactive" : "available"}
      />
    </MenuItem>
  );
}

function handleDesktopSessionMenuKeyDown(
  event: React.KeyboardEvent<HTMLElement>,
  gChord: React.MutableRefObject<number>,
  dismiss: () => void,
): void {
  if (desktopImeOwnsKey(event.nativeEvent)) {
    // In particular, do not let MUI's typeahead or native Enter handling
    // consume candidate confirmation while a composition is active.
    event.stopPropagation();
    return;
  }
  const key = workspaceCommandKey(event.nativeEvent);
  const motion = inputPickerMotionKey(event.nativeEvent);
  const down = key === "j" || (!event.ctrlKey && key === "ArrowDown");
  const up = key === "k" || (!event.ctrlKey && key === "ArrowUp");
  if (event.metaKey || event.altKey || (event.ctrlKey && !motion)) return;

  const items = [...event.currentTarget.querySelectorAll<HTMLElement>("[data-session-shortcut]")];
  const enabled = items.filter((item) => !item.matches(":disabled, [aria-disabled='true']:not([data-service-later])"));
  const current = enabled.indexOf(document.activeElement as HTMLElement);
  const consume = () => {
    event.preventDefault();
    event.stopPropagation();
  };
  if (motion === "halfDown" || motion === "halfUp") {
    gChord.current = 0;
    consume();
    const list = event.currentTarget.querySelector<HTMLElement>("[data-desktop-session-menu]");
    if (list) moveMenuHalfPage(list, motion === "halfDown");
    return;
  }
  if (motion === "h" || motion === "l") {
    gChord.current = 0;
    consume();
    if (!event.repeat) {
      if (motion === "h") dismiss();
      else enabled[current]?.click();
    }
    return;
  }
  if (down || up) {
    gChord.current = 0;
    consume();
    const next =
      current < 0
        ? down
          ? 0
          : enabled.length - 1
        : (current + (down ? 1 : -1) + enabled.length) % enabled.length;
    enabled[next]?.focus();
    return;
  }
  if (key === "g") {
    consume();
    if (!event.repeat) {
      const now = Date.now();
      if (gChord.current >= now) {
        enabled[0]?.focus();
        gChord.current = 0;
      } else {
        gChord.current = now + 1200;
      }
    }
    return;
  }
  gChord.current = 0;
  if (key === "G" || key === "End" || key === "Home") {
    consume();
    enabled[key === "Home" ? 0 : enabled.length - 1]?.focus();
    return;
  }
  if (key === "Escape" && !event.shiftKey) {
    consume();
    if (!event.repeat) dismiss();
    return;
  }
  const direct = items.find((item) => item.dataset.sessionShortcut === key.toLowerCase());
  if (direct || key === "Enter") {
    consume();
    const target = direct ?? enabled[current];
    if (!event.repeat && target && enabled.includes(target)) target.click();
  }
}

type DesktopSessionMenuProps = Pick<SessionListOverlaysProps,
  "desktop" | "menuAnchor" | "setMenuAnchor" | "setMovePicker" | "onRequestDelete" |
  "requestRenameFromMenu" | "menuHandedOff" | "parentOf" | "detachChildSession" |
  "menuSessionMuted" | "toggleMenuSessionNotifications" | "menuHibernate" |
  "hibernateMenuSession" | "menuProjection" | "setMenuProjection" | "onRequestReload"
>;
type OpenSessionMenuProps = DesktopSessionMenuProps & {
  menuAnchor: NonNullable<DesktopSessionMenuProps["menuAnchor"]>;
};

type CloseBeforeAction = (action: () => void) => () => void;

function desktopSessionPrimaryActions(
  props: OpenSessionMenuProps,
  rowEl: HTMLElement | null,
  finish: CloseBeforeAction,
  move: () => void,
): React.ReactNode[] {
  const { menuAnchor, requestRenameFromMenu, menuHandedOff, parentOf, detachChildSession } = props;
  const mark = (fn: ServiceFunction) => serviceMark(fn, menuAnchor.row.id, menuAnchor.row);
  // parentOf is the live sidebar tree's folded-child relation, not the raw
  // protocol lineage. The row's fold control already presents its expansion.
  const hasChildren = [...parentOf.values()].includes(menuAnchor.row.id);
  const expanded =
    rowEl?.querySelector("[data-session-child-fold]")?.getAttribute("aria-expanded") === "true";
  return [
    <DesktopSessionMenuItem
      key="settings"
      {...mark("session.settings")}
      data-session-shortcut=","
      icon={<SettingsIcon />}
      onClick={finish(() => {
        const row = menuAnchor.row;
        requestPickSession(row.id, row);
        openSessionSettings("agent", row.id);
      })}
    >
      Session settings
    </DesktopSessionMenuItem>,
    <DesktopSessionMenuItem
      key="rename"
      {...mark("session.rename")}
      data-session-shortcut="r"
      icon={<DriveFileRenameOutline />}
      onClick={finish(requestRenameFromMenu)}
    >
      Rename
    </DesktopSessionMenuItem>,
    <DesktopSessionMenuItem
      key="move"
      {...mark("session.move")}
      data-session-shortcut="m"
      icon={<DriveFileMoveOutlined />}
      onClick={finish(move)}
    >
      Move to folder or tab
    </DesktopSessionMenuItem>,
    hasChildren && (
      <DesktopSessionMenuItem
        key="fold"
        data-session-shortcut="z"
        icon={expanded ? <UnfoldLess /> : <UnfoldMore />}
        onClick={finish(() => {
          rowEl?.dispatchEvent(
            new CustomEvent("cowboy:desktop-toggle-children", { bubbles: true }),
          );
        })}
      >
        {expanded ? "Collapse sub-sessions" : "Expand sub-sessions"}
      </DesktopSessionMenuItem>
    ),
    parentOf.has(menuAnchor.row.id) && (
      <DesktopSessionMenuItem
        key="detach"
        {...mark("session.detach")}
        data-session-shortcut="d"
        data-session-menu-detach
        icon={<NorthEastRounded />}
        onClick={finish(() => detachChildSession(menuAnchor.row.id))}
      >
        Detach to top-level
      </DesktopSessionMenuItem>
    ),
    !menuHandedOff && !menuAnchor.row.system && !isManagedChild(menuAnchor.row) && (
      <DesktopSessionMenuItem
        key="fork"
        {...mark("session.fork")}
        data-session-shortcut="f"
        data-session-new-from
        icon={<ForkRightOutlined />}
        onClick={finish(() => {
          const row = menuAnchor.row;
          requestPickSession(row.id, row);
          requestNewFrom(row.id);
        })}
      >
        Replace or fork
      </DesktopSessionMenuItem>
    ),
  ];
}

function desktopSessionLifecycleActions(
  props: OpenSessionMenuProps,
  finish: CloseBeforeAction,
): React.ReactNode[] {
  const {
    menuAnchor,
    menuSessionMuted,
    toggleMenuSessionNotifications,
    menuHibernate,
    hibernateMenuSession,
    menuProjection,
    setMenuProjection,
    onRequestReload,
  } = props;
  const mark = (fn: ServiceFunction) => serviceMark(fn, menuAnchor.row.id, menuAnchor.row);
  return [
    <DesktopSessionMenuItem
      key="reload"
      {...mark("session.reload")}
      data-session-shortcut="l"
      icon={<RefreshIcon />}
      onClick={finish(() => onRequestReload(menuAnchor.row))}
    >
      Reload
    </DesktopSessionMenuItem>,
    <DesktopSessionMenuItem
      key="notifications"
      {...mark("session.mute")}
      data-session-shortcut="n"
      icon={menuSessionMuted ? <NotificationsOutlined /> : <NotificationsOffOutlined />}
      onClick={finish(toggleMenuSessionNotifications)}
    >
      {menuSessionMuted ? "Unmute notifications" : "Mute notifications"}
    </DesktopSessionMenuItem>,
    menuHibernate && (
      <DesktopSessionMenuItem
        key="hibernate"
        {...mark("session.hibernate")}
        data-session-shortcut="h"
        disabled={menuHibernate === "busy"}
        icon={<BedtimeOutlined />}
        onClick={finish(hibernateMenuSession)}
      >
        {menuHibernate === "busy" ? "Hibernate after this turn" : "Hibernate"}
      </DesktopSessionMenuItem>
    ),
    ...(
      [
        { v: "history", label: "Conversation", shortcut: "c", icon: <ChatBubbleOutlineOutlined /> },
        { v: "explore", label: "Page view", shortcut: "p", icon: <ArticleOutlined /> },
      ] as const
    ).map((opt) => (
      <DesktopSessionMenuItem
        key={opt.v}
        {...(opt.v === "explore" ? mark("conversation.pages") : {})}
        data-session-shortcut={opt.shortcut}
        selected={menuProjection === opt.v}
        icon={menuProjection === opt.v ? <CheckIcon /> : opt.icon}
        onClick={finish(() => setMenuProjection(opt.v))}
      >
        {opt.label}
      </DesktopSessionMenuItem>
    )),
  ];
}

function DesktopSessionMenuPopup(props: OpenSessionMenuProps) {
  const { menuAnchor, setMenuAnchor, setMovePicker, onRequestDelete } = props;
  const tokens = useUiTokens();
  const leader = useDesktopLeaderOptional();
  const gChord = useRef(0);
  const rowEl = menuAnchor.el.closest<HTMLElement>("[data-desktop-item]");
  const dismiss = (): void => {
    // Close and restore the persistent row before a command opens its own
    // dialog or starts Move pick. The hover chip may unmount on blur.
    flushSync(() => setMenuAnchor(null));
    rowEl?.focus({ preventScroll: true });
  };
  const finish: CloseBeforeAction = (action) => () => {
    dismiss();
    action();
  };
  const move = () => {
    if (rowEl && leader) {
      // Move pick is a leader layer. Let the exclusive-layer observer see
      // the closed menu before arming it, or the router cancels the new layer.
      // The observer runs in the next frame, after a callback asked for here.
      requestAnimationFrame(() => requestAnimationFrame(() => {
        if (rowEl.isConnected) {
          rowEl.dispatchEvent(
            new CustomEvent("cowboy:desktop-session-move", { bubbles: true, cancelable: true }),
          );
        }
      }));
    } else {
      setMovePicker({ kind: "session", id: menuAnchor.row.id });
    }
  };
  return (
    <KeyScope focused>
      <Menu
        open
        variant="menu"
        transitionDuration={140}
        anchorEl={() => desktopSessionMenuAnchor(menuAnchor.el)}
        onClose={dismiss}
        anchorOrigin={{ vertical: "bottom", horizontal: "right" }}
        transformOrigin={{ vertical: "top", horizontal: "right" }}
        onKeyDownCapture={(event) => handleDesktopSessionMenuKeyDown(event, gChord, dismiss)}
        slotProps={{
          // L and H have direct lifecycle meanings here, not the generic
          // menu's activate/close aliases. The popup owns these shortcuts.
          root: { "data-ui-exclusive-layer": "" } as Record<string, unknown>,
          paper: {
            sx: {
              minWidth: `min(${uiSize(216)}, calc(100vw - 32px))`,
              borderRadius: `${UI_RADIUS.panel}px`,
              border: `1px solid ${tokens.border.subtle}`,
              bgcolor: tokens.surface.panel,
              backgroundImage: "none",
              boxShadow: tokens.shadow.overlay,
            },
          },
          list: {
            "aria-label": `${menuAnchor.row.title} actions`,
            "data-desktop-session-menu": "true",
            "data-desktop-keys": "own",
            sx: {
              p: uiSize(4),
              "& .MuiMenuItem-root": {
                minHeight: uiSize(28),
                py: uiSize(3),
                px: uiSize(8),
                gap: uiSize(7),
                borderRadius: `${UI_RADIUS.inset}px`,
                fontSize: UI_TYPE.base,
                lineHeight: 1.25,
                whiteSpace: "normal",
                color: tokens.text.primary,
                "& svg": { fontSize: UI_ICON.md, width: UI_ICON.md, height: UI_ICON.md },
                "&:hover": { bgcolor: tokens.surface.hover },
                "&.Mui-selected": { bgcolor: tokens.accent.softBg },
                "&:focus": { bgcolor: tokens.surface.selected },
                "&[data-session-shortcut='x']": { color: tokens.tones.error.fg },
              },
              "& .MuiDivider-root": { my: uiSize(3), borderColor: tokens.border.subtle },
            },
          } as MenuListProps,
        }}
      >
        {desktopSessionPrimaryActions(props, rowEl, finish, move)}
        <Divider />
        {desktopSessionLifecycleActions(props, finish)}
        <Divider />
        <DesktopSessionMenuItem
          {...serviceMark("session.trash", menuAnchor.row.id, menuAnchor.row)}
          data-session-shortcut="x"
          icon={<DeleteOutline />}
          onClick={finish(() => onRequestDelete(menuAnchor.row))}
        >
          Move to Trash
        </DesktopSessionMenuItem>
      </Menu>
    </KeyScope>
  );
}

export function DesktopSessionMenu(props: DesktopSessionMenuProps): React.JSX.Element | null {
  const { desktop, menuAnchor } = props;
  if (!desktop || menuAnchor === null) return null;
  return <DesktopSessionMenuPopup key={menuAnchor.row.id} {...props} menuAnchor={menuAnchor} />;
}
