import { Alert, Button, Stack, Typography } from "@mui/material";
import { loadedAccountControl } from "./accountControls";
import { useSubscriptionAccounts } from "./subscriptionAccounts";
import { useState } from "react";
import { ProviderAccountStatus } from "./ProviderAccountIdentity";
import { ConfirmSheet } from "./Sheet";
import { SubscriptionLogin, SubscriptionLoginForm } from "./SubscriptionLogin";
import type { PortableCredential } from "./subscriptionAccounts";
import type { LoginScope } from "./subscriptionLoginController";
import {
  isSubscriptionLoginOutdated,
  isSubscriptionLoginRenewalRequired,
  needsSubscriptionReSignIn,
  subscriptionLoginsPage,
  useSubscriptionLoginsController,
} from "./useSubscriptionLoginsController";

export { subscriptionLoginsPage };

const status: Record<string, string> = {
  active: "Waiting for sign-in",
  completed: "Signed in",
  inactive: "Sign-in expired or disconnected",
  unknown: "Status needs checking",
  binding_pending: "Verifying account",
  binding_unavailable: "Sign-in needs attention",
  cancelling: "Cancellation pending",
  cancellation_requested: "Cancellation requested",
  not_started: "Not signed in",
};

/** Local DB metadata only. No polling, native login or Provider probe on mount.
 * A vault subscription (`vault` given: Codex, Grok) signs in once for every
 * Machine; listed Machine logins are native profiles from before. Claude
 * accounts stay native per Machine. */
export function SubscriptionLogins({
  scope,
  label,
  disabled,
  expanded,
  vault,
  onSignedIn,
}: {
  scope: LoginScope;
  label: string;
  disabled: boolean;
  expanded: boolean;
  vault?: PortableCredential | null | undefined;
  /** Reload the account snapshot: a sign-in changes the vault state it shows. */
  onSignedIn?: () => void;
}): React.JSX.Element {
  const {data} = useSubscriptionAccounts();
  const common = data?.dataset.dataset_id === scope.dataset && data.dataset.user_id === scope.owner &&
    loadedAccountControl(data,scope.account)?.shared_sign_in === true;
  const shared = vault?.authentication_state === "ready";
  const { machines, page, error, busy, load } = useSubscriptionLoginsController(scope);
  const [renewalMachine, setRenewalMachine] = useState<string | undefined>(undefined);
  const closeRenewal = () => {
    setRenewalMachine(undefined);
    void load();
    onSignedIn?.();
  };
  return (
    <Stack spacing={0.5}>
      {error && <Alert severity="warning">{error}</Alert>}
      {!page && !error && (
        <Typography variant="body2" color="text.secondary">
          Loading sign-ins…
        </Typography>
      )}
      {vault !== undefined && (
        <ProviderAccountStatus
          label={shared ? "Signed in" : vault ? "Sign in again" : "Not signed in"}
          tone={shared ? "success" : "warning"}
          detail="Every Machine"
        />
      )}
      {vault === undefined && page?.logins.length === 0 && (
        <ProviderAccountStatus label="Not signed in" tone="warning" detail="No Machine" />
      )}
      {page?.logins.map((login) => (
        <Stack
          key={login.machine_id}
          direction="row"
          spacing={1}
          alignItems="center"
          justifyContent="space-between"
          flexWrap="wrap"
          useFlexGap
        >
          <ProviderAccountStatus
            label={
              needsSubscriptionReSignIn(login)
                ? "Sign in again"
                : (status[login.status] ?? "Sign-in needs attention")
            }
            tone={
              login.status === "completed" && !needsSubscriptionReSignIn(login)
                ? "success"
                : "warning"
            }
            detail={[
              machines.find((machine) => machine.id === login.machine_id)?.display_name ||
                login.machine_id,
              login.outdated && isSubscriptionLoginOutdated(login)
                ? `Provider updated ${login.outdated.signed_in_version} → ${login.outdated.installed_version}`
                : isSubscriptionLoginRenewalRequired(login)
                  ? "Sign-in expired"
                  : undefined,
            ]
              .filter(Boolean)
              .join(" · ")}
          />
          <Stack direction="row" spacing={0.5} alignItems="center" flexWrap="wrap" useFlexGap>
            {isSubscriptionLoginRenewalRequired(login) && (
              <Button disabled={disabled || busy} onClick={() => setRenewalMachine(login.machine_id)}>
                Sign in again…
              </Button>
            )}
            {expanded && (
              <SubscriptionLogin
                scope={scope}
                label={label}
                request={login.request_id}
                status={login.status}
                disabled={busy}
                loginAllowed={!disabled}
                onChange={() => void load()}
              />
            )}
          </Stack>
        </Stack>
      ))}
      {expanded && (
        <Stack direction="row" spacing={0.5} flexWrap="wrap" useFlexGap>
          <SubscriptionLogin
            scope={scope}
            label={label}
            disabled={disabled || busy}
            loginAllowed={!disabled}
            {...(page?.logins.find(needsSubscriptionReSignIn)
              ? { machine: page.logins.find(needsSubscriptionReSignIn)!.machine_id }
              : {})}
            startLabel={
              vault !== undefined
                ? shared
                  ? "Sign in again…"
                  : "Sign in…"
                : page?.logins.some(needsSubscriptionReSignIn)
                  ? "Sign in again…"
                  : page?.logins.some((login) => login.status === "completed")
                    ? common ? "Sign in again…" : "Sign in on another Machine…"
                    : "Sign in…"
            }
            onChange={() => {
              void load();
              onSignedIn?.();
            }}
          />
          <Button disabled={busy} onClick={() => void load()}>
            Refresh status
          </Button>
          {page?.next_after_machine && (
            <Button disabled={busy} onClick={() => void load(page.next_after_machine!)}>
              More Machines
            </Button>
          )}
        </Stack>
      )}
      <ConfirmSheet open={renewalMachine !== undefined} onClose={closeRenewal} title={label} wide>
        {renewalMachine !== undefined && (
          <SubscriptionLoginForm
            scope={scope}
            label={label}
            machine={renewalMachine}
            loginAllowed={!disabled}
            onClose={closeRenewal}
          />
        )}
      </ConfirmSheet>
    </Stack>
  );
}
