import { readDualStorage } from "./storageCompat";

export const THEME_STORAGE_KEY = "matrix-theme-mode";
export const LEGACY_THEME_STORAGE_KEY = "cowboy-theme-mode";
export const SYSTEM_DEFAULT_MIGRATION_KEY = "matrix:theme-system-default-v1";
export const LEGACY_SYSTEM_DEFAULT_MIGRATION_KEY = "cowboy:theme-system-default-v1";

type ThemeStorage = Pick<Storage, "getItem" | "setItem">;

// An earlier Matrix release wrote `light` for every first visit. Removing that
// product default later only fixed fresh browsers: existing installs kept the
// seeded value and looked like an intentional Light choice forever. Reset that
// legacy seed once, before the shared theme hook reads it. A later user choice
// is preserved because the migration marker has already been written.
export function migrateThemeDefaultToSystem(
  storage?: ThemeStorage,
): void {
  try {
    const target = storage ?? globalThis.localStorage;
    if (
      readDualStorage(
        SYSTEM_DEFAULT_MIGRATION_KEY,
        LEGACY_SYSTEM_DEFAULT_MIGRATION_KEY,
        target,
      ) === "1"
    ) {
      return;
    }
    if (readDualStorage(THEME_STORAGE_KEY, LEGACY_THEME_STORAGE_KEY, target) === "light") {
      target.setItem(THEME_STORAGE_KEY, "system");
    }
    target.setItem(SYSTEM_DEFAULT_MIGRATION_KEY, "1");
  } catch {
    // Private or locked-down WebViews may deny storage. The shared hook retains
    // its in-memory System fallback, so theme selection must still mount.
  }
}
