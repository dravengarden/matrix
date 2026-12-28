import { cssTint, tokenVar } from "../ui/themes/variables";
import { ScrollEdges } from "@cowboy/app-shell";
import {
  Alert,
  Box,
  Button,
  Stack,
  TextField,
  Typography,
} from "@mui/material";

import ArrowForwardRounded from "@mui/icons-material/ArrowForwardRounded";
import LockOutlined from "@mui/icons-material/LockOutlined";
import { useEffect, useMemo, useRef, useState } from "react";
import { UI_FONT_FAMILY, UI_RADIUS, UI_WEIGHT, useUiTokens } from "../ui";
import { assessAdminPassword } from "../admin/adminPasswordPolicy.ts";
import {
  authApi,
  type AuthHostPlugin,
  type AuthStatus,
  PASSWORD_LOGIN_METHOD,
  type ProductMe,
  type ProductOidcProvider,
  resolveProductLoginMethodOrder,
} from "./authApi";
import { corePasswordMode, passwordLoginFields } from "./coreSecurity";
import { PluginSlot } from "../pluginHost/PluginSlot";
import { nativeOidcFlowSupported, runNativeOidc } from "./nativeOidcFlow";
import { NativeAuthenticationBrowserOpenError } from "../openExternal";
import { loginMethodLabel } from "./productReauthMethods";
import { ExternalSignInButton } from "./ExternalSignInButton";
import { CardeaPasskeyAction, CardeaShieldIcon } from "./CardeaPasskeyAction";
import { SegmentedTabs } from "../SegmentedTabs";
import { lastSignInAnswer } from "../service/signInAnswer";

export type OidcLoginContext = {
  kind: "oidc";
  providerId?: string;
  buttonLabel: string;
  startUrl: string;
  native: boolean;
  busy: boolean;
  onStart: () => void;
  onCancel: () => void;
  onAuthed?: (me: ProductMe) => void;
  onRedirectBusy?: (busy: boolean) => void;
  onRedirectError?: (error: string | null) => void;
};

type PasswordLoginContext = {
  kind: "password";
  mode: "setup" | "register" | "login";
  fieldLabels: {
    account: string;
    secret: string;
    confirm: string;
    setup: string;
  };
  account: string;
  password: string;
  confirm: string;
  setupToken: string;
  busy: boolean;
  passwordVisible: boolean;
  passwordAcceptable: boolean;
  confirmMismatch: boolean;
  canSubmit: boolean;
  submitLabel: string;
  onSubmit: () => void;
  onAuthed: (me: ProductMe) => void;
  onStatus?: (status: AuthStatus) => void;
  onError: (error: string | null) => void;
  onBusy: (busy: boolean) => void;
  onAccount: (value: string) => void;
  onPassword: (value: string) => void;
  onConfirm: (value: string) => void;
  onSetupToken: (value: string) => void;
  onTogglePasswordVisible: () => void;
};

export type LoginMethodContext = OidcLoginContext | PasswordLoginContext;

function LoginPanelHeader({ shortHost }: { shortHost: string }): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        px: "14px",
        height: 34,
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        bgcolor: tokens.surface.subtle,
        borderBottom: `1px solid ${tokens.border.subtle}`,
      }}
    >
      <Box sx={{ display: "inline-flex", alignItems: "center", gap: "7px", minWidth: 0 }}>
        <Box
          sx={{
            width: 6,
            height: 6,
            borderRadius: "999px",
            bgcolor: tokens.tones.success.fg,
            flexShrink: 0,
          }}
        />
        <Typography
          component="span"
          sx={{
            fontFamily: UI_FONT_FAMILY.mono,
            fontSize: "max(0.6875rem, 10.5px)",
            fontWeight: UI_WEIGHT.strong,
            letterSpacing: "0.06em",
            color: tokens.text.muted,
            textTransform: "uppercase",
            whiteSpace: "nowrap",
          }}
        >
          MATRIX · CONTROL PLANE
        </Typography>
      </Box>
      <Typography
        component="span"
        sx={{
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: "max(0.6875rem, 10.5px)",
          color: tokens.text.muted,
          whiteSpace: "nowrap",
        }}
      >
        {shortHost}
      </Typography>
    </Box>
  );
}

