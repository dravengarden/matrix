import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { BrowserProductTheme } from "../browserProductTheme";
import { FleetHandoff } from "../settings/v4/OperationalSections";
import { assertEquals } from "../../../tools/test-assert.ts";
import {
  adjacentControlCenterTab,
  adjacentSettingsV4Section,
  CONTROL_CENTER_TABS,
  controlCenterTabForShortcut,
  SETTINGS_V4_INDEX,
  SETTINGS_V4_SECTIONS,
  settingsV4SectionShortcutLabel,
  settingsV4Section,
  settingsV4SectionForShortcut,
} from "./controlCenterTabs.ts";
import { readAppSource } from "../appSource.test.ts";

const appSource = await readAppSource();
const settingsCenterSource = (
  await Promise.all([
    readFile(new URL("../settings/v4/DesktopSettingsCenter.tsx", import.meta.url), "utf8"),
    readFile(new URL("../settings/v4/SettingsCenterChrome.tsx", import.meta.url), "utf8"),
  ])
).join("\n");
const settingsCardSource = await readFile(
  new URL("../settings/v4/SettingsCard.tsx", import.meta.url),
  "utf8",
);
const operationalSectionsSource = await readFile(
  new URL("../settings/v4/OperationalSections.tsx", import.meta.url),
  "utf8",
);
const section5Source = await readFile(
  new URL("../settings/v4/Section5ProvidersAccounts.tsx", import.meta.url),
  "utf8",
);
const section8Source = await readFile(
  new URL("../settings/v4/Section8Account.tsx", import.meta.url),
  "utf8",
);
const desktopAppSource = await readFile(new URL("./DesktopApp.tsx", import.meta.url), "utf8");
const sessionGuardBridgeSource = await readFile(
  new URL("./DesktopSessionGuardBridge.tsx", import.meta.url),
  "utf8",
);

test("control center numeric shortcuts select one stable tab", () => {
  assertEquals(
    CONTROL_CENTER_TABS.map(({ value, shortcut }) => [shortcut, value]),
    [
      ["1", "settings"],
      ["2", "notifications"],
      ["3", "providers"],
      ["4", "machines"],
      ["5", "info"],
      ["6", "logs"],
      ["7", "account"],
      ["8", "experiments"],
      ["9", "integration"],
    ],
  );
  assertEquals(controlCenterTabForShortcut("1"), "settings");
  assertEquals(controlCenterTabForShortcut("6"), "logs");
  assertEquals(controlCenterTabForShortcut("7"), "account");
  assertEquals(controlCenterTabForShortcut("8"), "experiments");
  assertEquals(controlCenterTabForShortcut("x"), null);
});

test("control center bracket navigation wraps across tabs", () => {
  assertEquals(adjacentControlCenterTab("settings", -1), "integration");
  assertEquals(adjacentControlCenterTab("settings", 1), "notifications");
  assertEquals(adjacentControlCenterTab("logs", 1), "account");
  assertEquals(adjacentControlCenterTab("account", 1), "experiments");
  assertEquals(adjacentControlCenterTab("experiments", 1), "integration");
  assertEquals(adjacentControlCenterTab("account", -1), "logs");
});

test("Settings v4 uses every section's canonical digit and wraps both edges", () => {
  const count = SETTINGS_V4_SECTIONS.length;
  for (let section = 0; section < count; section += 1) {
    assertEquals(settingsV4SectionForShortcut(settingsV4SectionShortcutLabel(section)), section);
    assertEquals(adjacentSettingsV4Section(section, 1), (section + 1) % count);
    assertEquals(adjacentSettingsV4Section(section, -1), (section + count - 1) % count);
  }
  for (const invalid of ["10", String(count + 1), "09", " 9", "9.0", "1e0", "", "x", "[", "]"]) {
    assertEquals(settingsV4SectionForShortcut(invalid), null);
  }
  const observability = settingsV4Section("logs", "agent");
  const account = settingsV4Section("account", "agent");
  assertEquals(settingsV4SectionForShortcut("8"), observability);
  const upgrades = settingsV4Section("upgrades", "agent");
  assertEquals(settingsV4SectionForShortcut("9"), upgrades);
  assertEquals(settingsV4SectionForShortcut("0"), settingsV4Section("account", "agent"));
  assertEquals(
    SETTINGS_V4_SECTIONS[settingsV4Section("account", "agent")],
    "Account, Security & Diagnostics",
  );
  assertEquals(adjacentSettingsV4Section(observability, 1), upgrades);
  assertEquals(adjacentSettingsV4Section(account, -1), upgrades);
  assertEquals(adjacentSettingsV4Section(upgrades, 1), account);
  assertEquals(adjacentSettingsV4Section(account, 1), 0);
  assertEquals(adjacentSettingsV4Section(0, -1), account);
});

