import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { appSettingsFromEvent, OPEN_APP_SETTINGS_EVENT } from "../../appSettings";
import { settingsV4Section } from "../../desktop/controlCenterTabs";
import { openDesktopUsage } from "../../desktop/DesktopTopBarControls";
import type { SubscriptionSnapshot } from "../../subscriptionAccounts";
import { testFirstPartyHostPlugins } from "../../testFirstPartyHostInventory.test";
import type { UsageAccountCard } from "../../usageAccounts";
import { applyUsageHostPlugins } from "../../usageHostMap";
import { creditMoney } from "../../usageCreditDetails";
import type { UsageLimit } from "../../usageLimits";
import { uiSize } from "../../ui/tokens/designTokens";
import {
  matchingSettingsRows,
  matchingSettingsSections,
  usageSettingsAccountRows,
} from "./settingsSearch";
import { UsageQuotaAccountActions } from "./UsageQuotaAccountActions";
import {
  accountUsageCreditFacts,
  accountUsageReading,
  UsageAccountFacts,
  UsageAccountRow,
  UsageMeter,
} from "./UsageQuotasSection";

const NOW = Date.UTC(2026, 11, 7, 12);
const registry = [
  { id: "pika", provider_id: "codex", label: "Pika", enabled: true, browser_enabled: true },
  { id: "husky", provider_id: "antigravity", label: "Husky", enabled: true },
  { id: "lark", provider_id: "claude-code", label: "Lark", enabled: true, browser_enabled: true },
  { id: "mole", provider_id: "codex-deepseek", label: "Mole", enabled: true },
  { id: "retiring", provider_id: "codex", label: "Retiring", enabled: false, revoking: true },
];

function pika(): UsageAccountCard {
  return {
    id: "pika",
    group: "openai",
    providerId: "codex",
    title: "Pika",
    subtitle: "OpenAI · Default",
    usage: {
      provider: "openai",
      status: "available",
      source: "fixture",
      observed_at_ms: NOW - 60_000,
      rate_limits: {
        rateLimits: {
          primary: { usedPercent: 0, windowDurationMins: 300, resetsAt: (NOW + 3600_000) / 1000 },
          secondary: {
            usedPercent: 95,
            windowDurationMins: 10080,
            resetsAt: (NOW + 86_400_000) / 1000,
          },
        },
        usageCredits: {
          balanceMinor: 0,
          balanceCurrency: "USD",
          spentMinor: 0,
          monthlyLimitMinor: 0,
        },
        rateLimitResetCredits: {
          availableCount: 1,
          credits: [
            {
              id: "grant",
              status: "available",
              title: "Weekly reset",
              expiresAt: (NOW + 7200_000) / 1000,
            },
          ],
        },
      },
    },
  };
}

