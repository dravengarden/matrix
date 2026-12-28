import { useLayoutEffect } from "react";
import { DEFAULT_FONT_ID, getFontPreset } from "./fonts";
import { type KvStorage, type StorageChanges, persisted, useStore } from "@cowboy/state-store";
import { createDualKeyStorage, readDualStorage } from "./storageCompat";
import { publishTranscriptScale } from "./transcript/transcriptScale";

// Application readability controls: font-size SCALE applies at the root so
// transcript prose, MUI chrome, editors, keycaps, and functional icons move
// together; PADDING controls only the transcript's horizontal gutter. Both are
// persisted in localStorage and reactive across the app (Settings writes,
// consumers read) without prop-drilling — the same useSyncExternalStore pattern
// as vimSetting.

const LEGACY_FONT_KEY = "cowboy:font-scale";
const LEGACY_DISPLAY_FONT_KEY = "cowboy:font-scale-display-v1";
export const FONT_KEY = "matrix:font-scale-display-v1";
const PAD_KEY = "matrix:reading-pad";
const LEGACY_PAD_KEY = "cowboy:reading-pad";
const VARIANT_KEY = "matrix:font-variant";
const LEGACY_VARIANT_KEY = "cowboy:font-variant";

// The reading font-family is one of the FONT_PRESETS in ./fonts (the full
// liveview set of self-hosted @fontsource faces). This store keeps only the
// selected id; the preset list + face loading live in ./fonts.

// Discrete presets — a dropdown taps cleanly on touch where a slider is fiddly
// and a number field pops the iOS keyboard (liveview's reasoning). User-facing
// scale is anchored at 100% = default (physical 0.65 × 16px = 10.4px root),
// spanning 70% (extra-compact, ~45% physical) to 125% (~80% physical).
export const FONT_SCALE_PHYSICAL_BASE = 0.65;
export const FONT_SCALE_PRESETS: number[] = [
  0.7, 0.75, 0.8, 0.85, 0.9, 0.95, 1, 1.05, 1.1, 1.15, 1.2, 1.25,
];
export const PADDING_PRESETS: number[] = [8, 12, 16, 20, 24, 32, 48];
// Line-height of the reading prose (paragraphs/lists). Headings + code keep
// their own fixed leading; this drives the body text's line spacing.

export const FONT_SCALE_DEFAULT = 1;
const LEGACY_FONT_SCALE_DEFAULTS = new Set([0.55, 1]);
const FONT_SCALE_MIGRATION_V3_KEY = "matrix:font-scale-migrated-v3";
const LEGACY_FONT_SCALE_MIGRATION_V3_KEY = "cowboy:font-scale-migrated-v3";
const FONT_SCALE_MIGRATION_V4_KEY = "matrix:font-scale-migrated-v4";
const LEGACY_FONT_SCALE_MIGRATION_V4_KEY = "cowboy:font-scale-migrated-v4";
// Default reading comfort: 8px side gutter, 1.6 line-height, 100% display scale
// (0.65 physical = 10.4px root) — the product-chosen defaults for an
// unset/garbage value (a user's own picks still win). Source Serif 4 is the
// default reading face (see fonts.ts DEFAULT_FONT_ID).
// A one-shot migration maps earlier physical scales (50%–100%, default 65%)
// proportionally onto the new 70%–125% scale (100% = old 65%).
export const PADDING_DEFAULT = 8;
export const LINE_HEIGHT_DEFAULT = 1.6;

/** Convert user-facing display scale (1 = 100% default) to physical CSS root scale (0.65 at 100%). */
export function physicalFontScale(displayScale: number): number {
  return Number((displayScale * FONT_SCALE_PHYSICAL_BASE).toFixed(4));
}

/** Map a legacy physical font scale (0.50–1.00, default 0.65) onto the new display scale (0.70–1.25, default 1.00). */
export function migrateLegacyPhysicalFontScale(stored: number, v3Migrated: boolean): number {
  if (
    !Number.isFinite(stored) ||
    stored < 0.5 ||
    stored > 1 ||
    (!v3Migrated && LEGACY_FONT_SCALE_DEFAULTS.has(stored))
  ) {
    return FONT_SCALE_DEFAULT;
  }
  return nearestPreset(stored / FONT_SCALE_PHYSICAL_BASE, FONT_SCALE_PRESETS);
}