test("desktop settings center renders the v4 10-section workbench while keeping mobile routes", () => {
  assertEquals(
    [...SETTINGS_V4_SECTIONS],
    [
      "Appearance & Reading",
      "Editor & Keys",
      "Notifications",
      "Agents & Skills",
      "Providers & Accounts",
      "Machines & Placement",
      "Usage & Quotas",
      "Observability & Performance",
      "Upgrades & Rollouts",
      "Account, Security & Diagnostics",
    ],
  );
  assertEquals(settingsV4Section("settings", "agent"), 0);
  assertEquals(settingsV4Section("settings", "code"), 1);
  assertEquals(settingsV4Section("notifications", "agent"), 2);
  assertEquals(settingsV4Section("integration", "agent"), 3);
  assertEquals(settingsV4Section("providers", "agent"), 4);
  assertEquals(settingsV4Section("machines", "agent"), 5);
  assertEquals(settingsV4Section("info", "agent"), 6);
  assertEquals(settingsV4Section("logs", "agent"), 7);
  assertEquals(settingsV4Section("upgrades", "agent"), 8);
  assertEquals(settingsV4Section("upgrades", "agent"), SETTINGS_V4_INDEX.upgrades);
  assertEquals(settingsV4Section("account", "agent"), 9);
  assertEquals(settingsV4Section("experiments", "agent"), SETTINGS_V4_INDEX.account);
  assertEquals(SETTINGS_V4_SECTIONS.length, 10);
  assertEquals(
    SETTINGS_V4_SECTIONS.map((_, index) => settingsV4SectionShortcutLabel(index)),
    ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
  );

  assertEquals(appSource.includes("<DesktopSettingsCenter"), true);
  assertEquals(appSource.includes("<MobileSettingsRoutesView"), true);
  assertEquals(settingsCenterSource.includes("data-desktop-settings-workbench"), true);
  assertEquals(settingsCenterSource.includes('aria-label="Settings sections"'), true);
  assertEquals(settingsCenterSource.includes('role="region"'), true);
  assertEquals(settingsCenterSource.includes("data-settings-scroll"), true);
  assertEquals(settingsCenterSource.includes('data-desktop-modal-keys="own"'), true);
  assertEquals(settingsCenterSource.includes('"aria-label": "Search settings"'), true);
  assertEquals(settingsCenterSource.includes("<CloseAction"), true);
});

test("desktop v4 settings center keeps two-level sticky section and card headers", () => {
  assertEquals(settingsCenterSource.includes('position: "sticky"'), true);
  assertEquals(settingsCenterSource.includes("top: 0"), true);
  assertEquals(settingsCenterSource.includes("zIndex: 3"), true);
  assertEquals(settingsCenterSource.includes("scrollPaddingTop: 85"), true);
  assertEquals(settingsCenterSource.includes("` › ${breadcrumb}`"), true);

  assertEquals(settingsCardSource.includes('position: "sticky"'), true);
  assertEquals(settingsCardSource.includes("top: 42"), true);
  assertEquals(settingsCardSource.includes("zIndex: 2"), true);
  assertEquals(settingsCardSource.includes("data-settings-card={title}"), true);
  assertEquals(settingsCardSource.includes("data-settings-card-toggle"), true);
  assertEquals(settingsCardSource.includes("aria-expanded={open}"), true);
});

