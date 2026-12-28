import { ServiceCapacity } from "../ServiceCapacity";
import { ServiceGate } from "../../service/ServiceGate";
import { heldReason, newServiceOnly } from "../../service/serviceFunctions";
import {
  DevicesOutlined,
  LogoutRounded,
  ManageAccountsOutlined,
  KeyOutlined,
  LockClockOutlined,
  VerifiedUserOutlined,
} from "@mui/icons-material";
import { Box, Stack, Typography } from "@mui/material";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import FocusTrap from "@mui/material/Unstable_TrapFocus";
import { createPortal } from "react-dom";
import { authApi, type ProductBrowserSession, type ProductLogoutScope } from "../../auth/authApi";
import { corePasskeysEnabled } from "../../auth/coreSecurity";
import { ProductAccountSecurity } from "../../auth/ProductAccountSecurity";
import { personName } from "../../auth/authTypes";
import { useProductAuth } from "../../auth/ProductAuthGate";
import { ProductDevicesPanel } from "../../auth/ProductDevicesPanel";
import { ProductSessionCapacityPanel } from "../../auth/ProductSessionCapacityPanel";
import { retryWithRecentProductAuth } from "../../auth/recentAuth";
import { SessionPolicySummary } from "../../auth/SessionPolicySummary";
import { currentSessionProtectionItems } from "../../auth/sessionProtection";
import { layerAbove } from "../../desktop/commands/desktopKeyOwnership";
import { isTopmostDialog, modalHandlerShouldSkip } from "../../desktop/commands/modalGuard";
import { Action, Notice, StatusBadge, useUiTokens } from "../../ui/primitives";
import { UI_TYPE, UI_WEIGHT, uiSize } from "../../ui/tokens/designTokens";
import { ModalLayer, Overlay } from "../../ui/workbench";
import { SettingsCard, SettingsGroup } from "./SettingsCard";

interface SignOutConfirmSpec {
  scope: ProductLogoutScope;
  providerLogout: boolean;
  title: string;
  body: string;
  confirmLabel: string;
}

type SignOutConfirmProps = {
  spec: SignOutConfirmSpec;
  busy: boolean;
  error: string | null;
  onDismiss: () => void;
  onConfirm: () => void;
};

/** Settings owns the lower ModalLayer. Its active account confirmation must
 * be mounted beside that layer, not inherit its covered key scope. */
export const SettingsAccountConfirmHost = createContext<((node: ReactNode) => void) | null>(null);

function SignOutConfirmModal(props: SignOutConfirmProps) {
  const host = useContext(SettingsAccountConfirmHost);
  const latest = useRef(props);
  latest.current = props;
  const { spec, busy, error } = props;
  useLayoutEffect(() => {
    if (!host) return;
    host(
      <SignOutConfirmSurface
        spec={spec}
        busy={busy}
        error={error}
        onDismiss={() => latest.current.onDismiss()}
        onConfirm={() => latest.current.onConfirm()}
      />,
    );
    return () => host(null);
  }, [host, spec, busy, error]);
  return host ? null : <SignOutConfirmSurface {...props} />;
}

function SignOutConfirmSurface({
  spec,
  busy,
  error,
  onDismiss,
  onConfirm,
}: SignOutConfirmProps): React.JSX.Element | null {
  const content = useRef<HTMLDivElement>(null);
  if (!globalThis.document?.body) return null;
  return createPortal(
    <Box sx={{ position: "fixed", inset: 0, zIndex: 1400 }}>
      <ModalLayer onDismiss={busy ? () => {} : onDismiss} closeOnEscape={!busy}>
        <FocusTrap
          open
          isEnabled={() => isTopmostDialog(content.current) && !layerAbove(content.current)}
        >
          <Box
            tabIndex={-1}
            sx={{ outline: "none", minWidth: 0, maxWidth: "100%" }}
            onKeyDown={(event) => {
              const native = event.nativeEvent;
              if (
                busy ||
                event.defaultPrevented ||
                event.repeat ||
                event.altKey ||
                event.shiftKey ||
                !(event.metaKey || event.ctrlKey) ||
                event.key !== "Enter" ||
                modalHandlerShouldSkip(native, content.current, { allowPopup: true }) ||
                layerAbove(content.current)
              )
                return;
              event.preventDefault();
              event.stopPropagation();
              onConfirm();
            }}
          >
            <Overlay
              intent="confirm"
              size="compact"
              title={spec.title}
              subtitle="Running agents keep working in the background"
              onClose={busy ? undefined : onDismiss}
              footer={
                <Action
                  variant="danger"
                  shortcut="⌘↵"
                  pending={busy}
                  disabled={busy}
                  onClick={onConfirm}
                >
                  {spec.confirmLabel}
                </Action>
              }
            >
              <Stack ref={content} spacing={1.25}>
                <Typography variant="body2" color="text.secondary">
                  {spec.body}
                </Typography>
                {error && (
                  <Notice tone="error" compact>
                    {error}
                  </Notice>
                )}
              </Stack>
            </Overlay>
          </Box>
        </FocusTrap>
      </ModalLayer>
    </Box>,
    globalThis.document.body,
  );
}

