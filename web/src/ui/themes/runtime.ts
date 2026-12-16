import { useSyncExternalStore } from "react";
import { persisted, useStore, type KvStorage } from "@cowboy/state-store";
import { createDualKeyStorage, readDualStorage } from "../../storageCompat";
import {
  LEGACY_THEME_STORAGE_KEY,
  migrateThemeDefaultToSystem,
  THEME_STORAGE_KEY,
} from "../../themeDefault";
import { defaultThemeId, resolvedTheme, themeById, themeForAppearance } from "./registry";
import { cssPropertyName } from "./variables";
import { TOKEN_KEYS, type ResolvedTheme, type ThemeAppearance } from "./types";

export type ThemeMode = "system" | ThemeAppearance;

export interface ThemeSettings {
  readonly mode: ThemeMode;
  readonly darkThemeId: string;
  readonly lightThemeId: string;
}

export const THEME_SETTINGS_KEY = "matrix:theme-settings";
export const LEGACY_THEME_SETTINGS_KEY = "cowboy:theme-settings";
// The old app-shell mode survives as a compatibility projection for the static
// boot shell and older browser fixtures. It is not the source of truth.
const MODE_KEY = THEME_STORAGE_KEY;
const LEGACY_MODE_KEY = LEGACY_THEME_STORAGE_KEY;

function validMode(mode: unknown): ThemeMode {
  return mode === "dark" || mode === "light" ? mode : "system";
}

function normalizeSettings(value: unknown): ThemeSettings {
  const record = value && typeof value === "object" ? (value as Partial<ThemeSettings>) : {};
  return {
    mode: validMode(record.mode),
    darkThemeId: themeForAppearance(
      "dark",
      typeof record.darkThemeId === "string" ? record.darkThemeId : undefined,
    ).id,
    lightThemeId: themeForAppearance(
      "light",
      typeof record.lightThemeId === "string" ? record.lightThemeId : undefined,
    ).id,
  };
}

function browserStorage(): KvStorage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** Migrate only the appearance preference. Curlseal was an accent family tied
 * to the app icon; the new slots start in Draven Garden regardless of that
 * previous id. Never read or write the independent icon preference here. */
function initialSettings(storage: KvStorage | null): ThemeSettings {
  try {
    if (storage && storage.getItem(THEME_SETTINGS_KEY) === null) {
      const legacyRaw = storage.getItem(LEGACY_THEME_SETTINGS_KEY);
      if (legacyRaw !== null) {
        const settings = normalizeSettings(JSON.parse(legacyRaw));
        storage.setItem(THEME_SETTINGS_KEY, JSON.stringify(settings));
        return settings;
      }
      migrateThemeDefaultToSystem(storage);
      const settings = normalizeSettings({
        mode: readDualStorage(MODE_KEY, LEGACY_MODE_KEY, storage),
      });
      storage.setItem(THEME_SETTINGS_KEY, JSON.stringify(settings));
      return settings;
    }
  } catch {
    /* Private mode: maintain an in-memory choice. */
  }
  return normalizeSettings(null);
}

export function activeTheme(
  settings: ThemeSettings,
  systemMode: ThemeAppearance,
  previewId: string | null = null,
): ResolvedTheme {
  const preview = previewId ? themeById(previewId) : undefined;
  if (preview) return resolvedTheme(preview);
  const mode = settings.mode === "system" ? systemMode : settings.mode;
  return resolvedTheme(
    themeForAppearance(mode, mode === "dark" ? settings.darkThemeId : settings.lightThemeId),
  );
}

/** Kept instance-owned so storage, migration and nonpersistent previews are
 * independently testable. The production singleton has a single writer. */
export function createThemeRuntime(storage = browserStorage()) {
  const settings = persisted(THEME_SETTINGS_KEY, initialSettings(storage), {
    ...createDualKeyStorage(THEME_SETTINGS_KEY, LEGACY_THEME_SETTINGS_KEY, storage),
    serialize: JSON.stringify,
    deserialize: (raw) => normalizeSettings(JSON.parse(raw)),
  });
  const preview = persisted<string | null>("theme-preview", null, {
    storage: null,
    serialize: JSON.stringify,
    deserialize: (raw) => JSON.parse(raw),
  });
  function setMode(mode: ThemeMode): void {
    const next = validMode(mode);
    settings.set((prior) => (prior.mode === next ? prior : { ...prior, mode: next }));
    try {
      storage?.setItem(MODE_KEY, next);
    } catch {
      /* memory choice wins */
    }
  }
  function setThemeForAppearance(appearance: ThemeAppearance, id: string): void {
    if (themeById(id)?.appearance !== appearance) return;
    const key = appearance === "dark" ? "darkThemeId" : "lightThemeId";
    settings.set((prior) => (prior[key] === id ? prior : { ...prior, [key]: id }));
    preview.set(null);
  }
  function setTheme(id: string): void {
    const def = themeById(id);
    if (def) setThemeForAppearance(def.appearance, id);
  }
  function previewTheme(id: string | null): void {
    preview.set(id !== null && themeById(id) ? id : null);
  }
  return { settings, preview, setMode, setTheme, setThemeForAppearance, previewTheme };
}

const runtime = createThemeRuntime();
export const setThemeMode = runtime.setMode;
export const setTheme = runtime.setTheme;
export const setThemeForAppearance = runtime.setThemeForAppearance;
export const previewTheme = runtime.previewTheme;

export function useThemeSettings(): ThemeSettings {
  return useStore(runtime.settings);
}

export function useThemePreview(): string | null {
  return useStore(runtime.preview);
}

const SYSTEM_QUERY = "(prefers-color-scheme: dark)";
function subscribeSystem(notify: () => void): () => void {
  const query = globalThis.matchMedia?.(SYSTEM_QUERY);
  query?.addEventListener("change", notify);
  return () => query?.removeEventListener("change", notify);
}
function systemAppearance(): ThemeAppearance {
  return globalThis.matchMedia?.(SYSTEM_QUERY).matches ? "dark" : "light";
}

export function useActiveTheme(): ResolvedTheme {
  const settings = useThemeSettings();
  const preview = useThemePreview();
  const system = useSyncExternalStore(subscribeSystem, systemAppearance, systemAppearance);
  return activeTheme(settings, system, preview);
}

export function cycleThemeMode(): void {
  const order = ["system", "light", "dark"] as const;
  setThemeMode(order[(order.indexOf(runtime.settings.get().mode) + 1) % order.length]!);
}

/** Synchronous, idempotent writes; no layout measurements, sheet regeneration,
 * or churn of unchanged variables. Pass a root explicitly in isolated tests. */
export function applyThemeToDocument(
  theme: ResolvedTheme,
  root = globalThis.document?.documentElement,
): void {
  if (!root) return;
  const style = root.style;
  for (const key of TOKEN_KEYS) {
    const property = cssPropertyName(key);
    const value = theme.tokens[key];
    if (style.getPropertyValue(property) !== value) style.setProperty(property, value);
  }
  if (style.colorScheme !== theme.appearance) style.colorScheme = theme.appearance;
}

/** For old persisted accent ids, invalid ids, or a missing slot. */
export function migrateThemeId(id: string, appearance: ThemeAppearance): string {
  return themeById(id)?.appearance === appearance ? id : defaultThemeId(appearance);
}
