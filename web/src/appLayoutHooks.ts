import { useContext } from "react";
import { SurfaceContext } from "./surface/SurfaceProfile";
import { useGlobalFontScale, useReadingFontFaces } from "./readingSettings";
import { useKeyboardInset } from "./keyboardInset";
import { useSheetFocusReveal } from "./sheetFocusReveal";

/**
 * The document-level layout effects every Matrix surface needs, shared by the
 * production root and full-app Storybook harnesses. Boot, auth, update and
 * service-worker wiring stay in `main.tsx`.
 */
export function useAppLayoutHooks(): void {
  // Lazy-load + apply the selected reading font (sets --cowboy-reading-font).
  useReadingFontFaces();
  // Apply the font-size scale as a global app text zoom (root <html> font-size).
  useGlobalFontScale();
  // Publish the keyboard overlap as `--kb-inset` so the composer lifts clear of
  // the keyboard + its iOS-native accessory bar.
  useKeyboardInset(useContext(SurfaceContext)?.input);
  // Keep a focused sheet field above the keyboard and the sheet footer.
  useSheetFocusReveal();
}
