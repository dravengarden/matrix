import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";

import {
  LEGACY_SYSTEM_DEFAULT_MIGRATION_KEY,
  LEGACY_THEME_STORAGE_KEY,
  migrateThemeDefaultToSystem,
  SYSTEM_DEFAULT_MIGRATION_KEY,
  THEME_STORAGE_KEY,
} from "./themeDefault.ts";

function storage(entries: readonly (readonly [string, string])[]): Storage {
  const values = new Map(entries);
  return {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
  } as Storage;
}

test("legacy seeded light theme migrates to the system default once without mutating legacy data", () => {
  const target = storage([[LEGACY_THEME_STORAGE_KEY, "light"]]);

  migrateThemeDefaultToSystem(target);
  assertEquals(target.getItem(THEME_STORAGE_KEY), "system");
  assertEquals(target.getItem(SYSTEM_DEFAULT_MIGRATION_KEY), "1");
  // Legacy key stays intact for rollback.
  assertEquals(target.getItem(LEGACY_THEME_STORAGE_KEY), "light");

  target.setItem(THEME_STORAGE_KEY, "light");
  migrateThemeDefaultToSystem(target);
  assertEquals(target.getItem(THEME_STORAGE_KEY), "light");
});

test("theme default migration preserves dark, existing system choices, and legacy marker", () => {
  for (const choice of ["dark", "system"] as const) {
    const target = storage([[LEGACY_THEME_STORAGE_KEY, choice]]);
    migrateThemeDefaultToSystem(target);
    assertEquals(target.getItem(LEGACY_THEME_STORAGE_KEY), choice);
    assertEquals(target.getItem(SYSTEM_DEFAULT_MIGRATION_KEY), "1");
  }
  const alreadyMigrated = storage([
    [LEGACY_SYSTEM_DEFAULT_MIGRATION_KEY, "1"],
    [LEGACY_THEME_STORAGE_KEY, "light"],
  ]);
  migrateThemeDefaultToSystem(alreadyMigrated);
  assertEquals(alreadyMigrated.getItem(THEME_STORAGE_KEY), null);
});
