import { apiFetchJson } from "./api/httpClient";
import { fetchProviderAccountsRaw } from "./api/providerApi";
import { useEffect, useState } from "react";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import { useNativeAccountUsage } from "./nativeAccountUsage";
import { currentSessions, loadUsageSnapshot, useStoreSelector } from "./store";
import type { SessionMeta } from "./protocol";
import { subscriptionQuotaHint } from "./usageLimits";
import { accountServes, peekSubscriptionAccounts, providerDefault } from "./subscriptionAccounts";
import {
  type ControlledAccounts,
  loadedAccountControl,
  namedOnlyProvider,
  pickerUnavailableReason,
  signInObservation,
  validAccountControls,
} from "./accountControls";

interface Account {
  id: string;
  provider_id: string;
  label: string;
  enabled: boolean;
}
interface Accounts extends ControlledAccounts {
  registry: { accounts: Account[]; defaults: Record<string, string> };
  session_admission: string;
  session_providers?: string[];
  portable_scopes?: string[][];
  retired_default_providers?: string[];
}

/** Whether `provider` has no default (Service) account to choose: a
 * named-only Provider, or one whose legacy default card is retired. */
export function noDefaultAccount(data: Accounts | undefined, provider: string): boolean {
  return (
    namedOnlyProvider(data, provider) ||
    data?.retired_default_providers?.includes(provider) === true
  );
}

export function providerSubscriptionEnabled(
  data: { session_admission: string; session_providers?: string[] } | undefined,
  provider: string,
): boolean {
  return (
    data?.session_admission === "enabled" && data.session_providers?.includes(provider) === true
  );
}

/** Login state from the shared cached account observations (no Provider
 *  request). Only definite sign-in states disable a choice; transient Machine
 *  or quota conditions do not, and creation still rechecks the exact Machine. */
const LOGIN_REASONS: Record<string, string> = {
  native_login_outdated: "Sign in again: the Provider was updated",
  native_login_required: "Not signed in on a Machine",
  native_login_pending: "Sign-in not finished: finish or cancel it",
};
export function subscriptionLoginReason(
  observations: readonly { account_id: string; provider_id: string; reason?: string }[],
  provider: string,
  id: string,
): string | undefined {
  if (id === "default") return undefined;
  const reason = observations.find(
    (item) => item.account_id === id && item.provider_id === provider,
  )?.reason;
  return reason ? LOGIN_REASONS[reason] : undefined;
}

/** A named-only Provider's account is choosable only on a confirmed sign-in:
 * a missing or inconclusive observation disables it too. */
export function namedOnlyLoginReason(
  observations: readonly {
    account_id: string;
    provider_id: string;
    reason?: string;
    available?: boolean;
    signed_in?: boolean;
  }[],
  provider: string,
  id: string,
): string | undefined {
  const observation = observations.find(
    (item) => item.account_id === id && item.provider_id === provider,
  );
  if (signInObservation(observation) === "signed_in") return undefined;
  return (
    (observation?.reason ? LOGIN_REASONS[observation.reason] : undefined) ?? "Sign-in not confirmed"
  );
}

export function subscriptionAllowed(
  data: Accounts | undefined,
  provider: string,
  choice: string,
): boolean {
  if (!data) return false;
  // A named-only Provider (Antigravity) has no default account.
  if (namedOnlyProvider(data, provider) && (!choice || choice === "default")) return false;
  const id = choice || providerDefault(data, provider) || "default";
  // Nor does a Provider whose legacy default card is retired.
  if (id === "default") return !noDefaultAccount(data, provider);
  return (
    providerSubscriptionEnabled(data, provider) &&
    data.registry.accounts.some(
      (account) =>
        account.id === id && accountServes(data, account.provider_id, provider) && account.enabled,
    )
  );
}

function subscriptionUnavailableReason(
  data: Accounts | undefined,
  provider: string,
  id: string,
): string | undefined {
  if (id === "default") return undefined;
  const account = data?.registry.accounts.find(
    (account) => account.id === id && accountServes(data, account.provider_id, provider),
  );
  if (!account) return "Account unavailable";
  if (!account.enabled) return "Account disabled";
  if (data?.session_admission !== "enabled") return "Session access not enabled";
  if (!data.session_providers?.includes(provider))
    return "Additional accounts not supported by this Provider";
  return undefined;
}

/** The choosable accounts of the picker. A named-only Provider lists only
 * its named accounts: admitted, signed-in, `ok` ones enabled, every other
 * one disabled with its reason. */
