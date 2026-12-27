import { heldReason } from "../../service/serviceFunctions";
import { resources, resourceRows } from "../resourceSections";
import { useEffect, useState } from "react";
import { SETTINGS_V4_INDEX, SETTINGS_V4_SECTIONS } from "../../desktop/controlCenterTabs";
import {
  peekSubscriptionAccounts,
  type SubscriptionAccount,
  useSubscriptionAccounts,
} from "../../subscriptionAccounts";
import { accountProviderLabel, usageAccountId } from "../../usageLimits";

/**
 * Index the *rows* of the Desktop Settings Center, not mounted panels. Many
 * disclosure bodies read the Service when mounted, so searching must not
 * instantiate every section (or start a Provider authentication flow).
 * A disclosure is the searchable destination for its live child panel.
 * Keys are the same stable mnemonics used by the rendered rows.
 */
const settingsRows: Readonly<Record<number, Readonly<Record<string, string>>>> = {
  10: {
    a: "Skills directory configuration Matrix integration review delegation skills MCP servers policy profiles bindings integration",
  },
  11: { a: "Automations revisions approval state" },
  [SETTINGS_V4_INDEX.appearance]: {
    t: "Mode theme appearance system dark light fixed palette",
    b: "Dark theme preview select palette",
    c: "Light theme preview select palette",
    f: "Reading font transcript prose typeface Source Serif 4",
    z: "Font scale size application text density",
    s: "Code font size diff text",
    p: "Padding transcript composer side gutter",
    q: "Leader panel which-key placement",
    w: "Web updates apply downloaded automatic manual",
    x: "Update countdown seconds delay",
  },
  [SETTINGS_V4_INDEX.editor]: {
    m: "Vim modal editing keybindings",
    i: "Leave Insert typed keys Esc jj jk kj",
    v: "Vim config map noremap timeoutlen mappings",
    e: "Source mode literal Markdown live preview",
    d: "Debug mode composer input logs",
    r: "After answering elsewhere return previous session stay",
    b: "Review settings code diff directory font size soft wrap Markdown preview context whitespace diagnostics inlay hints semantic highlighting language intelligence",
    t: "Document translation bilingual Chinese English spec review Codex Luna DeepSeek Gemini model provider reasoning effort cache budget",
  },
  [SETTINGS_V4_INDEX.notifications]: {
    a: "Notification preferences system permission session alerts sound vibration test categories needs input failures tasks finished",
  },
  [SETTINGS_V4_INDEX.agents]: {
    a: "Skills directory and configuration Matrix integration review delegation skills",
    t: "Agent tools context rollover context renewal calls concurrent calls per turn default agent memory tools images automatic recall",
    r: "Review routing automatic reviewer risk tiers economy routine high",
  },
  [SETTINGS_V4_INDEX.providers]: {
    a: "Accounts sign-in OAuth device-code API key subscriptions authentication shared browser groups admission revocation provider",
    s: "Model supply endpoints provider presets OpenRouter Serving Hosts Relace grants custom endpoints",
    c: "Provider catalog signed releases versions update",
    m: "Machine plugin installations signed Provider versions status upgrades rollouts",
  },
  [SETTINGS_V4_INDEX.machines]: {
    a: "Machine inventory projects rollout placement components plugins language intelligence update",
  },
  [SETTINGS_V4_INDEX.usage]: {
    r: "Refresh usage all accounts quota updated collection",
    s: "Status Bar meter window order 5h weekly visible hidden top bar",
  },
  [SETTINGS_V4_INDEX.observability]: {
    p: "Performance SLOs latency p50 p95 p99 frontend performance pilot delivery coverage main-thread stall trends",
    b: "Bugs UI anomalies runtime incidents trace ID code domain severity retention",
    o: "Diagnostic logs usage logs history historical records",
    s: "Storage health capacity rotation retention runtime metrics database daemon cgroup client storage",
  },
  [SETTINGS_V4_INDEX.upgrades]: {
    f: "Fleet Service release Catalog coverage connectivity freeze drift Machine SDK",
    p: "Plugins matrix installed versions desired catalog latest ready rollback digest reconciliation fences SDK compatibility",
    r: "Runtime workers components ACP generation Machine host Zed code adapter leases draining trailing sessions Provider reload Web client bundle service worker",
    t: "Timeline rollout receipts operations install uninstall operation ID needs attention authentication pending",
  },
  [SETTINGS_V4_INDEX.account]: {
    i: "Account identity session protection signed in verification current browser",
    p: "Passkeys periodic verification security",
    s: "Session capacity limits other browsers",
    d: "CLI ACP devices credentials tokens",
    o: "Sign out logout revoke sessions",
    e: "Experiments",
    a: "Runtime metrics About Service client storage sync data",
    m: "Session maintenance",
    t: "Telemetry binding",
    c: "Code buffers cleanup synchronization navigation",
  },
};

function searchTerms(query: string): string[] {
  return query.toLowerCase().trim().split(/\s+/).filter(Boolean);
}

type UsageSearchAccount = Pick<SubscriptionAccount, "id" | "label" | "provider_id" | "revoking">;

/** Stable across a refresh or search filter. Leave the Vim grammar and the
 * Refresh (R) and former Logs (O) mnemonics reserved so account shortcuts
 * stay stable. Extra accounts remain ordinary j/k + Enter motion stops after
 * the alphabet is exhausted. */