function LoginBrandHeader({
  needsCode,
  creating,
  hasCardeaProvider,
  passwordEnabled,
}: {
  needsCode: boolean;
  creating: boolean;
  hasCardeaProvider: boolean;
  passwordEnabled: boolean;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box sx={{ display: "flex", alignItems: "center", gap: "11px" }}>
      <Box
        component="img"
        src="/matrix-app-icon-192-v1.png"
        alt=""
        width={32}
        height={32}
        sx={{
          width: 32,
          height: 32,
          borderRadius: `${UI_RADIUS.control}px`,
          border: `1px solid ${tokens.border.subtle}`,
          display: "block",
          flexShrink: 0,
        }}
      />
      <Box sx={{ minWidth: 0 }}>
        <Typography
          component="h1"
          sx={{
            m: 0,
            fontWeight: UI_WEIGHT.heading,
            letterSpacing: "-0.02em",
            fontSize: "max(1.0625rem, 17px)",
            lineHeight: 1.25,
            color: tokens.text.primary,
          }}
        >
          {needsCode ? "Enter setup code" : creating ? "Create account" : "Sign in to Matrix"}
        </Typography>
        <Typography
          sx={{
            mt: "3px",
            fontSize: "max(0.78125rem, 12.5px)",
            lineHeight: 1.45,
            color: tokens.text.secondary,
          }}
        >
          {needsCode
            ? "Enter the setup code from the host journal or data directory."
            : creating
            ? "Create the only user on this Matrix instance."
            : hasCardeaProvider
            ? (passwordEnabled
              ? "Verify with Cardea passkey or workspace credentials."
              : "Verify with your Cardea passkey.")
            : "Verify with your workspace credentials."}
        </Typography>
      </Box>
    </Box>
  );
}

function LoginPanelFooter({
  host,
  hasCardeaProvider,
}: {
  host: string;
  hasCardeaProvider: boolean;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        px: "14px",
        height: 32,
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "8px",
        bgcolor: tokens.surface.subtle,
        borderTop: `1px solid ${tokens.border.subtle}`,
        color: tokens.text.muted,
      }}
    >
      <Box sx={{ display: "inline-flex", alignItems: "center", gap: "5px", minWidth: 0 }}>
        <LockOutlined sx={{ width: 12, height: 12, fontSize: 12, flexShrink: 0 }} />
        <Typography
          component="span"
          sx={{ fontSize: "max(0.6875rem, 11px)", color: "inherit", whiteSpace: "nowrap" }}
        >
          {hasCardeaProvider ? "Protected by Cardea" : "Protected session"}
        </Typography>
      </Box>
      <Typography
        component="span"
        sx={{
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: "max(0.6875rem, 11px)",
          color: "inherit",
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {host}
      </Typography>
    </Box>
  );
}

