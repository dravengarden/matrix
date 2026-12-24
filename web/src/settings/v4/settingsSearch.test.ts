import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  matchingSettingsRows,
  matchingSettingsSections,
  nextSettingsMatch,
  nextSettingsValueIndex,
} from "./settingsSearch";
import {
  settingsV4Section,
  SETTINGS_V4_INDEX,
  SETTINGS_V4_SECTIONS,
} from "../../desktop/controlCenterTabs";

test("desktop v4 retains legacy deep links without changing the mobile identifiers", () => {
  assert.equal(SETTINGS_V4_SECTIONS.length, 10);
  assert.equal(settingsV4Section("settings", "agent"), 0);
  assert.equal(settingsV4Section("settings", "code"), 1);
  assert.equal(settingsV4Section("providers", "agent"), 4);
  assert.equal(settingsV4Section("logs", "agent"), 7);
  assert.equal(settingsV4Section("account", "agent"), SETTINGS_V4_INDEX.account);
});

test("search matches real rows across sections, not a union of unrelated row keywords", () => {
  assert.deepEqual(matchingSettingsSections("CODE"), [0, 1, 4, 7, 8, 9]);
  assert.deepEqual(matchingSettingsSections("review routing"), [3]);
  assert.deepEqual(matchingSettingsRows(0, "dark theme"), ["t", "b"]);
  assert.deepEqual(matchingSettingsRows(0, "font scale"), ["z"]);
  assert.deepEqual(matchingSettingsRows(0, "font padding"), []);
  assert.deepEqual(matchingSettingsRows(1, "inlay hints"), ["b"]);
  assert.deepEqual(matchingSettingsRows(1, "bilingual translation"), ["t"]);
  assert.deepEqual(matchingSettingsRows(4, "device-code"), ["a"]);
  assert.deepEqual(matchingSettingsRows(SETTINGS_V4_INDEX.account, "passkeys"), ["p"]);
  assert.deepEqual(matchingSettingsSections("nonexistent"), []);
  assert.deepEqual(matchingSettingsSections(" "), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
  assert.equal(nextSettingsMatch([0, 1], 1, 1), 0);
  assert.equal(nextSettingsMatch([0, 1], 0, -1), 1);
});

test("observability search routes logs and evidence to the canonical dashboard tabs", () => {
  assert.deepEqual(matchingSettingsRows(7, ""), ["p", "b", "o", "s"]);
  assert.deepEqual(matchingSettingsRows(7, "p95"), ["p"]);
  assert.deepEqual(matchingSettingsRows(7, "trace ID"), ["b"]);
  assert.deepEqual(matchingSettingsRows(7, "Capacity rotation"), ["s"]);
  assert.deepEqual(matchingSettingsRows(6, "usage logs", false, []), []);
  assert.deepEqual(matchingSettingsSections("usage logs", false, []), [7]);
  assert.deepEqual(matchingSettingsRows(SETTINGS_V4_INDEX.account, "telemetry binding"), ["t"]);
});

test("retired supervision is not indexed while other agent settings remain reachable", () => {
  assert.deepEqual(matchingSettingsSections("superagent", false, []), []);
  assert.deepEqual(matchingSettingsSections("super-agent", false, []), []);
  assert.deepEqual(matchingSettingsRows(3, "context rollover"), ["t"]);
  assert.deepEqual(matchingSettingsRows(3, "concurrent calls"), ["t"]);
  assert.deepEqual(matchingSettingsRows(3, "automatic recall"), ["t"]);
  assert.deepEqual(matchingSettingsRows(3, "review routing"), ["r"]);
  assert.deepEqual(matchingSettingsRows(3, "delegation skills"), ["a"]);
});

test("local owner mode searches inactive account controls into the explanatory row", () => {
  assert.deepEqual(matchingSettingsRows(SETTINGS_V4_INDEX.account, "passkey", true), ["i"]);
  assert.deepEqual(matchingSettingsRows(SETTINGS_V4_INDEX.account, "", true), [
    "i",
    "e",
    "a",
    "m",
    "t",
    "c",
  ]);
});

test("upgrade search routes all four tabs, including Plugins in local owner mode", () => {
  const upgrades = SETTINGS_V4_INDEX.upgrades;
  const account = SETTINGS_V4_INDEX.account;
  assert.equal(settingsV4Section("upgrades", "agent"), upgrades);
  assert.deepEqual(matchingSettingsRows(upgrades, "", true), ["f", "p", "r", "t"]);
  assert.deepEqual(matchingSettingsRows(upgrades, "rollback digest", true), ["p"]);
  assert.deepEqual(matchingSettingsRows(upgrades, "catalog coverage"), ["f"]);
  assert.deepEqual(matchingSettingsRows(upgrades, "trailing sessions"), ["r"]);
  assert.deepEqual(matchingSettingsRows(upgrades, "operation ID"), ["t"]);
  assert.deepEqual(matchingSettingsRows(account, "passkeys", true), ["i"]);
  assert.deepEqual(matchingSettingsRows(account, "passkeys"), ["p"]);
});

test("choice stepping clamps ordered values and cycles segmented values", () => {
  assert.equal(nextSettingsValueIndex(0, 5, -1), 0);
  assert.equal(nextSettingsValueIndex(4, 5, 1), 4);
  assert.equal(nextSettingsValueIndex(2, 5, 1), 3);
  assert.equal(nextSettingsValueIndex(0, 3, -1, true), 2);
  assert.equal(nextSettingsValueIndex(2, 3, 1, true), 0);
  assert.equal(nextSettingsValueIndex(-1, 3, -1, true), 2);
  assert.equal(nextSettingsValueIndex(0, 0, 1), -1);
});

test("section row mnemonics never shadow the Settings motion grammar", () => {
  for (let section = 0; section < SETTINGS_V4_SECTIONS.length; section += 1) {
    const keys = matchingSettingsRows(section, "");
    assert.equal(new Set(keys).size, keys.length);
    assert.equal(
      keys.some((key) => "ghjklnu".includes(key)),
      false,
    );
  }
});

test("ready mode moves Skills and traverses both additional destinations", () => {
  assert.deepEqual(matchingSettingsSections("delegation skills", false, [], true), [10]);
  assert.deepEqual(matchingSettingsSections("delegation skills", false, [], false), [3]);
  assert.deepEqual(matchingSettingsSections("skills", false, [], true), [10]);
  const matches = matchingSettingsSections("", false, [], true);
  assert.equal(nextSettingsMatch(matches, 4, 1), 10);
  assert.equal(nextSettingsMatch(matches, 0, -1), 11);
  assert.deepEqual(matchingSettingsSections("automations approval", false, [], true), [11]);
});

test("Card selectors share the search index without shadowing disclosures or motions", () => {
  for (const section of [3, 4, 5, 6, 10, 11]) {
    const keys = matchingSettingsRows(section, "", false, [], true);
    assert.equal(new Set(keys).size, keys.length);
    assert.ok(keys.includes("x"));
    assert.ok(!keys.some((key) => "ghjklnu".includes(key)));
  }
  assert.ok(matchingSettingsRows(10, "policy profile", false, [], true).includes("z"));
  assert.ok(matchingSettingsRows(4, "identity", false, [], true).includes("y"));
});

test("Accounts Model supply & endpoints and Usage Status Bar are indexed and searchable", () => {
  assert.ok(matchingSettingsRows(SETTINGS_V4_INDEX.providers, "").includes("s"));
  assert.deepEqual(matchingSettingsRows(SETTINGS_V4_INDEX.providers, "openrouter"), ["s"]);
  assert.deepEqual(matchingSettingsRows(SETTINGS_V4_INDEX.providers, "custom endpoints"), ["s"]);
  assert.ok(matchingSettingsRows(SETTINGS_V4_INDEX.usage, "", false, []).includes("s"));
  assert.deepEqual(matchingSettingsRows(SETTINGS_V4_INDEX.usage, "status bar", false, []), ["s"]);
  assert.deepEqual(matchingSettingsRows(SETTINGS_V4_INDEX.usage, "window order", false, []), ["s"]);
});