export interface ReadingSettings {
  /** Multiplier applied to the transcript's reading font size (1 = unchanged). */
  fontScale: number;
  /** Horizontal padding (px) of the transcript scroll column. */
  padding: number;
  /** Line-height multiplier applied to the reading prose (1.5 = unchanged). */
  lineHeight: number;
  /** Id of the reading font-family variant (see FONT_VARIANTS). */
  fontVariant: string;
}

// Snap a stored value to the nearest preset so the dropdown always shows a
// selected option even if an older/clamped value falls between presets.
export function nearestPreset(value: number, presets: number[]): number {
  return presets.reduce(
    (a, b) => (Math.abs(b - value) < Math.abs(a - value) ? b : a),
    presets[0] ?? value,
  );
}

// A numeric reading pref, stored as `String(n)` (legacy format preserved). A
// missing/empty/garbage/out-of-range value snaps back to `def` — crucially a
// MISSING key must use `def`, NOT coerce to 0 (for padding min 0, the old
// `Number(null) === 0` silently overrode the default — the "first launch shows
// 8px in Settings but 0px gutter" bug). Bounds are wider than the preset band so
// a hand-edited value is honoured.
function numPref(key: string, legacyKey: string, min: number, max: number, def: number) {
  return persisted(key, def, {
    ...createDualKeyStorage(key, legacyKey),
    serialize: String,
    deserialize: (raw) => {
      if (raw === "") return def;
      const n = Number(raw);
      return Number.isFinite(n) && n >= min && n <= max ? n : def;
    },
  });
}

function displayScale(raw: string): number {
  const scale = Number(raw);
  return scale >= 0.7 && scale <= 1.25 ? scale : FONT_SCALE_DEFAULT;
}

// Storage access can fail even at the localStorage getter in private mode.
// Neither the one-time import nor the compatibility copy owns the live store.
function withFontStorage(storage: KvStorage | undefined, update: (source: KvStorage) => void) {
  try {
    const source = storage ?? globalThis.localStorage;
    if (source) update(source);
  } catch {
    // Keep the live store available in memory on privacy or quota errors.
  }
}

// The key itself identifies the units. A failed write leaves the complete
// source intact for the next launch, including already converted v4 picks.
export function createFontScaleStore(storage?: KvStorage, changes?: StorageChanges) {
  withFontStorage(storage, (source) => {
    if (source.getItem(FONT_KEY) === null) {
      const legacyDisplay = source.getItem(LEGACY_DISPLAY_FONT_KEY);
      if (legacyDisplay !== null) {
        source.setItem(FONT_KEY, String(displayScale(legacyDisplay)));
      } else {
        const raw = source.getItem(LEGACY_FONT_KEY);
        const scale =
          raw === null
            ? FONT_SCALE_DEFAULT
            : readDualStorage(FONT_SCALE_MIGRATION_V4_KEY, LEGACY_FONT_SCALE_MIGRATION_V4_KEY, source) === "1"
              ? displayScale(raw)
              : migrateLegacyPhysicalFontScale(
                  Number(raw),
                  readDualStorage(FONT_SCALE_MIGRATION_V3_KEY, LEGACY_FONT_SCALE_MIGRATION_V3_KEY, source) === "1",
                );
        source.setItem(FONT_KEY, String(scale));
      }
    }
  });
  return persisted<number>(FONT_KEY, FONT_SCALE_DEFAULT, {
    ...createDualKeyStorage(FONT_KEY, LEGACY_DISPLAY_FONT_KEY, storage, changes),
    serialize: String,
    deserialize: displayScale,
  });
}

export function readingSettingsFixture(scale: number): Record<string, string> {
  return { [FONT_KEY]: String(scale), "matrix:vim": "1" };
}

