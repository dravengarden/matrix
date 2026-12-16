import { apiFetchJson } from "./api/httpClient";
import { clearDualStorage, readDualStorage } from "./storageCompat";
import { fetchProviderAccountsRaw, putProviderAccountsRaw } from "./api/providerApi";
import { useEffect, useRef, useState } from "react";
import { latestProviderEntries, useProviderCatalog } from "./providerCatalog";
import { productSessionSignal } from "./productSessionEnd";
import { productSyncPrincipal } from "./productSyncIdentity";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import type { BrowserShareChange } from "./machineBrowser/BrowserShareSettings";
import { browserErrorText } from "./machineBrowser/api";
import { validSubscriptionLabel } from "./subscriptionDisplay";
import {
  type SubscriptionSnapshot as Snapshot,
  acceptsInventory,
  validSubscriptionSnapshot,
  withoutLegacyShareMembers,
} from "./subscriptionAccounts";
import { useNativeAccountUsage } from "./nativeAccountUsage";
export { validSubscriptionSnapshot } from "./subscriptionAccounts";
export { validSubscriptionLabel } from "./subscriptionDisplay";

type Change =
  | { type: "create"; provider_id: string; label: string }
  | { type: "rename"; id: string; label: string }
  | { type: "set_enabled"; id: string; enabled: boolean }
  | { type: "set_default"; provider_id: string; id: string }
  | { type: "set_browser_enabled"; id: string; enabled: boolean }
  | { type: "set_agent_initiated_use"; id: string; value: "allow" | "deny" }
  | BrowserShareChange;