/** Panel components rendered between two markers, in source order. */
function panelSequence(start: string, end: string): string[] {
  const from = appSource.indexOf(start);
  assertEquals(from >= 0, true, `missing marker: ${start}`);
  const to = appSource.indexOf(end, from + start.length);
  assertEquals(to >= 0, true, `missing terminator for: ${start}`);
  return [...appSource.slice(from, to).matchAll(/<(Product[A-Za-z]+)\b/g)].map((match) => match[1]);
}

test("desktop Account tab renders the mobile account route's panels", () => {
  const desktop = panelSequence("function DesktopAccountTabContent(): React.JSX.Element {", "\n}");
  const mobile = panelSequence("<Stack data-mobile-account-sections spacing={2}>", "</Stack>");
  assertEquals(desktop, [
    "ProductSessionCapacityPanel",
    "ProductAccountSecurity",
    "ProductDevicesPanel",
    "ProductAccountMenu",
  ]);
  assertEquals(desktop, mobile);
});

test("desktop v4 settings center routes Providers & Account sections and connects session guard", () => {
  assertEquals(
    settingsCenterSource.includes("providerIntent={providerIntent}") &&
      settingsCenterSource.includes("<Section5ProvidersAccounts"),
    true,
  );
  assertEquals(
    settingsCenterSource.includes(
      '<AccountDiagnostics experiments={initialTab === "experiments"} />',
    ),
    true,
  );
  assertEquals(operationalSectionsSource.includes("<Section8Account />"), true);
  assertEquals(
    settingsCenterSource.includes('initialTab={initialTab === "logs" ? "logs" : "performance"}'),
    true,
  );
  assertEquals(operationalSectionsSource.includes("<ObservabilityDashboard"), true);
  for (const panel of [
    "ExperimentsPanel",
    "SessionMaintenancePanel",
    "TelemetryBindingPanel",
    "CodeBufferCleanupPanel",
    "CodeBufferSynchronizationPanel",
    "CodeBufferNavigationPanel",
  ])
    assertEquals(operationalSectionsSource.includes(`<${panel}`), true, panel);

  assertEquals(section5Source.includes("<SettingsCard"), true);
  assertEquals(section5Source.includes("<ProviderAuthenticationManagement"), true);
  assertEquals(section5Source.includes("Inspect in Upgrades &amp; Rollouts"), true);
  assertEquals(operationalSectionsSource.includes("<UpgradesDashboard"), true);
  assertEquals(operationalSectionsSource.includes("<FleetHandoff />"), true);

  assertEquals(section8Source.includes("<SettingsCard"), true);
  assertEquals(section8Source.includes("<ProductAccountSecurity />"), true);
  assertEquals(section8Source.includes("<ProductSessionCapacityPanel />"), true);
  assertEquals(section8Source.includes("<ProductDevicesPanel />"), true);
  assertEquals(section8Source.includes("<SessionPolicySummary"), true);
  assertEquals(section8Source.includes("<ModalLayer"), true);
  assertEquals(section8Source.includes('intent="confirm"'), true);

  assertEquals(desktopAppSource.includes("<DesktopSessionGuardBridge />"), true);
  assertEquals(desktopAppSource.includes("<DesktopThemeShortcutHost />"), true);
  assertEquals(sessionGuardBridgeSource.includes('data-desktop-topbar-action="reauth"'), true);
  assertEquals(
    sessionGuardBridgeSource.includes('sequence: [DESKTOP_WORKSPACE_PREFIX, "T", "A"]'),
    true,
  );
});

test("Fleet handoff links to standalone Ops and identifies both local tools", () => {
  const html = renderToStaticMarkup(
    createElement(BrowserProductTheme, { children: createElement(FleetHandoff) }),
  );
  const link = html.match(/<a [^>]+>Fleet CI\/CD Ops/u)?.[0] ?? "";
  assertEquals(link.includes('href="https://fleet.stormbird.xyz"'), true);
  assertEquals(link.includes('target="_blank"'), true);
  assertEquals(link.includes('rel="noopener noreferrer"'), true);
  assertEquals(html.includes("<code>fleet</code> CLI"), true);
  assertEquals(html.includes("<code>fleet-mcp</code>"), true);
});
