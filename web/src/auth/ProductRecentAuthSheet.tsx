import { newServiceOnly } from "../service/serviceFunctions";
import { desktopSize } from "../surface/desktopSize";
import {
  Alert,
  Box,
  Button,
  CircularProgress,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useEffect, useMemo, useRef, useState } from "react";
import { ExternalSignInButton } from "./ExternalSignInButton";
import { ConfirmSheet } from "../Sheet";
import { SegmentedTabs } from "../SegmentedTabs";
import { NativeAuthenticationBrowserOpenError } from "../openExternal";
import { passwordLoginFields } from "./coreSecurity";
import { useSurfaceProfile } from "../surface/SurfaceProfile";
import {
  authApi,
  AuthApiError,
  type AuthHostPlugin,
  PASSWORD_LOGIN_METHOD,
  type ProductMe,
  type ProductOidcProvider,
  resolveProductLoginMethodOrder,
} from "./authApi";
import {
  browserOidcFlowSupported,
  nativeOidcFlowSupported,
  runBrowserOidc,
  runNativeOidc,
  SignInWindowBlockedError,
} from "./nativeOidcFlow";
import {
  passkeyCancellationMessage,
  passkeyErrorMessage,
  passkeyFlowCancelled,
  passkeyFlowSupported,
  passkeyPromptWasUntouched,
  verifyPasskey,
} from "./passkeyFlow";
import { announceProductAuthCookieChanged, announceVerifiedProductPrincipal } from "../productAuthEvents";
import {
  type ProductAccountVerificationMethod,
  productAccountVerificationMethods,
  type ProductPrimaryReauthMethods,
  providerVerificationMethodId,
  resolvePrimaryReauthMethods,
} from "./productReauthMethods";

const PASSKEY_METHOD = "passkey";

function initialMethod(
  me: ProductMe,
  purpose: ProductVerificationPurpose,
  accountMethods: ProductAccountVerificationMethod[],
  primaryMethods: ProductPrimaryReauthMethods,
): string {
  const passkeyAvailable = (me.passkey_count ?? 0) > 0 &&
    passkeyFlowSupported();
  if (purpose === "passkey") {
    return passkeyAvailable ? PASSKEY_METHOD : "";
  }
  if (purpose === "recent" && passkeyAvailable) {
    return PASSKEY_METHOD;
  }
  const candidates = purpose === "primary"
    ? primaryMethods.methods
    : accountMethods;
  return candidates[0]?.id ?? "";
}

export type ProductVerificationPurpose = "recent" | "passkey" | "primary";

function announceSuccessfulRecentAuth(next: ProductMe, current: ProductMe): void {
  announceProductAuthCookieChanged();
  if (next.user_id && next.user_id === current.user_id) announceVerifiedProductPrincipal(next.user_id);
}