export function ProductLoginPage({
  setupRequired,
  setupPending,
  providers,
  hostPlugins = [],
  passwordEnabled,
  loginMethodOrder,
  onAuthed,
  onStatus,
}: {
  setupRequired: boolean;
  setupPending: boolean;
  providers: ProductOidcProvider[];
  hostPlugins?: AuthHostPlugin[];
  passwordEnabled: boolean;
  loginMethodOrder: string[];
  onAuthed: (me: ProductMe) => void;
  onStatus?: (status: AuthStatus) => void;
}): React.JSX.Element {
  const creating = setupRequired && setupPending;
  const needsCode = setupRequired && !setupPending;
  const [account, setAccount] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [setupToken, setSetupToken] = useState("");
  const [error, setError] = useState<string | null>(lastSignInAnswer);
  const [nativeBrowserUnavailable, setNativeBrowserUnavailable] = useState(
    false,
  );
  const [busy, setBusy] = useState(false);
  const [passwordVisible, setPasswordVisible] = useState(false);
  const providerAbort = useRef<AbortController | null>(null);
  const orderedMethodIds = useMemo(
    () =>
      resolveProductLoginMethodOrder(
        loginMethodOrder,
        passwordEnabled,
        providers,
      ),
    [loginMethodOrder, passwordEnabled, providers],
  );
  const [method, setMethod] = useState(() => orderedMethodIds[0] ?? "");
  useEffect(() => {
    if (creating) setPasswordVisible(true);
  }, [creating]);
  useEffect(() => () => {
    const pending = providerAbort.current;
    providerAbort.current = null;
    pending?.abort();
  }, []);
  useEffect(() => {
    if (setupRequired) return;
    const available = orderedMethodIds.includes(method);
    if (!available) {
      setMethod(orderedMethodIds[0] ?? "");
    }
  }, [method, orderedMethodIds, setupRequired]);
  const passwordScore = assessAdminPassword(password, account);
  const canCreate = account.trim() !== "" && passwordScore.acceptable &&
    password === confirm;
  const confirmMismatch = confirm.length > 0 && password !== confirm;
  const canLogin = account.trim() !== "" && password !== "";
  const loginMethods = orderedMethodIds.flatMap((id) => {
    const label = loginMethodLabel(id, hostPlugins, providers);
    if (!label) return [];
    if (
      id !== PASSWORD_LOGIN_METHOD &&
      !providers.some((candidate) => candidate.id === id)
    ) {
      return [];
    }
    return [{ id, label }];
  });
  const passwordMode = corePasswordMode({
    setupRequired,
    setupPending,
    passwordEnabled,
    selectedMethod: method,
  });
  const selectedProvider = !setupRequired && method !== PASSWORD_LOGIN_METHOD
    ? providers.find((provider) => provider.id === method)
    : undefined;
  const useNativeProviderFlow = selectedProvider !== undefined &&
    !nativeBrowserUnavailable && nativeOidcFlowSupported();
  const submit = (): void => {
    // A stale selection during a policy change cannot submit a disabled local
    // method, nor can Enter on an OIDC surface submit retained password fields.
    if (busy || passwordMode === null) return;
    setBusy(true);
    setError(null);
    const request = needsCode
      ? authApi.request("/api/auth/setup", {
        method: "POST",
        body: { token: setupToken.trim() },
      }).then((status) => {
        onStatus?.(status as AuthStatus);
      })
      : creating
      ? authApi.request("/api/auth/register", {
        method: "POST",
        body: { account, password },
      }).then((me) => onAuthed(me as ProductMe))
      : authApi.request("/api/auth/login", {
        method: "POST",
        body: { account, password },
      }).then((me) => onAuthed(me as ProductMe));
    void request
      .catch((err: unknown) => {
        setError(
          err instanceof Error ? err.message : "Could not reach Matrix",
        );
      })
      .finally(() => setBusy(false));
  };

  const submitProvider = (): void => {
    if (
      busy || providerAbort.current || !selectedProvider ||
      !useNativeProviderFlow
    ) return;
    const abort = new AbortController();
    providerAbort.current = abort;
    setBusy(true);
    setError(null);
    void runNativeOidc(selectedProvider, abort.signal)
      .then(onAuthed)
      .catch((err: unknown) => {
        if (err instanceof DOMException && err.name === "AbortError") return;
        if (err instanceof NativeAuthenticationBrowserOpenError) {
          setNativeBrowserUnavailable(true);
        }
        setError(
          err instanceof Error
            ? err.message
            : "Could not complete external sign-in",
        );
      })
      .finally(() => {
        if (providerAbort.current === abort) {
          providerAbort.current = null;
          setBusy(false);
        }
      });
  };

  const loginContext: LoginMethodContext | null = selectedProvider
    ? {
      kind: "oidc" as const, providerId: selectedProvider.id,
      buttonLabel: selectedProvider.button_label, startUrl: selectedProvider.start_url,
      native: useNativeProviderFlow, busy, onAuthed,
      onStart: submitProvider, onCancel: () => providerAbort.current?.abort(),
      onRedirectBusy: setBusy, onRedirectError: setError,
    }
    : passwordMode !== null
    ? {
      kind: "password" as const,
      mode: passwordMode,
      account,
      password,
      confirm,
      fieldLabels: passwordLoginFields(),
      setupToken,
      busy,
      passwordVisible,
      passwordAcceptable: passwordScore.acceptable,
      confirmMismatch,
      canSubmit: needsCode
        ? setupToken.trim() !== ""
        : creating
        ? canCreate
        : canLogin,
      submitLabel: needsCode
        ? "Continue"
        : creating
        ? "Create account"
        : "Sign in",
      onSubmit: submit,
      onAuthed,
      ...(onStatus ? { onStatus } : {}),
      onError: setError,
      onBusy: setBusy,
      onAccount: setAccount,
      onPassword: setPassword,
      onConfirm: setConfirm,
      onSetupToken: setSetupToken,
      onTogglePasswordVisible: () => setPasswordVisible((visible) => !visible),
    }
    : null;

  const tokens = useUiTokens();
  const hostInfo = useMemo(() => {
    if (typeof window === "undefined") return { host: "matrix", shortHost: "matrix" };
    const host = window.location.host || "matrix";
    const hostname = window.location.hostname || host;
    const shortHost = hostname.includes(".") ? (hostname.split(".")[0] || hostname) : hostname;
    return { host, shortHost };
  }, []);
  const hasCardeaProvider = providers.some((provider) => provider.id === "cardea");

  return (
    <Box
      component="form"
      method="post"
      action="#"
      autoComplete="on"
      onSubmit={(event) => {
        event.preventDefault();
        if (needsCode && setupToken.trim() === "") return;
        if (creating && !canCreate) return;
        if (!needsCode && !creating && !canLogin) return;
        submit();
      }}
      sx={{
        height: "100%",
        overflowY: "auto",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "flex-start",
        pl: "max(16px, env(safe-area-inset-left, 0px))",
        pr: "max(16px, env(safe-area-inset-right, 0px))",
        pt:
          "max(24px, var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance, env(safe-area-inset-top, 0px))))",
        pb: "max(24px, env(safe-area-inset-bottom, 0px))",
        bgcolor: tokens.surface.canvas,
        color: tokens.text.primary,
        fontFamily: UI_FONT_FAMILY.ui,
        backgroundImage: `radial-gradient(${cssTint(tokenVar("text.primary"), 0.06)} 1px, transparent 1px)`,
        backgroundSize: "18px 18px",
      }}
    >
      <Box
        sx={{
          width: "100%",
          maxWidth: 380,
          flexShrink: 0,
          my: "auto",
          borderRadius: `${UI_RADIUS.panel}px`,
          border: `1px solid ${tokens.border.default}`,
          bgcolor: tokens.surface.panel,
          boxShadow: tokens.shadow.overlay,
          overflow: "hidden",
          // The workspace's default text scale is 65%; keep sign-in legible
          // at that scale while still honoring larger accessibility sizes.
          "& .MuiAlert-message": {
            fontSize: "max(0.8125rem, 13px)",
            lineHeight: 1.5,
          },
        }}
      >
        <LoginPanelHeader shortHost={hostInfo.shortHost} />
        <Stack spacing={2.25} useFlexGap sx={{ p: { xs: "18px", sm: "20px" } }}>
          <LoginBrandHeader
            needsCode={needsCode}
            creating={creating}
            hasCardeaProvider={hasCardeaProvider}
            passwordEnabled={passwordEnabled}
          />
          {creating && (
            <>
              <Alert
                severity={passwordScore.acceptable ? "success" : "warning"}
                aria-live="polite"
              >
                {passwordScore.acceptable
                  ? "Good. This password is strong enough to protect this public agent control plane."
                  : "This password protects a public agent control plane. A weak password lets anyone who reaches this origin run agents on enrolled machines."}
              </Alert>
              {!passwordScore.acceptable && (
                <Alert severity="info">
                  Prefer a password generated by Google Chrome or the macOS
                  Passwords app. Those random secrets are accepted. Hand-chosen
                  passwords need 15+ characters with uppercase, lowercase, and a
                  digit.
                </Alert>
              )}
            </>
          )}
          {error && <Alert severity="error" role="alert">{error}</Alert>}
          {!setupRequired && loginMethods.length > 1 && (
            <SegmentedTabs
              value={method}
              options={loginMethods.map((loginMethod) => ({
                value: loginMethod.id,
                label: loginMethod.label,
              }))}
              onChange={(value) => {
                setMethod(value);
                setError(null);
              }}
              disabled={busy}
              aria-label="Sign-in method"
            />
          )}
          {loginContext?.kind === "password"
            ? <LoginMethodFallback context={loginContext} />
            : loginContext?.kind === "oidc" && selectedProvider
            ? (
              <PluginSlot
                pluginId={selectedProvider.id}
                slot="login.method"
                context={loginContext}
                placeholder={null}
                render={() => <LoginMethodFallback context={loginContext} />}
              >
                <LoginMethodFallback context={loginContext} />
              </PluginSlot>
            )
            : (
              <Alert severity="warning">
                No configured sign-in method is available.
              </Alert>
            )}
        </Stack>
        <LoginPanelFooter host={hostInfo.host} hasCardeaProvider={hasCardeaProvider} />
      </Box>
      <ScrollEdges />
    </Box>
  );
}