export function usageSettingsAccountRows(accounts: readonly UsageSearchAccount[], ready = false) {
  const used = new Set(ready ? "ghjklnurosxyz" : "ghjklnuros");
  return accounts
    .filter((account) => !account.revoking)
    .sort((a, b) => a.label.localeCompare(b.label) || a.id.localeCompare(b.id))
    .map((account) => {
      const candidates =
        account.label.toLowerCase().replace(/[^a-z]/g, "") + "abcdefghijklmnopqrstuvwxyz";
      const shortcut = [...candidates].find((letter) => !used.has(letter));
      if (shortcut) used.add(shortcut);
      const provider = usageAccountId(account.provider_id) ?? account.provider_id;
      return {
        accountId: account.id,
        key: shortcut ?? `usage:${account.id}`,
        shortcut,
        text: `${account.label} ${account.provider_id} ${accountProviderLabel(provider)} provider usage quota credits balance cache metrics windows resets schedule browser`,
      };
    });
}

/** Every consumer, including the keyboard router, sees the same read-only
 * account inventory. Searching never mounts the usage/reset/browser panels. */
export function matchingSettingsRows(
  section: number,
  query: string,
  localOwner = false,
  accounts?: readonly UsageSearchAccount[],
  ready = false,
): string[] {
  const terms = searchTerms(query);
  const title =
    (ready ? resources.find((r) => r.index === section)?.label : undefined) ??
    SETTINGS_V4_SECTIONS[section] ??
    "";
  const rows =
    ready && section === SETTINGS_V4_INDEX.agents
      ? { ...settingsRows[section], a: "Agent defaults revisions replace routes" }
      : ready && section === 11
        ? {}
        : (settingsRows[section] ?? {});
  const entries =
    localOwner && section === SETTINGS_V4_INDEX.account
      ? Object.entries(rows)
          .filter(([key]) => !"psdo".includes(key))
          .map(
            ([key, text]) =>
              [
                key,
                key === "i"
                  ? `${text} local owner passkeys session capacity CLI ACP devices credentials sign out logout authentication disabled`
                  : text,
              ] as const,
          )
      : section === SETTINGS_V4_INDEX.usage
        ? [
            ...usageSettingsAccountRows(
              accounts ?? peekSubscriptionAccounts()?.registry.accounts ?? [],
              ready,
            ).map(({ key, text }) => [key, text] as const),
            ...Object.entries(rows),
          ]
        : Object.entries(rows);
  const selectors = ready
    ? resourceRows(section).map((row) => [row.shortcut, row.text] as const)
    : [];
  return [...selectors, ...entries].flatMap(([key, text]) =>
    terms.every((term) => `${title} ${text}`.toLowerCase().includes(term)) ? [key] : [],
  );
}

export function settingsOrder(ready: boolean) {
  return ready
    ? [...resources.map((r) => r.index), 0, 1, 2, 7, 8, 9]
    : SETTINGS_V4_SECTIONS.map((_, i) => i);
}
export function matchingSettingsSections(
  query: string,
  localOwner = false,
  accounts?: readonly UsageSearchAccount[],
  ready = false,
): number[] {
  return settingsOrder(ready).flatMap((index) =>
    matchingSettingsRows(index, query, localOwner, accounts, ready).length ? [index] : [],
  );
}

export function useSettingsSearch(
  section: number,
  setSection: (value: number) => void,
  localOwner: boolean,
  ready = false,
) {
  // Keep the search index live for named usage accounts even when a
  // different section is open. This is the shared owner-scoped inventory,
  // not a mount of the collection or account action panels.
  const [query, setQuery] = useState("");
  const { data: accountInventory } = useSubscriptionAccounts(
    !heldReason("settings.usage") && (!ready || Boolean(query)),
  );
  const matches = matchingSettingsSections(
    query,
    localOwner,
    accountInventory?.registry.accounts ?? [],
    ready,
  );
  const sectionMatches = matches.includes(section);
  const firstMatch = matches[0];
  useEffect(() => {
    if (query && !sectionMatches && firstMatch !== undefined) setSection(firstMatch);
  }, [firstMatch, query, sectionMatches, setSection]);

  function changeQuery(next: string) {
    setQuery(next);
    const sections = matchingSettingsSections(
      next,
      localOwner,
      accountInventory?.registry.accounts ?? [],
      ready,
    );
    if (!sections.includes(section) && sections[0] !== undefined) setSection(sections[0]);
  }
  return { query, setQuery, matches, sectionMatches, changeQuery };
}

export function nextSettingsMatch(matches: number[], current: number, direction: -1 | 1): number {
  if (matches.length === 0) return current;
  const index = matches.indexOf(current);
  if (index < 0) return direction === 1 ? matches[0]! : matches.at(-1)!;
  return matches[(index + direction + matches.length) % matches.length]!;
}

/** Ordered values clamp, segmented unordered values cycle. If a saved value
 * is no longer offered, enter the available list from the requested edge. */
export function nextSettingsValueIndex(
  current: number,
  count: number,
  direction: -1 | 1,
  cyclic = false,
): number {
  if (count <= 0) return -1;
  if (current < 0 || current >= count) return direction === 1 ? 0 : count - 1;
  return cyclic
    ? (current + direction + count) % count
    : Math.max(0, Math.min(count - 1, current + direction));
}