export function subscriptionChoices(
  data: Accounts | undefined,
  provider: string,
  loginReason: (id: string) => string | undefined,
  now = Date.now(),
) {
  const accounts =
    data?.registry.accounts.filter((account) =>
      accountServes(data, account.provider_id, provider),
    ) ?? [];
  const namedOnly = namedOnlyProvider(data, provider);
  const defaultId = providerDefault(data, provider) ?? "default";
  return [
    ...(noDefaultAccount(data, provider) ? [] : [{ id: "default", label: "Existing account" }]),
    ...accounts,
  ].map((account) => ({
    ...account,
    label: `${account.label}${data && !namedOnly && account.id === defaultId ? " · Default" : ""}`,
    reason:
      subscriptionUnavailableReason(data, provider, account.id) ??
      (namedOnly
        ? pickerUnavailableReason(
            loadedAccountControl(data, account.id),
            loginReason(account.id),
            now,
          )
        : loadedAccountControl(data, account.id)?.state === "blocked"
          ? pickerUnavailableReason(
              loadedAccountControl(data, account.id),
              loginReason(account.id),
              now,
            )
          : loginReason(account.id)),
  }));
}

/** A named-only Provider's only usable account, which the picker preselects;
 * empty while none or several are choosable. */
export function soleChoosableAccount(
  data: Accounts | undefined,
  provider: string,
  loginReason: (id: string) => string | undefined,
  now = Date.now(),
): string {
  if (!data) return "";
  const usable = subscriptionChoices(data, provider, loginReason, now).filter(
    (account) => !account.reason,
  );
  return usable.length === 1 ? usable[0]!.id : "";
}

interface SwitchPreference {
  sessions: readonly Pick<SessionMeta, "provider" | "provider_account_id" | "created_at_ms" | "system" | "trashed_at_ms">[];
  saved: string;
}

/** Replace/Fork keeps a usable saved target. For a new installation, rank
 * only enabled picker entries by the newest session for this Provider. */
export function switchAccount(
  data: Accounts | undefined,
  provider: string,
  observations: Parameters<typeof namedOnlyLoginReason>[0],
  { sessions, saved }: SwitchPreference,
): string {
  if (!data) return "";
  const namedOnly = namedOnlyProvider(data, provider);
  const choices = subscriptionChoices(data, provider, (id) => {
    // Restoring a saved choice follows the same rules as a manual pick.
    // A new named selection needs positive sign-in evidence.
    if (id === "default" || (id === saved && !namedOnly)) {
      return subscriptionLoginReason(observations, provider, id);
    }
    return namedOnlyLoginReason(observations, provider, id);
  });
  const usable = new Set(choices.filter((item) => !item.reason).map((item) => item.id));
  if (usable.has(saved)) return saved;
  let result = usable.values().next().value ?? "";
  if (usable.size < 2) return result;
  let newest = -1;
  for (const session of sessions) {
    if (session.provider !== provider || session.system || session.trashed_at_ms !== undefined) continue;
    const id = session.provider_account_id || "default";
    const at = session.created_at_ms ?? 0;
    if (usable.has(id) && at > newest) {
      newest = at;
      result = id;
    }
  }
  return result;
}

