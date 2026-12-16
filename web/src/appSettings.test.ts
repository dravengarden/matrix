import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import {
  appSettingsFromEvent,
  OPEN_APP_SETTINGS_EVENT,
  openUpgradesSettings,
} from "./appSettings.ts";
import { declarationSource, readAppSource, readReviewAppSource } from "./appSource.test.ts";

const reviewAppSource = await readReviewAppSource();
const reviewSettingsSource = await readFile(
  new URL("./mobile/review/ReviewSettings.tsx", import.meta.url),
  "utf8",
);
const fileTreeSource = await readFile(
  new URL("./mobile/review/ReviewFileTree.tsx", import.meta.url),
  "utf8",
);
const reviewActionsSource = await readFile(
  new URL("./mobile/review/ReviewNavigationActions.tsx", import.meta.url),
  "utf8",
);
const appSource = await readAppSource();

test("Code settings open on the Code section and Agent settings stay on Agent", () => {
  const event = new CustomEvent(OPEN_APP_SETTINGS_EVENT, {
    detail: { section: "code" },
  });
  assertEquals(appSettingsFromEvent(event).section, "code");
  assertEquals(appSettingsFromEvent(new CustomEvent(OPEN_APP_SETTINGS_EVENT)).section, undefined);
  assert(appSource.includes('label: "Agent"'));
  assert(appSource.includes('label: "Code & diff"'));
  assert(appSource.includes("<ReviewSettingsContent"));
  assert(appSource.includes('openAppSettings({ section: "agent" })'));
  assert(appSource.includes("portal"));
});

test("desktop settings use compact section tabs and expose product sign out", () => {
  const settings = appSource.slice(
    appSource.indexOf("function DesktopSettingsContent("),
    appSource.indexOf("function machineComponentName("),
  );
  assert(settings.includes("data-desktop-settings-section-tabs"));
  assert(settings.includes("fullWidth={false}"));
  assert(settings.includes('label: "Code & diff"'));
  // Account is its own control center tab rather than a Settings block, so
  // sign out sits beside Passkeys and client credentials exactly as it does
  // in the mobile account route. controlCenterTabs.test.ts pins that parity.
  assert(settings.includes("function DesktopAccountTabContent("));
  assert(settings.includes("<ProductAccountMenu />"));
  assert(settings.includes("<SegmentedTabs"));
});

test("Machine inventory refresh and deletion remain, but component upgrade mutations are retired", () => {
  const machines = appSource.slice(
    appSource.indexOf("function MachinesContent("),
    appSource.indexOf("function isSettingsEditableTarget("),
  );
  assert(machines.includes("refreshMachineInventoryRaw(machineId)"));
  assert(machines.includes("revokeMachineRaw(machineId)"));
  for (const retired of [
    "updateMachineNpmComponentRaw(",
    "reconcileMachineComponentRaw(",
    "<MachineNpmUpdateButton",
    "Roll out this update?",
  ])
    assertEquals(machines.includes(retired), false);
  assert(machines.includes("Inspect in Upgrades &amp; Rollouts"));
  assert(machines.includes("<MachineProjects"));
  assertEquals(machines.includes("/events"), false);
  assertEquals(machines.includes("request_id"), false);
});

test("read-only Machine component health stays a compact wrapping badge on touch", () => {
  const row = declarationSource(appSource, "MachineComponentRow");
  assert(row.includes('flexWrap="wrap"'));
  assert(row.includes('alignItems="center"'));
  assert(row.includes("label={release.status}"));
  assertEquals(row.includes('flexDirection: "column"'), false);
  assertEquals(row.includes('alignItems: "stretch"'), false);
  assertEquals(row.includes("requestReconcileOne"), false);
  assertEquals(row.includes("requestNpmUpdate"), false);
});

test("Upgrades has a stable app-settings deep link and a read-only mobile route", () => {
  let tab: string | undefined;
  const listener = (event: Event) => {
    tab = appSettingsFromEvent(event).tab;
  };
  globalThis.addEventListener(OPEN_APP_SETTINGS_EVENT, listener);
  try {
    openUpgradesSettings();
    assertEquals(tab, "upgrades");
  } finally {
    globalThis.removeEventListener(OPEN_APP_SETTINGS_EVENT, listener);
  }
  assert(appSource.includes('id="upgrades"'));
  assert(appSource.includes("<UpgradesDashboard compact />"));
  assert(appSource.includes('mobileSettingsSection === "upgrades"'));
});

test("Code chrome uses Agent instead of a local settings sheet", () => {
  assert(reviewAppSource.includes('data-mobile-open-agent="true"'));
  assert(reviewAppSource.includes('aria-label="Open Agent"'));
  assert(reviewAppSource.includes('openMobileProduct("agent")'));
  assert(reviewAppSource.includes("data-mobile-review-mode-switcher"));
  assertEquals(reviewAppSource.includes("data-mobile-review-mode-switch-track"), false);
  assertEquals(reviewAppSource.includes("<Switch"), false);
  assert(reviewAppSource.includes('aria-label="Switch between Git changes and Worktree files"'));
  {
    const switcher = reviewAppSource.slice(
      reviewAppSource.indexOf("function ReviewModeSwitcher("),
      reviewAppSource.indexOf("function ReviewMoreActions("),
    );
    assertEquals(switcher.includes("translateX"), false);
    assertEquals(switcher.includes("boxShadow"), false);
    // Native selection, font scaling and padded touch hits are exercised by
    // review-context and review-workbench-acceptance in the real theme.
  }
  assert(reviewAppSource.includes('data-mobile-review-sidebar="true"'));
  assert(
    reviewAppSource.indexOf('data-mobile-open-agent="true"') >
      reviewAppSource.indexOf('aria-label="Code Review controls"'),
  );
  assert(reviewAppSource.includes("ChatBubbleOutline"));
  assert(reviewAppSource.includes("pb: BOTTOM_NAV_PADDING"));
  assert(appSource.includes("pb: navbarAtBottom ? BOTTOM_NAV_PADDING : 0"));
  assert(fileTreeSource.includes("(48px + ${BOTTOM_NAV_PADDING})"));
  assert(
    reviewAppSource.indexOf("<ReviewModeSwitcher") >
      reviewAppSource.indexOf('aria-label="Code Review controls"'),
  );
  assertEquals(reviewAppSource.includes("ArrowBackIosNew"), false);
  assertEquals(reviewSettingsSource.includes("SettingsSheet"), false);
  assert(reviewSettingsSource.includes("export function ReviewSettingsContent"));
  assert(fileTreeSource.includes("<ReviewNavigationActions"));
  assert(reviewActionsSource.includes('openAppSettings({ section: "code" })'));
});

test("Context tabs use the shared segmented tabs", () => {
  const tabs = reviewAppSource.slice(
    reviewAppSource.indexOf("data-mobile-context-tabs"),
    reviewAppSource.indexOf(
      'contextTab === "sessions"',
      reviewAppSource.indexOf("data-mobile-context-tabs"),
    ),
  );
  // SegmentedTabs.test.ts pins the iOS selected-pill invariants.
  assert(tabs.includes("Context views"));
  assert(
    reviewAppSource.includes(
      '<SegmentedTabs\n                rootProps={{ "data-mobile-context-tabs": "" }}',
    ),
  );
});

test("Matrix Integration has desktop and mobile routes without changing Code settings", () => {
  assert(appSource.includes('renderedTab === "integration" ? <MatrixIntegrationSettings />'));
  assert(appSource.includes('id="integration"'));
  assert(appSource.includes('title="Matrix Integration"'));
  assert(appSource.includes("<ReviewSettingsContent"));
});