test("headless usage dispatches the Settings info deep link; legacy controls keep their own dialog", async () => {
  const opened: ReturnType<typeof appSettingsFromEvent>[] = [];
  let legacy = 0;
  const onOpen = (event: Event) => opened.push(appSettingsFromEvent(event));
  globalThis.addEventListener(OPEN_APP_SETTINGS_EVENT, onOpen);
  try {
    openDesktopUsage(true, () => legacy++);
    assert.deepEqual(opened, [{ tab: "info" }]);
    assert.equal(settingsV4Section(opened[0]!.tab!, "agent"), 6);
    assert.equal(legacy, 0);
    openDesktopUsage(false, () => legacy++);
    assert.equal(legacy, 1);
    assert.equal(opened.length, 1);
  } finally {
    globalThis.removeEventListener(OPEN_APP_SETTINGS_EVENT, onOpen);
  }
  // Both the strip click and the leader command execute the same registered
  // command, whose fallback is now the deep link, not DesktopUsageModal.
  const [topbar, status, operational, center] = await Promise.all([
    readFile(new URL("../../desktop/DesktopTopBarControls.tsx", import.meta.url), "utf8"),
    readFile(new URL("../../desktop/DesktopStatusLine.tsx", import.meta.url), "utf8"),
    readFile(new URL("./OperationalSections.tsx", import.meta.url), "utf8"),
    readFile(new URL("./DesktopSettingsCenter.tsx", import.meta.url), "utf8"),
  ]);
  assert.match(status, /commands\.execute\("topbar\.usage"/);
  assert.match(topbar, /id: "topbar\.usage"[\s\S]*?controls\.onOpenUsage\(\)/);
  assert.match(topbar, /openDesktopUsage\(headless, \(\) => setOpenSurface\("usage"\)\)/);
  assert.match(topbar, /!headless && usageOpen && \(/);
  assert.match(center, /<UsageQuotas \/>/);
  assert.match(operational, /<UsageQuotasSection \/>/);
  const usageSource = await readFile(new URL("./UsageQuotasSection.tsx", import.meta.url), "utf8");
  assert.doesNotMatch(usageSource, /UsageLogs|Usage logs/);
  assert.doesNotMatch(operational, /UsageInfoSection/);
});

test("account disclosures are flat, have live row mnemonics and mount every window only when open", () => {
  const account = pika();
  const reading = accountUsageReading(account, NOW);
  const entry = usageSettingsAccountRows(registry).find((row) => row.accountId === account.id)!;
  assert.equal(reading.tightest?.label, "Weekly");
  assert.equal(reading.tightest?.remaining, 5);
  const details = createElement(UsageAccountFacts, { account, reading, now: NOW });
  const render = (open: boolean) =>
    renderToStaticMarkup(
      createElement(UsageAccountRow, {
        account,
        reading,
        entry,
        open,
        onToggle: () => {},
        children: details,
      }),
    );

  const closed = render(false);
  assert.match(closed, /data-usage-account="pika"/);
  assert.match(closed, /data-settings-row="true"/);
  assert.match(closed, /data-settings-card-toggle="true"/);
  assert.match(closed, /data-settings-shortcut="p"/);
  assert.match(closed, /aria-expanded="false"/);
  assert.match(closed, />Pika<\/span>/);
  assert.match(closed, />W 5%<\/span>/);
  assert.match(closed, /data-usage-meter="error"/);
  assert.doesNotMatch(
    closed,
    /OpenAI · Default|MuiCard-root|MuiLinearProgress|data-settings-card-body|Weekly reset/,
  );
  assert.equal((closed.match(/role="meter"/g) ?? []).length, 1);

  const expanded = render(true);
  assert.match(expanded, /aria-expanded="true"/);
  assert.match(expanded, /data-settings-card-body="true"/);
  assert.match(expanded, />5h<\/span>/);
  assert.match(expanded, /Resets in 1h 0m/);
  assert.match(expanded, /Resets in 1d 0h/);
  assert.match(expanded, /Weekly reset/);
  assert.match(expanded, /1 available/);
  assert.equal((expanded.match(/role="meter"/g) ?? []).length, 3);
  assert.doesNotMatch(
    expanded,
    /minor units · currency not reported|MuiCard-root|MuiLinearProgress/,
  );
});

test("a compact meter uses a four-design-pixel semantic track and mono remaining reading", () => {
  for (const [remaining, tone] of [
    [5, "error"],
    [25, "warning"],
    [100, "success"],
  ] as const) {
    const limit: UsageLimit = { id: "w", label: "5h", remaining };
    const markup = renderToStaticMarkup(createElement(UsageMeter, { limit }));
    assert.match(markup, new RegExp(`data-usage-meter="${tone}"`));
    assert.ok(markup.includes(`--cb-status-${tone}-solid`));
    assert.ok(markup.includes(`height:${uiSize(4)}`));
    assert.match(markup, /font-variant-numeric:tabular-nums/);
    assert.match(markup, new RegExp(`5h ${remaining}%`));
    assert.match(markup, new RegExp(`aria-valuenow="${remaining}"`));
  }
});

test("credit facts retain reported zeros and grant details, not unreported currency placeholders", () => {
  const facts = accountUsageCreditFacts(pika(), undefined);
  assert.ok(facts.some((fact) => fact.label === "Balance" && fact.value === creditMoney(0, "USD")));
  assert.ok(
    facts.some((fact) => fact.label === "Weekly reset" && fact.value.startsWith("Expires ")),
  );
  assert.ok(!facts.some((fact) => fact.value.includes("currency not reported")));
});

test("metered accounts render the registered balance, not an invented quota", () => {
  applyUsageHostPlugins(testFirstPartyHostPlugins());
  const account: UsageAccountCard = {
    id: "mole",
    title: "Mole",
    group: "deepseek",
    providerId: "codex-deepseek",
    subtitle: "DeepSeek · Default",
    usage: {
      provider: "deepseek",
      status: "available",
      source: "fixture",
      observed_at_ms: NOW,
      account: { balanceInfos: [{ currency: "USD", total_balance: "18.42" }] },
    },
  };
  const reading = accountUsageReading(account, NOW);
  assert.equal(
    reading.balance,
    new Intl.NumberFormat(undefined, { style: "currency", currency: "USD" }).format(18.42),
  );
  assert.equal(reading.tightest, undefined);
  const markup = renderToStaticMarkup(
    createElement(UsageAccountRow, {
      account,
      reading,
      entry: usageSettingsAccountRows(registry).find((row) => row.accountId === account.id)!,
      open: false,
      onToggle: () => {},
    }),
  );
  assert.match(markup, /18\.42/);
  assert.doesNotMatch(markup, /role="meter"|DeepSeek · Default/);
});

test("usage row search follows registry identity and allocates unique non-motion mnemonics", () => {
  applyUsageHostPlugins(testFirstPartyHostPlugins());
  const rows = usageSettingsAccountRows(registry);
  assert.deepEqual(
    rows.map((row) => row.accountId),
    ["husky", "lark", "mole", "pika"],
  );
  assert.deepEqual(rows, usageSettingsAccountRows([...registry].reverse()));
  const keys = matchingSettingsRows(6, "", false, registry);
  assert.equal(keys.length, 6);
  assert.ok(keys.includes("s"));
  assert.equal(new Set(keys).size, keys.length);
  assert.ok(keys.every((key) => !"ghjklnu".includes(key)));
  assert.deepEqual(matchingSettingsRows(6, "Pika", false, registry), ["p"]);
  assert.deepEqual(matchingSettingsRows(6, "Husky quota", false, registry), [rows[0]!.key]);
  assert.deepEqual(matchingSettingsSections("Husky", false, registry), [6]);
  assert.deepEqual(matchingSettingsRows(6, "refresh usage", false, registry), ["r"]);
  assert.deepEqual(matchingSettingsRows(6, "usage logs", false, registry), []);
  assert.deepEqual(matchingSettingsRows(6, "Retiring", false, registry), []);
  const crowded = usageSettingsAccountRows(
    Array.from({ length: 30 }, (_, i) => ({
      id: `id-${i}`,
      provider_id: "codex",
      label: `Lark ${i}`,
    })),
  );
  assert.equal(new Set(crowded.map(({ key }) => key)).size, 30);
  assert.ok(crowded.some((row) => row.shortcut === undefined));
});

test("disclosed compact actions use the existing shared browser and reset admission", () => {
  applyUsageHostPlugins(testFirstPartyHostPlugins());
  const snapshot: SubscriptionSnapshot = {
    dataset: { user_id: "owner", dataset_id: "fixture" },
    registry: { accounts: registry, revision: 1, defaults: {} },
    session_admission: "not_enabled",
    machine_browser: "enabled",
    browser_shares: [
      {
        share_id: "group",
        label: "Otter",
        revision: 1,
        created_ms: 1,
        deleting: false,
        members: [
          { member: { account_id: "pika" }, account_id: "pika", family: "openai" },
          { member: { account_id: "lark" }, account_id: "lark", family: "anthropic" },
        ],
      },
    ],
  };
  const card = pika();
  const render = (supported: boolean, scheduled = false, notice?: "paused" | "withdrawn") =>
    renderToStaticMarkup(
      createElement(UsageQuotaAccountActions, {
        account: {
          ...card,
          native: {
            account_id: card.id,
            provider_id: "codex",
            available: true,
            refreshing: false,
            usage: card.usage,
            resets_supported: supported,
            ...(scheduled ? { reset_schedule: { fire_at_ms: NOW + 3_600_000 } } : {}),
            ...(notice ? { reset_notice: { kind: notice, message: `It is ${notice}.` } } : {}),
          },
        },
        snapshot,
        now: NOW,
        refreshing: false,
        onRefresh: async () => {},
        onUsageChanged: async () => {},
      }),
    );
  const supported = render(true);
  for (const label of [
    "Refresh account",
    "Shared browser",
    "Group Otter",
    "Reset / schedule",
    "Prompt cache &amp; activity",
  ]) {
    assert.ok(supported.includes(label), label);
  }
  assert.match(supported, /data-ui-action="subtle"/);
  assert.doesNotMatch(supported, /MuiButton-root|data-account-cache-metrics/);
  assert.doesNotMatch(render(false), /Reset \/ schedule/);
  const pending = render(false, true);
  assert.match(pending, /Cancel scheduled reset/);
  assert.match(pending, /Reset scheduled/);
  assert.doesNotMatch(pending, /Reset \/ schedule/);
  assert.doesNotMatch(pending, /It is/);
  assert.match(render(true, true, "paused"), /It is paused\./);
  assert.match(render(true, false, "paused"), /It is paused\./);
  assert.match(render(false, false, "withdrawn"), /It is withdrawn\./);
});

function passiveMarkup(provider: string, passive: unknown, reason?: string) {
  const account = pika();
  account.providerId = provider;
  account.usage = { provider, status: "unavailable", source: "", observed_at_ms: 0 };
  account.native = Object.assign(
    { account_id: account.id, provider_id: provider, refreshing: false, reason },
    { passive },
  );
  const reading = accountUsageReading(account, NOW);
  const entry = usageSettingsAccountRows(registry).find((row) => row.accountId === account.id)!;
  return renderToStaticMarkup(
    createElement(UsageAccountRow, {
      account,
      reading,
      entry,
      open: true,
      onToggle: () => {},
      children: createElement(UsageAccountFacts, { account, reading, now: NOW }),
    }),
  );
}

test("passive API rows and windows distinguish estimates from observed capacity", () => {
  const window = {
    turns: 2,
    input: 1500,
    cached_read: 600,
    cache_share_pct: 40,
    uncached_input: 600,
    cache_write: 300,
    write_5m: 0,
    write_1h: 300,
    output: 500,
    estimated_usd: 0.128,
  };
  const data = {
    source: "passive_observed",
    today: window,
    days_7: window,
    days_30: window,
    rate_limit: {
      status: 200,
      observed_at: "2026-12-13T12:00:00Z",
      headers: {
        "anthropic-ratelimit-requests-remaining": "0",
        "anthropic-ratelimit-tokens-remaining": "5000",
        "anthropic-ratelimit-requests-reset": "2026-12-13T12:01:00Z",
      },
    },
    last_429: { observed_at: "2026-12-13T11:00:00Z", retry_after: "90" },
  };
  const view = passiveMarkup("matrix-pi-anthropic", data);
  assert.match(view, /30d · est\. \$0\.13 · 2K tokens · 40% cached/);
  assert.match(view, /0 requests · 5K tokens/);
  assert.match(view, /Today \(UTC\) · 2 turns/);
  assert.match(view, /7 days · 2 turns/);
  assert.match(view, /0 5m · 300 1h/);
  assert.match(view, /Observed HTTP 200/);
  assert.match(view, /reset 2026-12-13T12:01:00Z/);
  assert.match(view, /90 · 2026-12-13T11:00:00Z/);
  assert.doesNotMatch(view, /Balance|Not reported|No quota/);
  const gemini = passiveMarkup("matrix-pi-gemini", data);
  assert.match(gemini, /30d · 2K tokens · 40% cached/);
  assert.doesNotMatch(gemini, /\$0\.13|USD|Observed HTTP/);
});

test("empty passive windows keep OpenAI throttling visible and failed reads distinct", () => {
  const view = passiveMarkup("matrix-pi-openai", {
    source: "passive_observed",
    days_30: { turns: 0 },
    rate_limit: {
      status: 429,
      observed_at: "2026-12-13T12:00:00Z",
      headers: { "x-ratelimit-remaining-tokens": "42", "x-ratelimit-reset-requests": "2m3.5s" },
    },
  });
  assert.match(view, /No turns observed/);
  assert.match(view, /42 tokens/);
  assert.match(view, /reset 2m3.5s/);
  assert.match(view, /Observed HTTP 429/);
  const failed = passiveMarkup("matrix-pi-openai", undefined, "passive_usage_unavailable");
  assert.match(failed, /Usage unavailable/);
  assert.doesNotMatch(failed, /No turns observed/);
});

test("passiveSpendEntriesFromCards projects Usage snapshot spend_entries including $0.00 reported and unknown costs into PassiveSpendPanel", async () => {
  const { passiveSpendEntriesFromCards } = await import("./passiveUsage");
  const { PassiveSpendPanel } = await import("../../supply/PassiveSpendPanel");
  const entries = passiveSpendEntriesFromCards([pika()], {
    refreshed_at_ms: NOW,
    next_refresh_at_ms: NOW + 60_000,
    refresh_interval_ms: 60_000,
    providers: [],
    passive: {
      spend_entries: [
        {
          receipt_id: "rcpt-zero",
          contribution_key: "turn:1",
          account_id: "acc-or",
          account_label: "OpenRouter Main",
          provider_key: "openrouter",
          provider_label: "OpenRouter",
          model_id: "mdl-1",
          model_label: "Claude Opus",
          downstream_host: "anthropic",
          cost_provenance: "reported",
          cost_usd_micros: 0,
          billing_mode: "api_usd",
          charge_kind: "turn",
          recorded_at_ms: NOW,
        },
        {
          receipt_id: "rcpt-unknown",
          contribution_key: "turn:2",
          account_id: "acc-custom",
          account_label: "Custom Lab",
          provider_key: "custom-lab",
          cost_provenance: "unknown",
          cost_usd_micros: null,
          billing_mode: "api_usd",
          charge_kind: "turn",
          recorded_at_ms: NOW,
        },
      ],
    },
  });
  assert.equal(entries.length, 2);
  assert.equal(entries[0]?.costProvenance, "reported");
  assert.equal(entries[0]?.costUsdMicros, 0);
  assert.equal(entries[1]?.costProvenance, "unknown");
  assert.equal(entries[1]?.costUsdMicros, null);

  const html = renderToStaticMarkup(createElement(PassiveSpendPanel, { entries }));
  assert.match(html, /OpenRouter Main/);
  assert.match(html, /reported \$0\.00/);
  assert.match(html, /Serving Host: anthropic \(1\)/);
  assert.match(html, /Custom Lab/);
  assert.match(html, /Unknown/);
  assert.doesNotMatch(html, /\bVendor\b/i);
});

test("WS usage broadcast omitting passive preserves HTTP passive spend attribution and SQL bucket counts", async () => {
  const { mergeUsageSnapshot } = await import("../../store/inbound");
  const { passiveSpendEntriesFromCards, passiveSpendMetaFromSnapshot } = await import(
    "./passiveUsage"
  );
  const { PassiveSpendPanel } = await import("../../supply/PassiveSpendPanel");

  const httpSnapshot = {
    refreshed_at_ms: NOW,
    next_refresh_at_ms: NOW + 60_000,
    refresh_interval_ms: 60_000,
    providers: [],
    passive: {
      total_rows: 525,
      truncated: false,
      spend_entries: [
        {
          receipt_id: "agg:0",
          contribution_key: "sql_rollup",
          account_id: "acc-or",
          account_label: "OpenRouter Main",
          provider_key: "openrouter",
          provider_label: "OpenRouter",
          model_id: "mdl-105",
          model_label: "model-canonical-104",
          downstream_host: "fireworks",
          cost_provenance: "reported",
          cost_usd_micros: 525_000,
          billing_mode: "api_usd",
          charge_kind: "turn",
          entry_count: 525,
          recorded_at_ms: NOW,
        },
      ],
    },
  };
  const wsBroadcast = {
    refreshed_at_ms: NOW + 5_000,
    next_refresh_at_ms: NOW + 65_000,
    refresh_interval_ms: 60_000,
    providers: [],
  };

  // Applying a global WS usage frame omitting `passive` must preserve the HTTP passive payload.
  const merged = mergeUsageSnapshot(
    httpSnapshot as unknown as import("../../usageLimits").UsageSnapshot,
    wsBroadcast as unknown as import("../../usageLimits").UsageSnapshot,
  );
  const entries = passiveSpendEntriesFromCards([pika()], merged);
  const meta = passiveSpendMetaFromSnapshot(merged);
  assert.equal(entries.length, 1);
  assert.equal(entries[0]?.entryCount, 525);
  assert.equal(meta.totalRows, 525);
  assert.equal(meta.truncated, false);

  const html = renderToStaticMarkup(
    createElement(PassiveSpendPanel, {
      entries,
      truncated: meta.truncated,
      totalRows: meta.totalRows,
    }),
  );
  assert.match(html, /OpenRouter Main/);
  assert.match(html, /reported \$0\.53/);
  assert.match(html, /API turns: 525/);
  assert.match(html, /Serving Host: fireworks \(525\)/);
  assert.doesNotMatch(html, /data-passive-spend-truncated/);

  const truncatedHtml = renderToStaticMarkup(
    createElement(PassiveSpendPanel, { entries, truncated: true, totalRows: 5000 }),
  );
  assert.match(truncatedHtml, /data-passive-spend-truncated/);
});
