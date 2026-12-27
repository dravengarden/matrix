import { ServiceGate } from "../service/ServiceGate";
import { ExtensionOutlined, SettingsOutlined } from "@mui/icons-material";
import { Box, Stack } from "@mui/material";
import { useSyncExternalStore } from "react";
import { useActiveCapacityState } from "../app/useAppChromeStore";
import {
  productSessionAlertVisible,
  subscribeProductSessionAlertVisible,
} from "../auth/productSessionAlertHost";
import { WorkspaceExtensionsButton } from "../extensions/WorkspaceExtensionsButton";
import type { SessionMeta } from "../protocol";
import { UI_ICON, uiSize } from "../ui";
import { tokenVar } from "../ui/themes/variables";
import { DESKTOP_SHORTCUTS } from "./commands/workspaceShortcuts";
import { DesktopSidebarAction, sidebarSlotFitSx } from "./DesktopSidebarAction";
import { runShellAction, useShellActions } from "./tiling/useStageResilience";

/**
 * Legacy window-wide entries: Extensions (the installed Plugins'
 * repository resources) and Settings live with Sessions, not with the open
 * session's top bar. The collapsed rail stacks them at its foot like VS
 * Code's activity bar; the expanded sidebar's bar draws them through
 * `DesktopExtensionsActivity` and `DesktopSettingsAction`. Only one placement
 * is mounted at a time, so `␣X` and `␣,` have one owner.
 */
export function DesktopRailGlobalActions({
  sessionId,
  machineId,
  onOpenSettings,
}: {
  sessionId?: string | undefined;
  machineId?: string | undefined;
  onOpenSettings: () => void;
}): React.JSX.Element {
  return (
    <Stack
      data-desktop-global-actions="rail"
      alignItems="center"
      spacing={0.5}
      // The 56 px rail fits a glyph and its slot up to about 3.25rem.
      sx={{ alignSelf: "stretch", ...sidebarSlotFitSx(3.25) }}
    >
      <ServiceGate fn="session.extensions" session={sessionId}><WorkspaceExtensionsButton
        context={sessionId}
        machineId={machineId}
        renderTrigger={({ disabled, open }) => (
          <DesktopSidebarAction
            data-desktop-global-action="extensions"
            label="Extensions"
            shortcut={DESKTOP_SHORTCUTS.extensions}
            detail={disabled ? "Open a session to browse its repository resources" : undefined}
            disabled={disabled}
            onClick={open}
            placement="right"
          >
            <ExtensionOutlined />
          </DesktopSidebarAction>
        )}
      /></ServiceGate>
      <DesktopSidebarAction
        data-desktop-global-action="settings"
        label="Settings"
        shortcut={DESKTOP_SHORTCUTS.settings}
        onClick={onOpenSettings}
        placement="right"
      >
        <SettingsOutlined />
      </DesktopSidebarAction>
    </Stack>
  );
}

/** Extensions as an activity beside Sessions in the expanded bar. */
export function DesktopExtensionsActivity({
  sessionId,
  machineId,
  topbar = false,
}: {
  sessionId?: string | undefined;
  machineId?: string | undefined;
  topbar?: boolean;
}): React.JSX.Element {
  return (
    <ServiceGate fn="session.extensions" session={sessionId}><WorkspaceExtensionsButton
      context={sessionId}
      machineId={machineId}
      renderTrigger={({ disabled, open }) => (
        <DesktopSidebarAction
          data-desktop-global-action="extensions"
          data-desktop-item={topbar ? "topbar-extensions" : undefined}
          label="Extensions"
          shortcut={DESKTOP_SHORTCUTS.extensions}
          detail={disabled ? "Open a session to browse its repository resources" : undefined}
          disabled={disabled}
          onClick={open}
        >
          <ExtensionOutlined />
        </DesktopSidebarAction>
      )}
    /></ServiceGate>
  );
}

/** Settings, VS Code's Manage gear, at the bar's right end. */
export function DesktopSettingsAction({
  onOpenSettings,
}: {
  onOpenSettings: () => void;
}): React.JSX.Element {
  return (
    <DesktopSidebarAction
      data-desktop-global-action="settings"
      label="Settings"
      shortcut={DESKTOP_SHORTCUTS.settings}
      onClick={onOpenSettings}
    >
      <SettingsOutlined />
    </DesktopSidebarAction>
  );
}

/** One window-wide Settings/Extensions cluster in the cockpit. Alert dots
 * paint inside the gear's existing box for global alerts/app updates;
 * session-level Provider updates live inside the session's conversation dock. */
export function DesktopCockpitGlobalActions({
  root,
  onOpenSettings,
}: {
  root: SessionMeta | null;
  session?: SessionMeta | null;
  onOpenSettings: () => void;
}): React.JSX.Element {
  const capacity = useActiveCapacityState();
  const reauth = useSyncExternalStore(
    subscribeProductSessionAlertVisible,
    productSessionAlertVisible,
    productSessionAlertVisible,
  );
  const shell = useShellActions();
  const warning = reauth || Boolean(capacity && capacity.status !== "active") || !!shell.account;
  const update = !!shell.update;
  const settings = () => runShellAction(shell, "␣,", onOpenSettings);
  return (
    <Stack direction="row" alignItems="center" gap={uiSize(4)} sx={{ flexShrink: 0 }}>
      {root && (
        <WorkspaceExtensionsButton
          context={root.id}
          machineId={root.machine_id}
          renderTrigger={() => null}
        />
      )}
      <DesktopSidebarAction
        data-desktop-global-action="settings"
        data-desktop-item="topbar-settings"
        label="Settings"
        shortcut={DESKTOP_SHORTCUTS.settings}
        detail={
          warning
            ? "Attention needed — see the stage notices"
            : update
              ? "Update available"
              : undefined
        }
        onClick={settings}
      >
        <Box
          component="span"
          sx={{ position: "relative", display: "inline-flex", fontSize: UI_ICON.sm }}
        >
          <SettingsOutlined fontSize="inherit" />
          {(warning || update) && (
            <Box
              component="span"
              aria-hidden
              data-desktop-settings-alert={warning ? "warning" : "update"}
              sx={{
                position: "absolute",
                top: 0,
                right: uiSize(-2),
                width: uiSize(6),
                height: uiSize(6),
                borderRadius: "50%",
                bgcolor: tokenVar(warning ? "status.warning.solid" : "accent.solid"),
                boxShadow: `0 0 0 1.5px ${tokenVar("surface.panel")}`,
              }}
            />
          )}
        </Box>
      </DesktopSidebarAction>
    </Stack>
  );
}
