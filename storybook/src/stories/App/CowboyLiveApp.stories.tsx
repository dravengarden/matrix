import React, { Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";
import { expect, waitFor } from "storybook/test";
import preview from "../../../.storybook/preview";
import { Box, useTheme } from "@mui/material";
import { getReviewDevice, isReviewMode } from "@columbus/storybook-addon-apple-device/review";
import { useAppLayoutHooks } from "@cowboy/web/appLayoutHooks";
import { initializeAppIcons } from "@cowboy/web/appIcons";
import { ProductAuthGate } from "@cowboy/web/auth/ProductAuthGate";
import { BootSkeleton } from "@cowboy/web/BootSkeleton";
import { DesktopApp } from "@cowboy/web/desktop/DesktopApp";
import { DocumentNotifications } from "@cowboy/web/documents/DocumentNotifications";
import { EditorExtensionsDialog } from "@cowboy/web/editorExtensions/EditorExtensionsDialog";
import { MobileApp } from "@cowboy/web/mobile/MobileApp";
import { SessionActionWaitDialog } from "@cowboy/web/SessionActionWaitDialog";
import { SurfaceScope, type SurfaceProfile } from "@cowboy/web/surface/SurfaceProfile";
import { useThemeMode, type Mode as ThemeMode } from "@cowboy/web/theme";
import { UndoHistoryHost } from "@cowboy/web/UndoHistorySheet";
import { useStoreSelector } from "@cowboy/web/store";
import { loadProviderCatalog } from "@cowboy/web/providerCatalogRegistry";
import { activateScenario, focusScenarioSession } from "../../runtime/activateScenario";
import type { LiveScenarioId } from "../../runtime/mockCowboyFixtures";
import { installDesktopLiveCatalog } from "../../runtime/mockCowboyServer";
import { registerMatrixReviewRuntime } from "../../runtime/reviewRuntime";

initializeAppIcons();

const DESKTOP_PROFILE: SurfaceProfile = {
  kind: "desktop",
  input: "keyboard-pointer",
  touchCapable: false,
  finePointer: true,
  hover: true,
};

const MOBILE_PROFILE: SurfaceProfile = {
  kind: "mobile",
  input: "touch",
  touchCapable: true,
  finePointer: false,
  hover: false,
};

const TABLET_PROFILE: SurfaceProfile = {
  kind: "tablet",
  input: "touch",
  touchCapable: true,
  finePointer: false,
  hover: false,
};

type SurfaceKind = "desktop" | "mobile" | "tablet";

function profileFor(surface: SurfaceKind): SurfaceProfile {
  if (surface === "desktop") return DESKTOP_PROFILE;
  if (surface === "tablet") return TABLET_PROFILE;
  return MOBILE_PROFILE;
}

const REVIEW_MODE = isReviewMode();

/**
 * Storybook Review owns the device: the emulated device's surface wins over
 * the story arg and the viewport width, so a landscape iPhone stays mobile.
 */
function reviewSurface(): SurfaceKind | null {
  const device = getReviewDevice();
  if (device) return device.surface;
  const attr = globalThis.document?.documentElement.getAttribute("data-sbr-surface");
  return attr === "mobile" || attr === "tablet" || attr === "desktop" ? attr : null;
}

/** Outside review mode the toolbar's appearance global drives the theme. */
function useToolbarThemeMode(): [ThemeMode, (mode: ThemeMode) => void] {
  const muiTheme = useTheme();
  const [themeMode, setThemeMode] = useState<ThemeMode>(muiTheme.palette.mode);
  useEffect(() => {
    setThemeMode(muiTheme.palette.mode);
  }, [muiTheme.palette.mode]);
  return [themeMode, setThemeMode];
}

/** In review mode the app's persisted Settings own the theme. */
function useAppThemeMode(): [ThemeMode, (mode: ThemeMode) => void] {
  const { mode, setMode } = useThemeMode();
  return [mode, setMode];
}

// Review mode is fixed for the document's lifetime, so the hook is too.
const useHostThemeMode = REVIEW_MODE ? useAppThemeMode : useToolbarThemeMode;

function CowboyLiveAppHost({
  surface,
  scenario,
}: {
  surface: SurfaceKind;
  scenario: LiveScenarioId;
}) {
  const [themeMode, setThemeMode] = useHostThemeMode();
  useAppLayoutHooks();

  // Sync scenario and persisted active session before initial mount so
  // DesktopApp & MobileApp land straight on the scenario's target session.
  const lastScenarioRef = useRef<LiveScenarioId | null>(null);
  if (lastScenarioRef.current !== scenario) {
    lastScenarioRef.current = scenario;
    activateScenario(scenario);
  }

  // The story arg owns the scenario; the review runtime's `scenario` setting
  // writes that arg through the bridge's args path.
  const scenarioRef = useRef(scenario);
  scenarioRef.current = scenario;
  useEffect(
    () => (REVIEW_MODE ? registerMatrixReviewRuntime(() => scenarioRef.current) : undefined),
    [],
  );

  const sessionsLoaded = useStoreSelector((s) => s.sessionsLoaded);
  useEffect(() => {
    if (!sessionsLoaded) return undefined;
    return focusScenarioSession();
  }, [scenario, sessionsLoaded]);

  const effectiveSurface = (REVIEW_MODE ? reviewSurface() : null) ?? surface;
  const isDesktop = effectiveSurface === "desktop";
  const [desktopCatalogReady, setDesktopCatalogReady] = useState(false);
  useLayoutEffect(() => {
    if (!isDesktop) return undefined;
    const restore = installDesktopLiveCatalog();
    let disposed = false;
    setDesktopCatalogReady(false);
    void loadProviderCatalog(true).then(
      () => {
        if (!disposed) setDesktopCatalogReady(true);
      },
      (error) => {
        if (!disposed) console.error("Desktop LiveApp catalog fixture invalid", error);
      },
    );
    return () => {
      disposed = true;
      restore();
    };
  }, [isDesktop]);

  return (
    <SurfaceScope profile={profileFor(effectiveSurface)}>
      <Box
        data-matrix-live-app={effectiveSurface}
        data-matrix-live-scenario={scenario}
        data-matrix-live-ready={
          isDesktop && sessionsLoaded && desktopCatalogReady ? "true" : undefined
        }
        data-cowboy-live-app={effectiveSurface}
        data-cowboy-live-scenario={scenario}
        data-cowboy-live-ready={
          isDesktop && sessionsLoaded && desktopCatalogReady ? "true" : undefined
        }
        sx={{
          height: "100dvh",
          width: "100%",
          overflow: "hidden",
          display: "flex",
          flexDirection: "column",
          bgcolor: "background.default",
          color: "text.primary",
        }}
      >
        <ProductAuthGate>
          <Suspense fallback={<BootSkeleton />}>
            {isDesktop ? (
              desktopCatalogReady ? (
                <DesktopApp themeMode={themeMode} onSetThemeMode={setThemeMode} />
              ) : (
                <BootSkeleton />
              )
            ) : (
              <MobileApp themeMode={themeMode} onSetThemeMode={setThemeMode} />
            )}
          </Suspense>
          <DocumentNotifications mobile={!isDesktop} />
          <UndoHistoryHost />
          <SessionActionWaitDialog />
          <EditorExtensionsDialog />
        </ProductAuthGate>
      </Box>
    </SurfaceScope>
  );
}

const meta = preview.meta({
  title: "App/Matrix Live App",
  component: CowboyLiveAppHost,
  parameters: {
    layout: "fullscreen",
    // Story Bar (Storybook Canvas top-bar centre). Ids bind to the review
    // runtime in `runtime/reviewRuntime.ts`; destructive actions stay in `⋯`.
    review: {
      bar: [
        {
          id: "bar",
          type: "Bar",
          children: [
            "scenario",
            "runState",
            "connection",
            "d1",
            "play",
            "pause",
            "step",
            "inject",
            "d2",
            "streamSpeed",
            "queued",
            "drafts",
            "planSteps",
            "disconnect",
          ],
        },
        {
          id: "scenario",
          type: "Select",
          label: "Scenario",
          bind: "settings.scenario",
          priority: 1,
        },
        {
          id: "runState",
          type: "Select",
          label: "Run state",
          bind: "settings.runState",
          priority: 3,
        },
        {
          id: "connection",
          type: "Select",
          label: "Connection",
          bind: "settings.connection",
          priority: 1,
        },
        { id: "d1", type: "Divider" },
        { id: "play", type: "Action", label: "Play", action: "play", icon: "play", priority: 1 },
        {
          id: "pause",
          type: "Action",
          label: "Pause",
          action: "pause",
          icon: "pause",
          priority: 2,
        },
        { id: "step", type: "Action", label: "Step", action: "step", icon: "step", priority: 4 },
        {
          id: "inject",
          type: "ActionMenu",
          label: "Inject",
          priority: 1,
          children: ["injApproval", "injTool", "injToolError", "injTurnError"],
        },
        { id: "injApproval", type: "Action", label: "Approval request", action: "approval" },
        { id: "injTool", type: "Action", label: "Tool call", action: "toolCall" },
        { id: "injToolError", type: "Action", label: "Tool error", action: "toolError" },
        { id: "injTurnError", type: "Action", label: "Turn error", action: "turnError" },
        { id: "d2", type: "Divider" },
        {
          id: "streamSpeed",
          type: "Segmented",
          label: "Stream speed",
          bind: "settings.streamSpeed",
          pin: "menu",
        },
        {
          id: "queued",
          type: "Select",
          label: "Queued items",
          bind: "settings.queued",
          pin: "menu",
        },
        { id: "drafts", type: "Select", label: "Drafts", bind: "settings.drafts", pin: "menu" },
        {
          id: "planSteps",
          type: "Select",
          label: "Plan steps",
          bind: "settings.planSteps",
          pin: "menu",
        },
        {
          id: "disconnect",
          type: "Action",
          label: "Disconnect",
          action: "disconnect",
          icon: "unplug",
          tone: "danger",
          confirm: "Drop the live socket?",
        },
      ],
    },
  },
});

export const DesktopLiveWorkspace = meta.story({
  name: "Desktop · Live Interactive App",
  args: { surface: "desktop", scenario: "workspace" },
  parameters: {
    appleDevice: {
      defaults: {
        device: "desktop",
        appearance: "dark",
      },
    },
  },
});

export const DesktopPendingApproval = meta.story({
  name: "Desktop · Live Approval & Review",
  args: { surface: "desktop", scenario: "approval" },
  parameters: {
    appleDevice: {
      defaults: {
        device: "desktop",
        appearance: "dark",
      },
    },
  },
});

export const DesktopEmptyWorkspace = meta.story({
  name: "Desktop · Fresh Empty Workspace",
  args: { surface: "desktop", scenario: "empty" },
  parameters: {
    appleDevice: {
      defaults: {
        device: "desktop",
        appearance: "dark",
      },
    },
  },
});

export const DesktopRecentPalette = meta.story({
  name: "Desktop · Command Palette (12 recents)",
  args: { surface: "desktop", scenario: "palette" },
  parameters: {
    appleDevice: {
      defaults: { device: "desktop", appearance: "dark" },
    },
  },
  play: async ({ canvasElement }) => {
    const surface = REVIEW_MODE ? reviewSurface() : null;
    if (surface && surface !== "desktop") return;
    const search = await waitFor(() => {
      const button = canvasElement.querySelector<HTMLButtonElement>('button[aria-label="Search workspace (/)"]');
      expect(button).toBeEnabled();
      return button!;
    }, { timeout: 15_000 });
    search.click();
    await waitFor(() => {
      const recent = canvasElement.ownerDocument.querySelector('[data-desktop-palette] [data-picker-group="recent"]');
      expect(recent?.textContent?.replace(/\s/g, "")).toBe("Recent12");
    });
  },
});

export const MobileLiveWorkspace = meta.story({
  name: "iPhone · Live Interactive App",
  args: { surface: "mobile", scenario: "workspace" },
  parameters: {
    appleDevice: {
      defaults: {
        device: "iphone-18-pro",
        orientation: "portrait",
        appearance: "dark",
      },
    },
  },
});

export const MobileBrowserSessions = meta.story({
  name: "iPhone · Open a standalone browser from Sessions",
  args: { surface: "mobile", scenario: "workspace" },
  parameters: { appleDevice: { defaults: { device: "iphone-18-pro", orientation: "portrait" } } },
  play: async ({ canvasElement }) => {
    // The scenario focuses its session on mount, closing any open drawer.
    const row = await waitFor(() => {
      expect(canvasElement.querySelector('[data-desktop-item="sess-live-ui"].Mui-selected')).toBeTruthy();
      const browser = canvasElement.querySelector<HTMLElement>('[data-workspace-kind="browser"]');
      if (!browser) throw new Error("Waiting for the browser row");
      expect(browser.textContent).toContain("Research");
      return browser;
    });
    await waitFor(() => {
      canvasElement.querySelector<HTMLElement>('[aria-label="Open sessions"]')?.click();
      expect(row.getBoundingClientRect().left).toBeGreaterThanOrEqual(0);
    });
  },
});

export const MobilePendingApproval = meta.story({
  name: "iPhone · Live Approval & Review",
  args: { surface: "mobile", scenario: "approval" },
  parameters: {
    appleDevice: {
      defaults: {
        device: "iphone-18-pro",
        orientation: "portrait",
        appearance: "dark",
      },
    },
  },
});

export const TabletLiveWorkspace = meta.story({
  name: "iPad · Live Interactive App",
  args: { surface: "tablet", scenario: "workspace" },
  parameters: {
    appleDevice: {
      defaults: {
        device: "ipad-pro-13",
        orientation: "landscape",
        appearance: "dark",
      },
    },
  },
});
