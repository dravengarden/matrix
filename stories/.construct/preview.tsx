import { pageTheme } from "@construct/core/environment";
import { definePreview } from "@construct/react/story";
import { KeyClaimRoot } from "@cowboy/web/ui";
import React, { useLayoutEffect } from "react";
import { Box, CssBaseline, GlobalStyles, ThemeProvider } from "@mui/material";
import {
  useGlobalFontScale,
  useReadingFontFaces,
} from "@cowboy/web/readingSettings";
import { ServicesProvider } from "@cowboy/web/services";
import { SurfaceScope, type SurfaceKind } from "@cowboy/web/surface/SurfaceProfile";
import {
  buildUnifiedScrollbarStyles,
  useUiTokens,
} from "@cowboy/web/ui";
import { setThemeMode } from "@cowboy/web/ui/themes/runtime";
import { useThemeMode } from "@cowboy/web/theme";
import productPage from "../../web/index.html?raw";
import { installMockRuntime } from "../src/runtime/mockRuntime";
import { framedSurface, SURFACES } from "../src/runtime/surface";

installMockRuntime();
// A browser refuses to vibrate before the first touch and reports it as an error.
Object.defineProperty(navigator, "vibrate", { value: () => true });
setThemeMode(pageTheme());

// The document rules of the product itself: safe areas, scroll lock, sheets.
const documentStyle = document.createElement("style");
documentStyle.textContent = /<style>([\s\S]*?)<\/style>/.exec(productPage)?.[1] ?? "";
if (!documentStyle.textContent) throw new Error("web/index.html has no <style> block");
document.head.append(documentStyle);

const FIXED_STORY_CLOCK = {
  now: () => Date.UTC(2026, 11, 1, 13, 30, 0),
};

function UnifiedScrollbarBridge(): React.JSX.Element {
  const tokens = useUiTokens();
  return <GlobalStyles styles={buildUnifiedScrollbarStyles(tokens)} />;
}

/** The persisted Settings own theme, font, scale and line height, as in the app. */
function AppSettings({
  surfaceKind,
  children,
}: {
  surfaceKind: SurfaceKind;
  children: React.ReactNode;
}) {
  // Same theme source as the production root (web/src/main.tsx).
  const { theme } = useThemeMode();
  // Same root font scale, line height and reading font as the production root
  // (useAppLayoutHooks). Most stories do not mount the app, so without this the root
  // stays at the browser's 16px and every rem-sized surface renders at 154%.
  useReadingFontFaces();
  useGlobalFontScale();
  useLayoutEffect(() => {
    // Surface geometry, not a Setting: mirrors SurfaceProvider.
    globalThis.document?.documentElement.style.setProperty(
      "--cowboy-desktop-size-unit",
      surfaceKind === "desktop" ? "var(--cowboy-ui-unit, 1rem)" : "16px",
    );
  }, [surfaceKind]);
  return (
    <ThemeProvider theme={theme} storageManager={null}>
      <CssBaseline enableColorScheme />
      {children}
    </ThemeProvider>
  );
}

function storyStage(Story: () => React.ReactNode): React.ReactElement {
  return (
    <Box
      data-matrix-story-stage="true"
      sx={{
        minHeight: "100%",
        width: "100%",
        bgcolor: "background.default",
        color: "text.primary",
        boxSizing: "border-box",
      }}
    >
      <Story />
    </Box>
  );
}

export default definePreview({
  decorators: [
    (Story) => {
      const surface = framedSurface() ?? "desktop";
      return (
        <SurfaceScope profile={SURFACES[surface]}>
          <ServicesProvider services={{ clock: FIXED_STORY_CLOCK }}>
            <AppSettings surfaceKind={surface}>
              <UnifiedScrollbarBridge />
              <KeyClaimRoot>{storyStage(Story)}</KeyClaimRoot>
            </AppSettings>
          </ServicesProvider>
        </SurfaceScope>
      );
    },
  ],
});