export function ProductRecentAuthSheet({
  open,
  me,
  providers,
  hostPlugins = [],
  passwordEnabled,
  loginMethodOrder,
  requireResumeGesture = false,
  resumeLabel = "Continue",
  purpose = "recent",
  locked = false,
  onVerified,
  onCancel,
  onSignOut,
}: {
  open: boolean;
  me: ProductMe;
  providers: ProductOidcProvider[];
  hostPlugins?: AuthHostPlugin[];
  passwordEnabled: boolean;
  loginMethodOrder: string[];
  requireResumeGesture?: boolean;
  resumeLabel?: string;
  purpose?: ProductVerificationPurpose;
  locked?: boolean;
  onVerified: (me: ProductMe) => void;
  onCancel: () => void;
  onSignOut?: () => void;
}): React.JSX.Element {
  const mobile = useSurfaceProfile().kind !== "desktop";
  const orderedLoginMethodIds = useMemo(
    () =>
      resolveProductLoginMethodOrder(
        loginMethodOrder,
        passwordEnabled,
        providers,
      ),
    [loginMethodOrder, passwordEnabled, providers],
  );
  const accountMethods = useMemo(
    () =>
      productAccountVerificationMethods(
        orderedLoginMethodIds,
        passwordEnabled,
        providers,
        hostPlugins,
      ),
    [orderedLoginMethodIds, passwordEnabled, providers, hostPlugins],
  );
  const primaryMethods = useMemo(
    () => resolvePrimaryReauthMethods(me.primary_auth_method, accountMethods),
    [accountMethods, me.primary_auth_method],
  );
  const [method, setMethod] = useState(() =>
    initialMethod(
      me,
      purpose,
      accountMethods,
      primaryMethods,
    )
  );
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // An unavailable sign-in window or native launcher unlocks the ordinary
  // redirect, including older Desktop shells with missing opener permissions.
  const [windowBlocked, setWindowBlocked] = useState(false);
  const [verifiedMe, setVerifiedMe] = useState<ProductMe | null>(null);
  const providerAbort = useRef<AbortController | null>(null);
  const passkeyAbort = useRef<AbortController | null>(null);
  const requestEpoch = useRef(0);
  const passkeyAvailable = (me.passkey_count ?? 0) > 0 &&
    passkeyFlowSupported();
  const methods = purpose === "passkey"
    ? (passkeyAvailable ? [{ id: PASSKEY_METHOD, label: "Passkey" }] : [])
    : purpose === "primary"
    ? primaryMethods.methods
    : [
      ...(purpose === "recent" && passkeyAvailable
        ? [{ id: PASSKEY_METHOD, label: "Passkey" }]
        : []),
      ...accountMethods,
    ];
  const selectedProvider = providers.find((provider) =>
    providerVerificationMethodId(provider.id) === method
  );
  const useNativeProviderFlow = selectedProvider !== undefined &&
    nativeOidcFlowSupported();
  const useBrowserProviderFlow = selectedProvider !== undefined &&
    !useNativeProviderFlow && browserOidcFlowSupported();
  const useProviderHandoff = useNativeProviderFlow || useBrowserProviderFlow;
  const fieldLabels = passwordLoginFields();

  useEffect(() => () => {
    providerAbort.current?.abort();
    passkeyAbort.current?.abort();
  }, []);
  // Read at reset time, never depended on. `me` is replaced by a new object
  // on every session push, and this effect clears the sheet's state — so
  // listing it here meant an ordinary background refresh wiped the outcome of
  // whatever the reader had just done. A verification that succeeded set
  // `verifiedMe`, announced the cookie change, and had its own resumption
  // cleared before the Continue button could paint: the tap looked like it did
  // nothing, which is exactly what it then did.
  const resetInputs = useRef({ me, accountMethods, primaryMethods, purpose });
  resetInputs.current = { me, accountMethods, primaryMethods, purpose };
  useEffect(() => {
    if (!open) return;
    const current = resetInputs.current;
    setPassword("");
    setError(null);
    setNotice(null);
    setWindowBlocked(false);
    setVerifiedMe(null);
    setMethod(
      initialMethod(
        current.me,
        current.purpose,
        current.accountMethods,
        current.primaryMethods,
      ),
    );
    // Opening the sheet, or repurposing it, is the only reason to start clean.
  }, [open, purpose]);
  useEffect(() => {
    if (methods.some((candidate) => candidate.id === method)) return;
    setMethod(
      initialMethod(
        me,
        purpose,
        accountMethods,
        primaryMethods,
      ),
    );
  }, [
    accountMethods,
    me,
    method,
    methods,
    primaryMethods,
    purpose,
  ]);

  const finish = (
    request: () => Promise<ProductMe>,
    fallback: string,
  ): void => {
    if (busy) return;
    const epoch = ++requestEpoch.current;
    const startedAtMs = Date.now();
    setBusy(true);
    setError(null);
    setNotice(null);
    setWindowBlocked(false);
    void request()
      .then((next) => {
        if (requestEpoch.current !== epoch) return;
        // Password/provider login and an enabled Passkey refresh can replace
        // the cookie. Detach the old authenticated socket before it can push
        // stale deadlines back over the newly verified session.
        announceSuccessfulRecentAuth(next, me);
        if (requireResumeGesture) setVerifiedMe(next);
        else onVerified(next);
      })
      .catch((reason: unknown) => {
        if (requestEpoch.current !== epoch) return;
        if (passkeyFlowCancelled(reason)) {
          setNotice(
            passkeyCancellationMessage(
              passkeyPromptWasUntouched(startedAtMs),
            ),
          );
          return;
        }
        if (
          reason instanceof SignInWindowBlockedError ||
          reason instanceof NativeAuthenticationBrowserOpenError
        ) setWindowBlocked(true);
        setError(
          reason instanceof AuthApiError ||
            reason instanceof NativeAuthenticationBrowserOpenError
            ? reason.message
            : passkeyErrorMessage(reason, fallback),
        );
      })
      .finally(() => {
        if (requestEpoch.current === epoch) setBusy(false);
      });
  };

  const verifyProvider = (): void => {
    if (
      busy || providerAbort.current || !selectedProvider || !useProviderHandoff
    ) {
      return;
    }
    const abort = new AbortController();
    providerAbort.current = abort;
    finish(
      () =>
        (useNativeProviderFlow
          ? runNativeOidc(selectedProvider, abort.signal)
          : runBrowserOidc(selectedProvider, abort.signal)).finally(() => {
            if (providerAbort.current === abort) providerAbort.current = null;
          }),
      "Could not complete external verification",
    );
  };

  const verifyWithPasskey = (): void => {
    const abort = new AbortController();
    passkeyAbort.current = abort;
    finish(
      () =>
        verifyPasskey(abort.signal).finally(() => {
          if (passkeyAbort.current === abort) passkeyAbort.current = null;
        }),
      "Could not verify your Passkey",
    );
  };

  const cancel = (): void => {
    if (locked) return;
    requestEpoch.current += 1;
    setBusy(false);
    providerAbort.current?.abort(new DOMException("Cancelled", "AbortError"));
    passkeyAbort.current?.abort(new DOMException("Cancelled", "AbortError"));
    onCancel();
  };

  const title = purpose === "primary"
    ? "Sign in again"
    : purpose === "passkey"
    ? "Unlock Matrix"
    : "Verify it’s you";
  const description = purpose === "primary"
    ? locked
      ? "Your service’s primary-login limit has been reached. Reauthenticate with the same method that started this browser session; running agents continue in the background."
      : "Your service’s primary-login deadline is approaching. Reauthenticate with the same method that started this browser session; running agents continue in the background."
    : purpose === "passkey"
    ? locked
      ? "Your scheduled Passkey check is due. Verify locally to unlock this view; running agents continue in the background."
      : "Your scheduled Passkey check is approaching. Verify now without interrupting running agents."
    : "Passkey changes require a sign-in or Passkey check from the last five minutes.";

  return (
    <ConfirmSheet
      open={open}
      onClose={cancel}
      title={title}
      actions={locked
        ? onSignOut && (
          <Button color="inherit" disabled={busy} onClick={onSignOut}>
            Sign out
          </Button>
        )
        : (
          <Button color="inherit" onClick={cancel}>
            Cancel
          </Button>
        )}
    >
      <Box
        component="form"
        onSubmit={(event) => {
          event.preventDefault();
          if (method !== PASSWORD_LOGIN_METHOD || password === "") return;
          finish(
            () => authApi.login(me.account, password),
            "Could not verify your password",
          );
        }}
      >
        <Stack spacing={2}>
          <Typography color="text.secondary">
            {description}
          </Typography>
          {!verifiedMe && purpose === "primary" &&
            primaryMethods.legacySession && (
            <Alert severity="info">
              This session predates sign-in-method tracking. Choose the same
              method you originally used; Matrix will bind it to this session
              after successful verification.
            </Alert>
          )}
          {!verifiedMe && purpose === "primary" &&
            primaryMethods.unavailableMethod && (
            <Alert severity="warning">
              This session was signed in with{" "}
              {primaryMethods.unavailableMethod}, but that method is no longer
              enabled. Sign out to start a new session with another method.
            </Alert>
          )}
          {verifiedMe && (
            <>
              <Alert severity="success">
                Identity verified. Your pending change is still here.
              </Alert>
              {requireResumeGesture && (
                <Typography variant="body2" color="text.secondary">
                  Tap once more: Safari only opens the Passkey prompt from a
                  fresh tap.
                </Typography>
              )}
              <Button
                type="button"
                variant="contained"
                size="large"
                onClick={() => onVerified(verifiedMe)}
              >
                {resumeLabel}
              </Button>
            </>
          )}
          {
            /* Tapping a verification button and seeing its outcome appear above
            the fold reads as nothing happening at all. Alerts sit directly
            above the action that produces them. */
          }
          {error && <Alert severity="error">{error}</Alert>}
          {notice && <Alert severity="info">{notice}</Alert>}
          {!verifiedMe && methods.length > 1 && (
            <SegmentedTabs
              value={method}
              onChange={setMethod}
              aria-label="Verification method"
              disabled={busy}
              options={methods.map((candidate) => ({
                value: candidate.id,
                label: candidate.label,
              }))}
            />
          )}
          {!verifiedMe && method === PASSKEY_METHOD && (
            <Button
              type="button"
              variant="contained"
              size="large"
              disabled={busy}
              onClick={verifyWithPasskey}
              startIcon={busy
                ? <CircularProgress color="inherit" size={desktopSize(18)} />
                : undefined}
            >
              {busy ? "Waiting for Passkey…" : "Verify with Passkey"}
            </Button>
          )}
          {!verifiedMe && method === PASSWORD_LOGIN_METHOD && (
            <>
              <TextField
                label={fieldLabels.account}
                name="username"
                value={me.account}
                autoComplete="username"
                fullWidth
                slotProps={{ htmlInput: { readOnly: true } }}
              />
              <TextField
                label={fieldLabels.secret}
                name="password"
                type="password"
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                autoComplete="current-password"
                autoFocus={!mobile && purpose === "primary"}
                fullWidth
              />
              <Button
                type="submit"
                variant="contained"
                size="large"
                loading={busy}
                aria-busy={busy}
                disabled={password === ""}
              >
                Verify password
              </Button>
            </>
          )}
          {!verifiedMe && selectedProvider && (
            <>
              <ExternalSignInButton
                type="button"
                href={useProviderHandoff
                  ? undefined
                  : selectedProvider.start_url}
                onClick={useProviderHandoff ? verifyProvider : undefined}
                variant="contained"
                size="large"
                busy={busy}
                onRedirectBusy={setBusy}
                onRedirectError={setError}
              >
                {useProviderHandoff && busy
                  ? "Waiting for approval…"
                  : selectedProvider.button_label}
              </ExternalSignInButton>
              {!useProviderHandoff && !newServiceOnly() && (
                <Typography variant="body2" color="text.secondary">
                  After the secure redirect returns, repeat the Passkey change.
                </Typography>
              )}
              {
                /* A blocked popup or rejected native launch must leave the
                ordinary same-window sign-in available to a locked session. */
              }
              {useProviderHandoff && windowBlocked && (
                <>
                  <ExternalSignInButton
                    type="button"
                    busy={busy}
                    onRedirectBusy={setBusy}
                    onRedirectError={setError}
                    href={selectedProvider.start_url}
                    variant="outlined"
                    size="large"
                  >
                    Continue in this window
                  </ExternalSignInButton>
                  <Typography variant="body2" color="text.secondary">
                    {purpose === "primary"
                      ? "Matrix reloads when the secure redirect returns; running agents are unaffected."
                      : "After the secure redirect returns, repeat the Passkey change."}
                  </Typography>
                </>
              )}
              {useProviderHandoff && busy && providerAbort.current && (
                <Button
                  type="button"
                  variant="text"
                  onClick={() => providerAbort.current?.abort()}
                >
                  Cancel external verification
                </Button>
              )}
            </>
          )}
          {!verifiedMe && methods.length === 0 && (
            <Alert severity="error">
              {purpose === "primary" && primaryMethods.unavailableMethod
                ? "The original sign-in method is unavailable for this session."
                : "This Matrix Service has no verification method available."}
            </Alert>
          )}
        </Stack>
      </Box>
    </ConfirmSheet>
  );
}