/** One shared creation field for desktop and mobile; never selects a Machine. */
export function useSessionSubscription(
  active: boolean,
  provider: string,
  preference?: string | SwitchPreference,
) {
  const preferred = typeof preference === "string" ? preference : undefined;
  const [data, setData] = useState<Accounts>();
  const [error, setError] = useState(false);
  const [revision, refresh] = useState(0);
  const [selection, select] = useState({ provider: "", id: "" });
  const choice = selection.provider === provider ? selection.id : "";
  const native = useNativeAccountUsage();
  const loadNative = native.load;
  // One shared cached read (deduplicated across surfaces) when choosing.
  useEffect(() => {
    if (active) void loadNative();
  }, [active, loadNative]);
  const snapshotLoaded = useStoreSelector((state) => state.usage !== null);
  useEffect(() => {
    if (active && !snapshotLoaded) void loadUsageSnapshot().catch(() => undefined);
  }, [active, snapshotLoaded]);
  const loginReason = (id: string) =>
    namedOnlyProvider(data, provider)
      ? namedOnlyLoginReason(native.accounts, provider, id)
      : subscriptionLoginReason(native.accounts, provider, id);
  // Cached named-account observations only; shown to help choose, never to
  // pick or rotate an account automatically.
  const quota = (id: string) =>
    subscriptionQuotaHint(
      id === "default"
        ? undefined
        : native.accounts.find((item) => item.account_id === id && item.provider_id === provider)
            ?.usage,
    );
  // A usable preferred account (the directory's latest session) precedes the
  // registry default; an unavailable one falls back instead of blocking.
  const namedOnly = namedOnlyProvider(data, provider);
  const hinted =
    !namedOnly &&
    preferred &&
    subscriptionAllowed(data, provider, preferred) &&
    !loginReason(preferred)
      ? preferred
      : "";
  // Resolve the default in this snapshot. Creation must submit the exact
  // account shown in the field, even if another client changes the default.
  // Create keeps its sole-account rule for named-only Providers.
  const value =
    choice ||
    hinted ||
    (typeof preference === "object"
      ? switchAccount(data, provider, native.accounts, preference)
      : data && !namedOnly
        ? providerDefault(data, provider) || (noDefaultAccount(data, provider) ? "" : "default")
        : soleChoosableAccount(data, provider, loginReason));
  useEffect(() => {
    if (!active) return;
    const changed = (event: Event) => {
      const scopes = (event as CustomEvent<Record<string, number> | undefined>).detail;
      if (!scopes || Object.hasOwn(scopes, "provider_accounts")) refresh((current) => current + 1);
    };
    window.addEventListener(PREFERENCES_CHANGED, changed);
    return () => window.removeEventListener(PREFERENCES_CHANGED, changed);
  }, [active]);
  useEffect(() => {
    if (!active) {
      setData(undefined);
      select({ provider: "", id: "" });
      return;
    }
    const abort = new AbortController();
    setError(false);
    // Show the page's shared inventory at once; this exact read replaces it.
    setData(peekSubscriptionAccounts() as Accounts | undefined);
    void fetchProviderAccountsRaw(abort.signal)
      .then(async (response) => {
        if (!response.ok) throw new Error("unavailable");
        const next = (await apiFetchJson(response)) as Accounts;
        if (
          !Array.isArray(next.registry?.accounts) ||
          !next.registry.defaults ||
          typeof next.registry.defaults !== "object" ||
          Array.isArray(next.registry.defaults) ||
          !Object.values(next.registry.defaults).every((id) => typeof id === "string") ||
          !next.registry.accounts.every(
            (account) =>
              account &&
              typeof account.id === "string" &&
              typeof account.provider_id === "string" &&
              typeof account.label === "string" &&
              typeof account.enabled === "boolean",
          ) ||
          typeof next.session_admission !== "string" ||
          (next.session_providers !== undefined &&
            (!Array.isArray(next.session_providers) ||
              !next.session_providers.every((id) => typeof id === "string"))) ||
          (next.portable_scopes !== undefined &&
            (!Array.isArray(next.portable_scopes) ||
              !next.portable_scopes.every(
                (scope) => Array.isArray(scope) && scope.every((id) => typeof id === "string"),
              ))) ||
          (next.named_only_providers !== undefined &&
            (!Array.isArray(next.named_only_providers) ||
              !next.named_only_providers.every((id) => typeof id === "string"))) ||
          (next.account_controls !== undefined && !validAccountControls(next.account_controls))
        )
          throw new Error("invalid response");
        if (!abort.signal.aborted) setData(next);
      })
      .catch(() => {
        if (!abort.signal.aborted) setError(true);
      });
    return () => abort.abort();
  }, [active, revision]);
  return {
    value,
    data,
    error,
    provider,
    hinted: !choice && Boolean(hinted),
    /** The user picked a subscription instead of the default. */
    chosen: Boolean(choice),
    allowed:
      (Boolean(value) &&
        subscriptionAllowed(data, provider, value) &&
        !(namedOnly
          ? pickerUnavailableReason(loadedAccountControl(data, value), loginReason(value))
          : loadedAccountControl(data, value)?.state === "blocked"
            ? pickerUnavailableReason(loadedAccountControl(data, value), loginReason(value))
            : loginReason(value))) ||
      (error && value === "default" && !noDefaultAccount(data, provider)),
    loginReason,
    quota,
    select: (id: string) => select({ provider, id }),
    retry: () => refresh((current) => current + 1),
  };
}

export function useSwitchSubscription(provider: string, saved: string, enabled = true) {
  // Snapshot recency so unrelated session updates cannot change an open draft.
  const [sessions] = useState(currentSessions);
  return useSessionSubscription(enabled, provider, { sessions, saved });
}