function AccountIdentityCardBody(): React.JSX.Element {
  const { me, passkeys, session, reauthenticate } = useProductAuth();
  const tokens = useUiTokens();
  const [verifying, setVerifying] = useState(false);
  const [verifyError, setVerifyError] = useState<string | null>(null);
  const [serverNowMs, setServerNowMs] = useState(me.session_server_now_ms ?? Date.now());
  useEffect(() => {
    const offset = (me.session_server_now_ms ?? Date.now()) - Date.now();
    let timer = 0;
    const tick = (): void => {
      setServerNowMs(Date.now() + offset);
      timer = globalThis.setTimeout(tick, 60_000);
    };
    tick();
    return () => globalThis.clearTimeout(timer);
  }, [me.session_server_now_ms]);

  const methodLabel =
    me.primary_auth_method === "cardea"
      ? "Cardea SSO"
      : me.primary_auth_method && me.primary_auth_method !== "password"
        ? me.primary_auth_method
        : "Password";
  const name = personName(me);
  const protectionRows = currentSessionProtectionItems(me, passkeys, session, serverNowMs);
  const passkeysEnabled = corePasskeysEnabled(passkeys);
  const held = heldReason("settings.security");

  const handleVerifyNow = (): void => {
    if (verifying || held) return;
    if (newServiceOnly()) {
      window.location.assign("/auth/sign-in");
      return;
    }
    setVerifying(true);
    setVerifyError(null);
    void reauthenticate({ resumeLabel: "Verify this browser" })
      .catch((reason: unknown) => {
        if (reason instanceof DOMException && reason.name === "AbortError") return;
        setVerifyError(
          reason instanceof Error ? reason.message : "Verification was not completed.",
        );
      })
      .finally(() => setVerifying(false));
  };

  return (
    <Stack spacing={1.5} data-section-8-identity>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={1.25}>
        <Box sx={{ minWidth: 0 }}>
          {name !== undefined && <>
          <Box
            sx={{
              fontSize: UI_TYPE.md,
              fontWeight: UI_WEIGHT.strong,
              color: tokens.text.primary,
            }}
          >
            {name}
          </Box>
          <Box sx={{ fontSize: UI_TYPE.xs, color: tokens.text.secondary }}>
            Primary sign-in · {methodLabel}
            {typeof me.passkey_count === "number"
              ? ` · ${me.passkey_count} ${me.passkey_count === 1 ? "Passkey" : "Passkeys"}`
              : ""}
          </Box>
          </>}
        </Box>
        <Stack direction="row" alignItems="center" spacing={0.75}>
          <StatusBadge tone="success" label="Signed in" />
          <ServiceGate fn="settings.security">
          <Action
            variant="secondary"
            icon={<VerifiedUserOutlined fontSize="inherit" />}
            pending={verifying}
            disabled={verifying}
            onClick={handleVerifyNow}
          >
            Verify session
          </Action>
          </ServiceGate>
        </Stack>
      </Stack>
      <Box
        sx={{
          display: "grid",
          columnGap: uiSize(16),
          rowGap: uiSize(6),
          gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 160px), 1fr))",
        }}
      >
        {protectionRows.map((row) => (
          <Box
            key={row.label}
            sx={{
              py: uiSize(6),
              borderBottom: `1px solid ${tokens.border.subtle}`,
              minWidth: 0,
            }}
          >
            <Box sx={{ fontSize: UI_TYPE.xs, color: tokens.text.secondary }}>{row.label}</Box>
            <Box
              sx={{
                fontSize: UI_TYPE.md,
                fontWeight: UI_WEIGHT.strong,
                color: tokens.text.primary,
                mt: "2px",
              }}
            >
              {row.value}
            </Box>
          </Box>
        ))}
      </Box>
      {verifyError && (
        <Notice tone="error" compact>
          {verifyError}
        </Notice>
      )}
      {!passkeysEnabled && <SessionPolicySummary me={me} passkeys={passkeys} policy={session} />}
    </Stack>
  );
}

