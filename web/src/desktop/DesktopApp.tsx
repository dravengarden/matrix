import { Box, GlobalStyles, Stack, Typography, useMediaQuery } from "@mui/material";
import { useCallback, useContext, useEffect, useMemo, useState } from "react";
import { SurfaceContext } from "../surface/SurfaceProfile";
import { createPortal } from "react-dom";
import { App } from "../App";
import { ProductAccountSecurity } from "../auth/ProductAccountSecurity";
import { personName } from "../auth/authTypes";
import { useProductAuth } from "../auth/ProductAuthGate";
import { ProductDevicesPanel } from "../auth/ProductDevicesPanel";
import { ProductSessionCapacityPanel } from "../auth/ProductSessionCapacityPanel";
import { useSessionPresence } from "../controlPlane";
import { EditorExtensionsCommand } from "../editorExtensions/EditorExtensionsDialog";
import { DesktopThemeShortcutHost } from "../settings/v4/DesktopThemeShortcutHost";
import type { Mode as ThemeMode } from "../theme";
import { Action, Notice } from "../ui/primitives";
import { ModalLayer, Overlay } from "../ui/workbench";
import {
  type DesktopCommand,
  DesktopCommandProvider,
  useDesktopCommand,
} from "./commands/DesktopCommandProvider";
import { DesktopModal } from "./DesktopModal";
import { DesktopSessionGuardBridge } from "./DesktopSessionGuardBridge";
import { DesktopWorkspaceProvider } from "./DesktopWorkspaceController";
import { installDesktopNativeEscapeGuard } from "./desktopNativeEscapeGuard";
import { useResilienceModalKeys } from "./shell/useResilienceModalKeys";

export { DesktopSessionGuardBridge, DesktopSessionGuardTrigger } from "./DesktopSessionGuardBridge";

function DesktopSignOutConfirmModal({
  account,
  busy,
  error,
  onDismiss,
  onConfirm,
}: {
  account: string | undefined;
  busy: boolean;
  error: string | null;
  onDismiss: () => void;
  onConfirm: () => void;
}): React.JSX.Element | null {
  const keysRef = useResilienceModalKeys(onConfirm, undefined, !busy);
  if (!globalThis.document?.body) return null;
  return createPortal(
    <Box sx={{ position: "fixed", inset: 0, zIndex: 1400 }}>
      <ModalLayer onDismiss={busy ? () => {} : onDismiss} closeOnEscape={!busy}>
        <Overlay
          intent="confirm"
          size="compact"
          title="Sign out on this device?"
          subtitle={account ? `${account} · running agents keep working in the background` : "Running agents keep working in the background"}
          onClose={busy ? undefined : onDismiss}
          footer={
            <Action
              variant="danger"
              shortcut="⌘↵"
              pending={busy}
              disabled={busy}
              onClick={onConfirm}
            >
              Sign out
            </Action>
          }
        >
          <Stack ref={keysRef} spacing={1.25}>
            <Typography variant="body2" color="text.secondary">
              Matrix ends this browser&apos;s session. Other signed-in devices remain active.
            </Typography>
            {error && (
              <Notice tone="error" compact>
                {error}
              </Notice>
            )}
          </Stack>
        </Overlay>
      </ModalLayer>
    </Box>,
    globalThis.document.body,
  );
}

function DesktopAccountCommands(): React.JSX.Element {
  const { me, signOut } = useProductAuth();
  if (me.auth_enabled === false) return <></>;
  return <EnabledDesktopAccountCommands me={me} signOut={signOut} />;
}

