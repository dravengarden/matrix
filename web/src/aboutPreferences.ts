import { apiFetch, apiFetchJson } from "./api/httpClient";
import { useEffect, useMemo, useRef, useState } from "react";
import { type ClientFailure, classifyMutationFailure, controllerReadSignal, createRecoveringRead, readControllerJson } from "./networkRecovery";
import { productSessionSignal } from "./productSessionEnd";
import { productSyncPrincipal } from "./productSyncIdentity";

export type OrderKey = "usage_order" | "machine_order";
export interface AboutValues {
  usage_order: string[];
  machine_order: string[];
  /** Usage account IDs left out of the Desktop top-bar strip. */
  usage_top_bar_hidden: string[];
  usage_windows?: string[];
}
export interface PreferenceSnapshot { scope: "about"; revision: number; values: AboutValues }
export interface OrderChoice {
  identity_id?: string;
  identity_name?: string;
  id: string;
  name: string;
  /** Quota groups inside a usage account, toggled separately in the top bar. */
  groups?: { id: string; name: string }[];
}
export interface AboutPreferences {
  preferences: PreferenceSnapshot;
  choices: Record<OrderKey, OrderChoice[]>;
  dataset: { dataset_id: string; user_id: string };
}
export const PREFERENCES_CHANGED = "cowboy:preferences-changed";
export const DEFAULT_ABOUT_VALUES: AboutValues = { usage_order: [], machine_order: [], usage_top_bar_hidden: [] };

/** A value stored before a field existed reads without it; fill the default. */
export function withAboutDefaults(snapshot: PreferenceSnapshot): PreferenceSnapshot {
  return { ...snapshot, values: { ...DEFAULT_ABOUT_VALUES, ...snapshot.values } };
}

/** Unknown IDs stay dormant; new items append in their original default order. */
export function orderedItems<T>(items: readonly T[], order: readonly string[], id: (item: T) => string): T[] {
  const rank = new Map(order.map((key, index) => [key, index]));
  return [...items].sort((a, b) => (rank.get(id(a)) ?? Infinity) - (rank.get(id(b)) ?? Infinity));
}

/** The Desktop top-bar usage strip: the Usage order without hidden accounts.
 *  New accounts are not in the hidden list, so they appear until hidden. */
export function topBarUsageItems<T>(items: readonly T[], values: AboutValues, id: (item: T) => string): T[] {
  const hidden = new Set(values.usage_top_bar_hidden);
  return orderedItems(items, values.usage_order, id).filter((item) => !hidden.has(id(item)));
}

/** A quota group inside an account (Antigravity `Gemini 4 Argon`) shares the
 *  hidden list as `<account>::<group>`; both IDs stay in the preference
 *  alphabet, and `::` never occurs inside either. */
export function usageTopBarGroupKey(account: string, group: string): string {
  return `${account}::${group}`;
}

/** The account's groups the top bar shows, in report order. */
export function topBarUsageGroups<T extends { id: string }>(account: string, groups: readonly T[], values: AboutValues): T[] {
  const hidden = new Set(values.usage_top_bar_hidden);
  return groups.filter((group) => !hidden.has(usageTopBarGroupKey(account, group.id)));
}

// The Desktop top bar and About can be open at the same time. Share their
// transport read, not their separate pending layout edits.
let pendingRead: Promise<AboutPreferences> | undefined;
function readAbout(): Promise<AboutPreferences> {
  pendingRead ??= readControllerJson<AboutPreferences>("/api/preferences/about", "Could not load layout preferences")
    .then((next) => {
      if (next.dataset.user_id !== productSyncPrincipal()) throw new Error("Account changed. Reload before editing the layout.");
      return { ...next, preferences: withAboutDefaults(next.preferences) };
    }).finally(() => { pendingRead = undefined; });
  return pendingRead;
}