interface Pending {
  operation: string;
  dataset: string;
  expected_revision: number;
  change: Change;
}

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function revision(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}
function text(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

export function validPendingSubscription(value: unknown): value is Pending {
  if (
    !record(value) ||
    !text(value.operation) ||
    !text(value.dataset) ||
    !revision(value.expected_revision) ||
    !record(value.change)
  )
    return false;
  if (
    Object.keys(value).some(
      (key) => !["operation", "dataset", "expected_revision", "change"].includes(key),
    )
  )
    return false;
  const change = value.change;
  const fields =
    change.type === "create"
      ? ["type", "provider_id", "label"]
      : change.type === "rename"
        ? ["type", "id", "label"]
        : change.type === "set_enabled"
          ? ["type", "id", "enabled"]
          : change.type === "set_browser_enabled"
            ? ["type", "id", "enabled"]
            : change.type === "set_agent_initiated_use"
              ? ["type", "id", "value"]
              : change.type === "set_default"
              ? ["type", "provider_id", "id"]
              : change.type === "create_browser_share"
                ? ["type", "label"]
                : change.type === "rename_browser_share"
                  ? ["type", "share_id", "label"]
                  : change.type === "delete_browser_share"
                    ? ["type", "share_id"]
                    : change.type === "set_browser_share"
                      ? ["type", "member", "share_id"]
                      : [];
  if (fields.length === 0 || Object.keys(change).some((key) => !fields.includes(key))) return false;
  switch (change.type) {
    case "create":
      return (
        text(change.provider_id) &&
        typeof change.label === "string" &&
        validSubscriptionLabel(change.label)
      );
    case "rename":
      return (
        text(change.id) && typeof change.label === "string" && validSubscriptionLabel(change.label)
      );
    case "set_enabled":
    case "set_browser_enabled":
      return text(change.id) && typeof change.enabled === "boolean";
    case "set_agent_initiated_use":
      return text(change.id) && (change.value === "allow" || change.value === "deny");
    case "set_default":
      return text(change.provider_id) && text(change.id);
    case "create_browser_share":
      return typeof change.label === "string" && validSubscriptionLabel(change.label);
    case "rename_browser_share":
      return (
        text(change.share_id) &&
        typeof change.label === "string" &&
        validSubscriptionLabel(change.label)
      );
    case "delete_browser_share":
      return text(change.share_id);
    case "set_browser_share":
      return validShareMember(change.member) && (change.share_id === null || text(change.share_id));
    default:
      return false;
  }
}

function validShareMember(value: unknown): boolean {
  return record(value) && Object.keys(value).length === 1 && text(value.account_id);
}

/** A pending change a Web release from before the legacy card retirement
 * saved (a legacy label edit, a card browser switch or a card share
 * membership). Its effect is retired whether or not it committed: the
 * Controller ignores legacy labels and removes every card browser and card
 * share member at start. It is discarded, never retried. */
export function obsoletePendingSubscription(value: unknown): boolean {
  if (!record(value) || !record(value.change)) return false;
  const change = value.change;
  return (
    change.type === "set_legacy_labels" ||
    change.type === "set_legacy_browser_enabled" ||
    (change.type === "set_browser_share" && record(change.member) && text(change.member.card))
  );
}

/** Only explicit domain rejections establish that this mutation did not commit. */
export function subscriptionWriteRejected(status: number, code: string | undefined): boolean {
  return (
    status === 422 &&
    [
      "invalid_account",
      "account_capacity",
      "account_is_default",
      "invalid_provider",
      "account_unavailable",
      "invalid_preferences",
      "account_not_found",
      "account_revoking",
      "invalid_argument",
      "invalid_browser_share",
      "browser_share_capacity",
      "browser_share_not_found",
      "browser_share_family_conflict",
      "browser_share_family_unknown",
      "browser_share_family_bound",
      "browser_share_family_drift",
      "browser_share_changed",
      "browser_share_machine_unsupported",
      "browser_share_machine_unknown",
      "browser_share_reset_pending",
      "browser_navigation_pending",
      "named_account_required",
    ].includes(code ?? "")
  );
}

/** The owner-facing explanation of a definitive refusal. */
export function subscriptionRejectionText(code: string): string {
  return code.startsWith("browser_share_") || code === "browser_navigation_pending"
    ? browserErrorText(code)
    : `Change rejected (${code}). Review the list before trying again.`;
}

export function useSubscriptionManagementController() {
  const { catalog } = useProviderCatalog();
  const providers = latestProviderEntries(catalog?.providers ?? []);
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [error, setError] = useState("");
  const [pending, setPending] = useState<Pending>();
  const [busy, setBusy] = useState(false);
  const [journalReady, setJournalReady] = useState(false);
  const [names, setNames] = useState<Record<string, string>>({});
  const [provider, setProvider] = useState("");
  const [label, setLabel] = useState("");
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<string[]>([]);
  const native = useNativeAccountUsage(snapshot?.registry.revision);
  const lock = useRef(false);
  const alive = useRef(false);
  const loading = useRef(0);
  const owner = productSyncPrincipal();
  const journalKey = `matrix:subscription-write:${owner ?? "unbound"}`;
  const legacyJournalKey = `cowboy:subscription-write:${owner ?? "unbound"}`;
  const live = () =>
    alive.current && !productSessionSignal().aborted && owner === productSyncPrincipal();
  async function load() {
    const sequence = ++loading.current;
    try {
      const response = await fetchProviderAccountsRaw(productSessionSignal());
      if (!response.ok) throw new Error("Could not load subscriptions.");
      const value: unknown = await apiFetchJson(response);
      if (!live() || sequence !== loading.current) return;
      if (!validSubscriptionSnapshot(value, owner)) {
        throw new Error("Account changed. Reload before editing subscriptions.");
      }
      setSnapshot((old) =>
        acceptsInventory(old, value)
          ? withoutLegacyShareMembers(value)
          : old,
      );
    } catch (cause) {
      if (live() && sequence === loading.current) setError(String(cause));
    }
  }
  useEffect(() => {
    alive.current = true;
    try {
      const saved = readDualStorage(journalKey, legacyJournalKey, sessionStorage);
      if (saved) {
        const value: unknown = JSON.parse(saved);
        if (obsoletePendingSubscription(value)) {
          clearDualStorage(journalKey, legacyJournalKey, sessionStorage);
          setError(
            "A pending change to a retired legacy default card was discarded. Legacy cards are retired; nothing needs to be retried.",
          );
        } else if (!validPendingSubscription(value))
          throw new Error("Invalid pending subscription change.");
        else {
          setPending(value);
          setError("A previous change needs reconciliation. Retry sends the same operation.");
        }
      }
      setJournalReady(true);
    } catch {
      setError(
        "Could not read the pending subscription change. Local storage must be available before editing.",
      );
    }
    void load();
    const refresh = (event: Event) => {
      const scopes = (event as CustomEvent<Record<string, number> | undefined>).detail;
      if (!scopes || Object.hasOwn(scopes, "provider_accounts")) void load();
    };
    window.addEventListener(PREFERENCES_CHANGED, refresh);
    return () => {
      alive.current = false;
      ++loading.current;
      window.removeEventListener(PREFERENCES_CHANGED, refresh);
    };
    // This panel belongs to one authenticated product mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const commit = (input: Pending): Promise<boolean> =>
    commitSubscriptionChange(input, {
      lock,
      snapshot,
      journalReady,
      live,
      journalKey,
      legacyJournalKey,
      setBusy,
      setPending,
      setError,
      setLabel,
      setAdding,
      setNames,
      load,
    });
  function save(change: Change): Promise<boolean> {
    if (!snapshot || pending || busy || !journalReady) return Promise.resolve(false);
    return commit({
      operation: crypto.randomUUID(),
      dataset: snapshot.dataset.dataset_id,
      expected_revision: snapshot.registry.revision,
      change,
    });
  }

  return {
    providers,
    snapshot,
    error,
    pending,
    busy,
    journalReady,
    names,
    setNames,
    provider,
    setProvider,
    label,
    setLabel,
    adding,
    setAdding,
    editing,
    setEditing,
    native,
    owner,
    load,
    commit,
    save,
  };
}

async function commitSubscriptionChange(
  input: Pending,
  deps: {
    lock: React.RefObject<boolean>;
    snapshot: Snapshot | undefined;
    journalReady: boolean;
    live: () => boolean;
    journalKey: string;
    legacyJournalKey: string;
    setBusy: (value: boolean) => void;
    setPending: (value: Pending | undefined) => void;
    setError: (value: string) => void;
    setLabel: (value: string) => void;
    setAdding: (value: boolean) => void;
    setNames: React.Dispatch<React.SetStateAction<Record<string, string>>>;
    load: () => Promise<void>;
  },
): Promise<boolean> {
  const {
    lock,
    snapshot,
    journalReady,
    live,
    journalKey,
    legacyJournalKey,
    setBusy,
    setPending,
    setError,
    setLabel,
    setAdding,
    setNames,
    load,
  } = deps;
  if (lock.current || !snapshot || !journalReady || !live()) return false;
  if (input.dataset !== snapshot.dataset.dataset_id) {
    setError("This pending change belongs to another dataset. It will not be submitted.");
    return false;
  }
  lock.current = true;
  setBusy(true);
  try {
    // Persist before sending so remounting or reloading this tab cannot silently
    // replace an uncertain create with a second operation.
    sessionStorage.setItem(journalKey, JSON.stringify(input));
    setPending(input);
    const response = await putProviderAccountsRaw(JSON.stringify(input), productSessionSignal());
    const result = (await apiFetchJson(response)) as { status?: string; error?: { code?: string } };
    if (!live()) return false;
    if (response.ok && result.status === "committed") {
      clearDualStorage(journalKey, legacyJournalKey, sessionStorage);
      setPending(undefined);
      setError("");
      setLabel("");
      if (input.change.type === "create") setAdding(false);
      if (input.change.type === "rename") {
        const id = input.change.id;
        setNames((old) => {
          const next = { ...old };
          delete next[id];
          return next;
        });
      }
      await load();
      return true;
    } else if (response.status === 409 && result.error?.code === "revision_conflict") {
      clearDualStorage(journalKey, legacyJournalKey, sessionStorage);
      setPending(undefined);
      setError(
        "Subscriptions changed elsewhere. Review the refreshed list before applying your change again.",
      );
      await load();
    } else if (subscriptionWriteRejected(response.status, result.error?.code)) {
      clearDualStorage(journalKey, legacyJournalKey, sessionStorage);
      setPending(undefined);
      setError(subscriptionRejectionText(result.error!.code!));
      await load();
    } else {
      setError(
        "The change is not confirmed. Retry uses the same operation; no login or account rotation will run.",
      );
    }
  } catch {
    if (live()) setError("The change is not confirmed. Retry uses the same operation.");
  } finally {
    lock.current = false;
    if (live()) setBusy(false);
  }
  return false;
}