function EnabledDesktopAccountCommands({
  me,
  signOut,
}: Pick<ReturnType<typeof useProductAuth>, "me" | "signOut">): React.JSX.Element {
  const name = personName(me);
  const [devicesOpen, setDevicesOpen] = useState(false);
  const [passkeysOpen, setPasskeysOpen] = useState(false);
  const [sessionsOpen, setSessionsOpen] = useState(false);
  const [signOutConfirmOpen, setSignOutConfirmOpen] = useState(false);
  const [signingOut, setSigningOut] = useState(false);
  const [signOutError, setSignOutError] = useState<string | null>(null);

  const confirmSignOut = useCallback((): void => {
    if (signingOut) return;
    setSigningOut(true);
    setSignOutError(null);
    void signOut()
      .catch((reason: unknown) => {
        setSignOutError(reason instanceof Error ? reason.message : "Could not complete sign-out.");
      })
      .finally(() => setSigningOut(false));
  }, [signOut, signingOut]);

  const signOutCommand = useMemo<DesktopCommand>(
    () => ({
      id: "account.signOut",
      title: "Sign out",
      description: name ? `Sign out ${name}` : "Sign out",
      group: "Account",
      run: () => {
        setSignOutError(null);
        setSignOutConfirmOpen(true);
      },
    }),
    [name],
  );
  const devicesCommand = useMemo<DesktopCommand>(
    () => ({
      id: "account.devices",
      title: "CLI & ACP access",
      description: "Review or revoke browser-approved client credentials",
      group: "Account",
      run: () => setDevicesOpen(true),
    }),
    [],
  );
  const passkeysCommand = useMemo<DesktopCommand>(
    () => ({
      id: "account.passkeys",
      title: "Passkeys",
      description: "Add a Passkey or configure periodic verification",
      group: "Account",
      run: () => setPasskeysOpen(true),
    }),
    [],
  );
  const sessionsCommand = useMemo<DesktopCommand>(
    () => ({
      id: "account.sessions",
      title: "Sessions & capacity",
      description: "Review active seats and signed-in browser sessions",
      group: "Account",
      run: () => setSessionsOpen(true),
    }),
    [],
  );
  useDesktopCommand(signOutCommand);
  useDesktopCommand(devicesCommand);
  useDesktopCommand(passkeysCommand);
  useDesktopCommand(sessionsCommand);
  return (
    <>
      {signOutConfirmOpen && (
        <DesktopSignOutConfirmModal
          account={name}
          busy={signingOut}
          error={signOutError}
          onDismiss={() => setSignOutConfirmOpen(false)}
          onConfirm={confirmSignOut}
        />
      )}
      <DesktopModal
        open={sessionsOpen}
        onClose={() => setSessionsOpen(false)}
        title="Sessions & capacity"
        description="Service-enforced limits, live client leases, and signed-in sessions."
        width={620}
      >
        <Box sx={{ px: 2.25, py: 2 }}>
          <ProductSessionCapacityPanel />
        </Box>
      </DesktopModal>
      <DesktopModal
        open={devicesOpen}
        onClose={() => setDevicesOpen(false)}
        title="CLI & ACP access"
        description={`Browser-approved CLI and ACP credentials for ${me.account}. Browser sessions and Passkeys are managed separately.`}
        width={520}
      >
        <Box sx={{ px: 2.25, py: 2 }}>
          <ProductDevicesPanel />
        </Box>
      </DesktopModal>
      <DesktopModal
        open={passkeysOpen}
        onClose={() => setPasskeysOpen(false)}
        title="Passkeys"
        description="Password login stays first. A Passkey can periodically lock this view while agents keep running."
        width={520}
      >
        <Box sx={{ px: 2.25, py: 2 }}>
          <ProductAccountSecurity />
        </Box>
      </DesktopModal>
    </>
  );
}

export function DesktopApp({
  themeMode,
  onSetThemeMode,
}: {
  themeMode: ThemeMode;
  onSetThemeMode: (mode: ThemeMode) => void;
}): React.JSX.Element {
  useSessionPresence();
  // SettingsShell mounts DesktopThemeShortcutHost whenever it resolves `desktop`
  // (SurfaceContext kind === "desktop", else `(pointer: fine) and (hover: hover)`).
  // Match that condition here so `␣UT` stays active without mounting two dialogs.
  const surface = useContext(SurfaceContext);
  const pointerDesktop = useMediaQuery("(pointer: fine) and (hover: hover)");
  const settingsShellOwnsThemeHost = surface ? surface.kind === "desktop" : pointerDesktop;
  useEffect(() => installDesktopNativeEscapeGuard(), []);
  return (
    <DesktopWorkspaceProvider>
      <DesktopCommandProvider>
        {/* Legacy Machine inventory rows use a fixed-width label. Keep that
            shared panel unchanged for touch, but let labels fit the Desktop
            Settings Center's scaled typography. */}
        <GlobalStyles
          styles={{
            '[data-desktop-settings-workbench] [data-settings-scroll][aria-label="Machines & Placement"] .MuiTypography-overline':
              {
                minWidth: "max-content",
              },
          }}
        />
        <DesktopAccountCommands />
        <DesktopSessionGuardBridge />
        {!settingsShellOwnsThemeHost && <DesktopThemeShortcutHost />}
        <EditorExtensionsCommand />
        <App themeMode={themeMode} onSetThemeMode={onSetThemeMode} surface="desktop" />
      </DesktopCommandProvider>
    </DesktopWorkspaceProvider>
  );
}