function SignOutCardBody(): React.JSX.Element {
  const { me, providers, logout, reauthenticate, signOut } = useProductAuth();
  const [pendingConfirm, setPendingConfirm] = useState<SignOutConfirmSpec | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const providerMethod =
    me.primary_auth_method && me.primary_auth_method !== "password" ? me.primary_auth_method : null;
  const activeProvider = providerMethod
    ? providers.find((provider) => provider.id === providerMethod)
    : undefined;
  const canLogoutProvider =
    providerMethod !== null &&
    logout?.provider_logout !== "never" &&
    activeProvider?.provider_logout_supported !== false;
  const providerLabel = providerMethod === "cardea" ? "Cardea" : providerMethod;

  const confirmSignOut = useCallback((): void => {
    if (!pendingConfirm || busy) return;
    setBusy(true);
    setError(null);
    const { scope, providerLogout } = pendingConfirm;
    void retryWithRecentProductAuth(() => signOut({ scope, providerLogout }), reauthenticate, {
      resumeLabel: scope === "all" ? "Sign out all sessions" : "Sign out",
    })
      .catch((reason: unknown) => {
        if (reason instanceof DOMException && reason.name === "AbortError") {
          setPendingConfirm(null);
          return;
        }
        setError(reason instanceof Error ? reason.message : "Could not complete sign-out.");
      })
      .finally(() => setBusy(false));
  }, [busy, pendingConfirm, reauthenticate, signOut]);

  return (
    <Stack spacing={1.25} data-section-8-signout>
      <Typography variant="body2" color="text.secondary">
        Matrix removes its session first. Running agents keep working in the background. To end an
        individual other browser without leaving this one, use Session capacity above.
      </Typography>
      <Stack direction="row" flexWrap="wrap" gap={1}>
        <Action
          variant="danger"
          icon={<LogoutRounded fontSize="inherit" />}
          onClick={() => {
            setError(null);
            setPendingConfirm({
              scope: "current",
              providerLogout: false,
              title: "Sign out on this device?",
              body: "Ends this browser's Matrix session. Other signed-in devices and running agents continue.",
              confirmLabel: "Sign out this device",
            });
          }}
        >
          Sign out on this device ›
        </Action>
        {canLogoutProvider && providerLabel && (
          <Action
            variant="danger"
            icon={<LogoutRounded fontSize="inherit" />}
            onClick={() => {
              setError(null);
              setPendingConfirm({
                scope: "provider",
                providerLogout: true,
                title: `Sign out of Matrix and ${providerLabel}?`,
                body: `Revokes Matrix sessions linked to ${providerLabel} and continues to ${providerLabel} sign-out.`,
                confirmLabel: `Sign out Matrix & ${providerLabel}`,
              });
            }}
          >
            Sign out of Matrix and {providerLabel} ›
          </Action>
        )}
        <ServiceGate fn="account.signOutAll">
        <Action
          variant="danger"
          icon={<LogoutRounded fontSize="inherit" />}
          onClick={() => {
            setError(null);
            setPendingConfirm({
              scope: "all",
              providerLogout: false,
              title: "Sign out all Matrix sessions?",
              body: "Ends this device and revokes every other signed-in Matrix browser and native app session.",
              confirmLabel: "Sign out everywhere",
            });
          }}
        >
          Sign out all Matrix sessions ›
        </Action>
        </ServiceGate>
      </Stack>
      {logout?.backchannel_logout && providerLabel && (
        <Typography variant="caption" color="text.secondary">
          This service accepts signed {providerLabel} logout notifications, so provider-initiated
          sign-out also revokes matching Matrix sessions.
        </Typography>
      )}
      {pendingConfirm && (
        <SignOutConfirmModal
          spec={pendingConfirm}
          busy={busy}
          error={error}
          onDismiss={() => setPendingConfirm(null)}
          onConfirm={confirmSignOut}
        />
      )}
    </Stack>
  );
}