export function useAboutPreferences(connected: boolean) {
  const [data, setData] = useState<AboutPreferences>();
  const [error, setError] = useState<string>();
  const [loadIssue, setLoadIssue] = useState<ClientFailure>();
  const [saving, setSaving] = useState(false);
  const [pending, setPending] = useState<{ operation: string; scope: "about"; expected_revision: number; changes: Partial<AboutValues> }>();
  const alive = useRef(false);
  const dataRef = useRef(data);
  dataRef.current = data;
  const writing = useRef(false);
  const reader = useMemo(() => createRecoveringRead({
    resource: "about_preferences",
    fallback: "Could not load layout preferences.",
    active: () => alive.current && !productSessionSignal().aborted,
    read: readAbout,
    accept: (next) => setData((old) => !old || next.preferences.revision >= old.preferences.revision ? next : old),
    onFailure: setLoadIssue,
  }), []);
  useEffect(() => {
    alive.current = true;
    const stop = reader.watch();
    const refresh = (event: Event) => {
      const scopes = (event as CustomEvent<Record<string, number> | undefined>).detail;
      if (scopes && (!scopes.about || scopes.about <= (dataRef.current?.preferences.revision ?? -1))) return;
      void reader.invalidate();
    };
    window.addEventListener(PREFERENCES_CHANGED, refresh);
    return () => {
      alive.current = false;
      stop();
      reader.reset();
      window.removeEventListener(PREFERENCES_CHANGED, refresh);
    };
  }, [reader]);
  const previous = useRef(connected);
  useEffect(() => {
    if (connected && !previous.current) void reader.recover("connection_ready");
    previous.current = connected;
  }, [connected, reader]);

  const commit = async (input: NonNullable<typeof pending>): Promise<void> => {
    const current = dataRef.current;
    if (!current || writing.current || productSessionSignal().aborted) return;
    writing.current = true;
    setSaving(true);
    setPending(input);
    setError(undefined);
    try {
      const response = await apiFetch("/api/preferences", {
        expectedStatuses: [409,428],
        method: "PUT", signal: controllerReadSignal(),
        headers: { "Content-Type": "application/json", "x-cowboy-dataset": current.dataset.dataset_id },
        body: JSON.stringify(input),
      });
      const result = await apiFetchJson(response).catch((cause) => {
        if (response.ok) throw cause;
        throw Object.assign(new Error("Could not save layout", { cause }), { cowboyHttpStatus: response.status });
      }) as { preferences?: PreferenceSnapshot; current?: PreferenceSnapshot; error?: { code: string } };
      if (!alive.current || productSessionSignal().aborted) return;
      if (response.status === 409 && result.current) {
        setData((old) => old && result.current!.revision >= old.preferences.revision ? { ...old, preferences: withAboutDefaults(result.current!) } : old);
        setError("Layout changed elsewhere. Your proposed order is kept below. Apply it again to replace the latest order, or discard it.");
        // A rejected CAS has no receipt. Only an explicit retry may use a fresh revision.
        setPending({ ...input, operation: crypto.randomUUID(), expected_revision: result.current.revision });
        return;
      }
      if (!response.ok) throw Object.assign(new Error(result.error?.code ?? "Could not save layout"), { cowboyHttpStatus: response.status });
      if (!result.preferences) throw new Error("Could not confirm layout save");
      setData((old) => old && result.preferences!.revision >= old.preferences.revision ? { ...old, preferences: withAboutDefaults(result.preferences!) } : old);
      setPending(undefined);
    } catch (cause) {
      if (alive.current && !productSessionSignal().aborted) {
        const failure = classifyMutationFailure(cause, "Could not save layout.");
        setError(`${failure.message} Your order is kept; retry uses the same operation.`);
      }
    } finally { writing.current = false; if (alive.current) setSaving(false); }
  };
  return {
    data, error: error ?? loadIssue?.message, writeError: error, loadIssue, saving, pending, read: reader.load,
    save: (changes: Partial<AboutValues>) => data && !pending
      ? commit({ operation: crypto.randomUUID(), scope: "about", expected_revision: data.preferences.revision, changes })
      : Promise.resolve(),
    retry: () => pending ? commit(pending) : reader.load(),
    discard: () => { setPending(undefined); setError(undefined); void reader.load(); },
  };
}

/** Existing Credential and group exclusions remain additive after grouping. */
export function identityWindows(values:AboutValues,id:string,name:string){
 const saved=values.usage_windows?.find(entry=>entry.startsWith(id+"::"))?.split("::");
 const first=saved?.[2]??(/\b(lark|pika)\b/i.test(name)?"W":"5h");
 return {meter:saved?.[1]??"auto",first};
}