/** Matrix-owned renderer for the closed login-method context union. */
export function LoginMethodFallback(
  { context }: { context: LoginMethodContext },
): React.JSX.Element {
  const [passkeyVisible, setPasskeyVisible] = useState(false);
  if (context.kind === "oidc") {
    const isCardea = context.providerId === "cardea";
    const showPasskey = isCardea && !context.native && context.onAuthed !== undefined;
    return (
      <Stack spacing={1.25}>
        {showPasskey && context.onAuthed && (
          <CardeaPasskeyAction
            providerId={context.providerId ?? "cardea"}
            startUrl={context.startUrl}
            disabled={context.busy}
            actionSx={loginActionSx}
            onBusy={context.onRedirectBusy}
            onAuthed={context.onAuthed}
            onVisibleChange={setPasskeyVisible}
          />
        )}
        <ExternalSignInButton
          type="button"
          href={context.native ? undefined : context.startUrl}
          onClick={context.native ? context.onStart : undefined}
          variant={showPasskey && passkeyVisible ? "outlined" : "contained"}
          size="large"
          fullWidth
          disableElevation
          busy={context.busy}
          onRedirectBusy={context.onRedirectBusy}
          onRedirectError={context.onRedirectError}
          startIcon={isCardea ? <CardeaShieldIcon /> : undefined}
          endIcon={context.native && context.busy || isCardea
            ? undefined
            : <ArrowForwardRounded />}
          sx={loginActionSx}
        >
          {context.native && context.busy
            ? "Waiting for approval…"
            : context.buttonLabel}
        </ExternalSignInButton>
        {context.native && context.busy && (
          <Button
            type="button"
            variant="text"
            onClick={context.onCancel}
            sx={{
              textTransform: "none",
              fontWeight: 600,
              fontSize: "max(0.875rem, 14px)",
            }}
          >
            Cancel
          </Button>
        )}
      </Stack>
    );
  }
  return (
    <Stack
      spacing={2}
      sx={{
        "& .MuiInputBase-root, & .MuiInputLabel-root": {
          fontSize: "max(1rem, 16px)",
        },
        "& .MuiFormHelperText-root": {
          fontSize: "max(0.75rem, 12px)",
        },
      }}
    >
      {context.mode === "setup"
        ? (
          <TextField
            label={context.fieldLabels.setup}
            value={context.setupToken}
            onChange={(event) => context.onSetupToken(event.target.value)}
            autoComplete="one-time-code"
            fullWidth
          />
        )
        : (
          <>
            <TextField
              label={context.fieldLabels.account}
              name="username"
              value={context.account}
              onChange={(event) => context.onAccount(event.target.value)}
              autoComplete="username"
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
              fullWidth
            />
            <TextField
              label={context.fieldLabels.secret}
              name={context.mode === "register" ? "new-password" : "password"}
              type="password"
              value={context.password}
              onChange={(event) => context.onPassword(event.target.value)}
              autoComplete={context.mode === "register"
                ? "new-password"
                : "current-password"}
              fullWidth
            />
            {context.mode === "register" && (
              <TextField
                label={context.fieldLabels.confirm}
                type="password"
                value={context.confirm}
                onChange={(event) => context.onConfirm(event.target.value)}
                autoComplete="new-password"
                error={context.confirmMismatch}
                helperText={context.confirmMismatch
                  ? "Passwords do not match"
                  : undefined}
                fullWidth
              />
            )}
          </>
        )}
      <Button
        type="submit"
        variant="contained"
        size="large"
        fullWidth
        disableElevation
        loading={context.busy}
        aria-busy={context.busy}
        disabled={!context.canSubmit}
        sx={loginActionSx}
      >
        {context.submitLabel}
      </Button>
    </Stack>
  );
}

const loginActionSx = {
  textTransform: "none" as const,
  fontWeight: UI_WEIGHT.strong,
  letterSpacing: 0,
  minHeight: { xs: 44, sm: 40 },
  px: 1.5,
  textAlign: "center" as const,
  borderRadius: `${UI_RADIUS.control}px`,
  fontSize: "max(0.84375rem, 13.5px)",
  "& .MuiButton-endIcon.MuiButton-icon > :nth-of-type(1)": {
    fontSize: "1.15em",
  },
  "&.Mui-focusVisible": {
    outline: "2px solid",
    outlineColor: "primary.main",
    outlineOffset: 2,
  },
};