const fontScaleStore = createFontScaleStore();
const paddingStore = numPref(PAD_KEY, LEGACY_PAD_KEY, 0, 96, PADDING_DEFAULT);
// The variant store keeps the raw id but resolves unknown/missing ids to the
// default preset on read (so the dropdown always has a valid selection).
const fontVariantStore = persisted(VARIANT_KEY, DEFAULT_FONT_ID, {
  ...createDualKeyStorage(VARIANT_KEY, LEGACY_VARIANT_KEY),
  serialize: (id) => id,
  deserialize: (raw) => getFontPreset(raw).id,
});

// Combine the four independent stores. The returned object is fresh per render
// (fine — it's a hook return, not a getSnapshot), and consumers destructure to
// stable primitives; a component re-renders only when a store it reads changes.
export function useReadingSettings(): ReadingSettings {
  return {
    fontScale: useStore(fontScaleStore),
    padding: useStore(paddingStore),
    // Fixed by design (not a Setting): reading prose and the Prompt use 1.6.
    lineHeight: LINE_HEIGHT_DEFAULT,
    fontVariant: useStore(fontVariantStore),
  };
}

export function setFontScale(scale: number): void {
  fontScaleStore.set(scale);
  withFontStorage(undefined, (storage) => {
    if (storage.getItem(FONT_KEY) === String(scale)) {
      storage.setItem(FONT_SCALE_MIGRATION_V4_KEY, "1");
    }
  });
}

export function setPadding(px: number): void {
  paddingStore.set(px);
}

export function setFontVariant(id: string): void {
  fontVariantStore.set(id);
}

/** Apply concrete scale-dependent values; the nominal Transcript layout unit
 * is kept unscaled so each Markdown chunk applies its scale exactly once. */
export function applyDocumentFontScale(
  root: HTMLElement,
  fontScale: number,
  lineHeight: number,
): void {
  const physical = physicalFontScale(fontScale);
  const uiUnit = `${Number((16 * physical).toFixed(4))}px`;
  root.style.fontSize = `${String(Number((physical * 100).toFixed(4)))}%`;
  root.style.setProperty("--matrix-font-scale", String(physical));
  root.style.setProperty("--cowboy-font-scale", String(physical));
  root.style.setProperty("--matrix-ui-unit", uiUnit);
  root.style.setProperty("--cowboy-ui-unit", uiUnit);
  root.style.setProperty("--matrix-reading-line-height", String(lineHeight));
  root.style.setProperty("--cowboy-reading-line-height", String(lineHeight));
  publishTranscriptScale(root, String(physical));
}

/**
 * Apply the reading settings GLOBALLY: scale the root <html> font-size for
 * rem/em surfaces and publish an explicit length for Matrix's design tokens.
 * Unlike rem, that unit follows the chosen scale even when the browser clamps
 * the root font size to its minimum. The reading line-height variable lets the
 * composer (CodeMirror theme + native textarea) match the prose leading.
 * px-based layout (MUI spacing, safe-area insets) holds. Mount once at the app
 * root (see main.tsx).
 */
export function useGlobalFontScale(): void {
  const { fontScale, lineHeight } = useReadingSettings();
  // This controls the geometry of the entire app. Apply it before paint so the
  // first visible frame does not render at 100% and then jump to the persisted
  // scale (a sizeable CLS on both Desktop and Mobile).
  useLayoutEffect(() => {
    const root = globalThis.document?.documentElement;
    if (!root) return;
    applyDocumentFontScale(root, fontScale, lineHeight);
  }, [fontScale, lineHeight]);
}

/**
 * Lazily inject the @fontsource faces for the currently selected reading font,
 * and expose the resolved family stack via the `--matrix-reading-font` CSS
 * variable. Mount once at the app root (see main.tsx). The selected face's
 * woff2 is fetched only when first chosen; the default "System" preset loads
 * nothing. Mirrors liveview's useFont.
 */
export function useReadingFontFaces(): void {
  const { fontVariant } = useReadingSettings();
  useLayoutEffect(() => {
    const preset = getFontPreset(fontVariant);
    globalThis.document?.documentElement.style.setProperty("--matrix-reading-font", preset.stack);
    globalThis.document?.documentElement.style.setProperty("--cowboy-reading-font", preset.stack);
    // Without a network the next face of the stack is shown. A rejection here
    // would look like a missing part of the app and replace the whole page.
    preset.load().catch(() => undefined);
  }, [fontVariant]);
}
