import LogoutRounded from "@mui/icons-material/LogoutRounded";
import { Alert, Box, Button, Stack, Typography } from "@mui/material";
import { useState } from "react";
import { ServiceGate } from "../service/ServiceGate";
import { useProductAuth } from "./ProductAuthGate";
import { retryWithRecentProductAuth } from "./recentAuth";

/** Minimal product sign-out. Lives in auth/ so Desktop/Mobile can call it
 *  without importing store.ts. */
export function ProductAccountMenu(): React.JSX.Element {
  const { me, providers, logout, reauthenticate, signOut } = useProductAuth();
  const [busy, setBusy] = useState<"current" | "provider" | "all" | null>(
    null,
  );
  const [error, setError] = useState("");
  if (me.auth_enabled === false) return <></>;
  const providerMethod = me.primary_auth_method &&
      me.primary_auth_method !== "password"
    ? me.primary_auth_method
    : null;
  const activeProvider = providerMethod
    ? providers.find((provider) => provider.id === providerMethod)
    : undefined;
  const canLogoutProvider = providerMethod !== null &&
    logout?.provider_logout !== "never" &&
    activeProvider?.provider_logout_supported !== false;
  const providerLabel = providerMethod === "cardea"
    ? "Cardea"
    : providerMethod;
  const run = (
    scope: "current" | "provider" | "all",
    providerLogout = false,
  ): void => {
    if (busy) return;
    setBusy(scope);
    setError("");
    void retryWithRecentProductAuth(
      () => signOut({ scope, providerLogout }),
      reauthenticate,
      { resumeLabel: scope === "all" ? "Sign out all sessions" : "Sign out" },
    ).catch((reason: unknown) => {
      if (reason instanceof DOMException && reason.name === "AbortError") return;
      setError(reason instanceof Error ? reason.message : "Could not complete sign-out.");
    }).finally(() => setBusy(null));
  };
  return (
    <Box
      sx={{
        border: 1,
        borderColor: "divider",
        borderRadius: 3,
        p: 2,
      }}
    >
      <Stack spacing={1.5}>
        <Box>
          <Typography variant="subtitle2" sx={{ fontWeight: 750 }}>
            Sign out
          </Typography>
          <Typography variant="body2" color="text.secondary" sx={{ mt: 0.4 }}>
            Matrix removes its session first. Running agents keep working in
            the background.
          </Typography>
        </Box>
        <Button
          color="error"
          variant="outlined"
          size="large"
          fullWidth
          startIcon={<LogoutRounded />}
          disabled={busy !== null}
          onClick={() => run("current")}
        >
          {busy === "current" ? "Signing out…" : "Sign out on this device"}
        </Button>
        {canLogoutProvider && (
          <Button
            color="error"
            variant="text"
            disabled={busy !== null}
            onClick={() => run("provider", true)}
          >
            {busy === "provider"
              ? "Signing out…"
              : `Sign out of Matrix and ${providerLabel}`}
          </Button>
        )}
        <ServiceGate fn="account.signOutAll" block>
        <Button
          color="error"
          variant="text"
          disabled={busy !== null}
          onClick={() => run("all")}
        >
          {busy === "all" ? "Signing out…" : "Sign out all Matrix sessions"}
        </Button>
        </ServiceGate>
        {error && <Alert severity="error">{error}</Alert>}
        {logout?.backchannel_logout && providerMethod && (
          <Typography variant="caption" color="text.secondary">
            This service accepts signed {providerLabel} logout notifications,
            so provider-initiated sign-out also revokes matching Matrix
            sessions.
          </Typography>
        )}
      </Stack>
    </Box>
  );
}