export function CardeaSecurity() {
  return (
    <Stack spacing={1} alignItems="flex-start">
      <Typography variant="body2">Cardea manages passkeys and verifies your sign-in.</Typography>
      <Action variant="secondary" onClick={() => window.location.assign("/auth/sign-in")}>
        Continue to Cardea
      </Action>
    </Stack>
  );
}

export function SignedInBrowsers() {
  const [grants, setGrants] = useState<ProductBrowserSession[] | null>();
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    let current = true;
    setGrants(undefined);
    void authApi.listSessions().then(
      ({ sessions }) => { if (current) setGrants(sessions); },
      () => { if (current) setGrants(null); },
    );
    return () => { current = false; };
  }, [revision]);
  return (
    <Stack spacing={1}>
      <Stack direction="row" alignItems="center" justifyContent="space-between">
        <Typography variant="subtitle2">Signed-in browsers</Typography>
        <Action variant="subtle" disabled={grants === undefined} onClick={() => setRevision(n => n + 1)}>
          Refresh
        </Action>
      </Stack>
      {grants === undefined && <Typography variant="body2">Loading…</Typography>}
      {grants === null && <Notice tone="neutral" compact>Could not load signed-in browsers.</Notice>}
      {grants?.map((grant, index) => (
        <Typography key={index} variant="body2">
          {grant.current ? "This browser" : "Other browser"} · Expires {new Date(grant.expires_at_ms).toLocaleString()}
        </Typography>
      ))}
    </Stack>
  );
}

export function Section8Account(): React.JSX.Element {
  const { me, passkeys } = useProductAuth();
  if (me.auth_enabled === false) {
    return (
      <SettingsGroup title="Account & security" shortcuts="ipsdo">
        <SettingsCard
          title="Account & session protection"
          shortcut="I"
          description="Local owner mode"
          icon={<ManageAccountsOutlined />}
          initiallyOpen
        >
          <Notice tone="neutral" title="Local owner mode">
            Product authentication is disabled on this Matrix Service. Passkeys, session capacity
            limits, CLI &amp; ACP credentials, and sign-out controls are inactive.
          </Notice>
        </SettingsCard>
      </SettingsGroup>
    );
  }
  const passkeysEnabled = corePasskeysEnabled(passkeys);
  const held = heldReason("settings.security");
  return (
    <Stack spacing={0} data-section-8-account>
      <SettingsGroup title="Account & security" shortcuts="ipsdo">
        <SettingsCard
          title="Identity & session protection"
          shortcut="I"
          description="Current account and browser verification"
          icon={<ManageAccountsOutlined />}
          initiallyOpen
        >
          <AccountIdentityCardBody />
        </SettingsCard>
        <SettingsCard
          title="Passkeys & periodic verification"
          shortcut="P"
          held={held}
          description="Passkeys and session protection policy"
          icon={<KeyOutlined />}
        >
          {newServiceOnly() ? <CardeaSecurity /> : passkeysEnabled ? (
            <ProductAccountSecurity />
          ) : (
            <Notice tone="neutral" compact>
              Passkeys are disabled by this Matrix Service.
            </Notice>
          )}
        </SettingsCard>
        <SettingsCard
          title="Session capacity"
          shortcut="S"
          held={heldReason("settings.capacity")}
          description={newServiceOnly() ? "Places in use by session" : "Manage signed-in browsers and limits"}
          icon={<LockClockOutlined />}
        >
          {newServiceOnly() ? <ServiceCapacity /> : <ProductSessionCapacityPanel />}
        </SettingsCard>
        <SettingsCard
          title={newServiceOnly() ? "Devices" : "CLI & ACP devices"}
          shortcut="D"
          held={held}
          description={newServiceOnly() ? "Browsers signed in to Matrix" : "Client credentials and connected devices"}
          icon={<DevicesOutlined />}
        >
          {newServiceOnly() ? <SignedInBrowsers /> : <ProductDevicesPanel />}
        </SettingsCard>
        <SettingsCard
          title="Sign out"
          shortcut="O"
          description="End this device or other Matrix sessions"
          icon={<LogoutRounded />}
        >
          <SignOutCardBody />
        </SettingsCard>
      </SettingsGroup>
    </Stack>
  );
}
