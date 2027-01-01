import React, { Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";
import { waitFor } from "@construct/react/testing";
import preview from "../../../.construct/preview";
import { Box } from "@mui/material";
import { useAppLayoutHooks } from "@cowboy/web/appLayoutHooks";
import { initializeAppIcons } from "@cowboy/web/appIcons";
import { ProductAuthGate } from "@cowboy/web/auth/ProductAuthGate";
import { BootSkeleton } from "@cowboy/web/BootSkeleton";
import { DesktopApp } from "@cowboy/web/desktop/DesktopApp";
import { DocumentNotifications } from "@cowboy/web/documents/DocumentNotifications";
import { EditorExtensionsDialog } from "@cowboy/web/editorExtensions/EditorExtensionsDialog";
import { MobileApp } from "@cowboy/web/mobile/MobileApp";
import { SessionActionWaitDialog } from "@cowboy/web/SessionActionWaitDialog";
import { SurfaceScope, type SurfaceKind } from "@cowboy/web/surface/SurfaceProfile";
import { useThemeMode } from "@cowboy/web/theme";
import { UndoHistoryHost } from "@cowboy/web/UndoHistorySheet";
import { useStoreSelector } from "@cowboy/web/store";
import { loadProviderCatalog } from "@cowboy/web/providerCatalogRegistry";
import { check } from "../../runtime/check";
import { activateScenario, focusScenarioSession } from "../../runtime/activateScenario";
import type { LiveScenarioId } from "../../runtime/mockMatrixFixtures";
import { installDesktopLiveCatalog } from "../../runtime/mockMatrixServer";
import { framedSurface, SURFACES } from "../../runtime/surface";

initializeAppIcons();

function MatrixLiveAppHost({
  surface,
  scenario,
}: {
  surface: SurfaceKind;
  scenario: LiveScenarioId;
}) {
  const { mode: themeMode, setMode: setThemeMode } = useThemeMode();
  useAppLayoutHooks();

  // Sync scenario and persisted active session before initial mount so
  // DesktopApp & MobileApp land straight on the scenario's target session.
  const lastScenarioRef = useRef<LiveScenarioId | null>(null);
  if (lastScenarioRef.current !== scenario) {
    lastScenarioRef.current = scenario;
    activateScenario(scenario);
  }

  const sessionsLoaded = useStoreSelector((s) => s.sessionsLoaded);
  useEffect(() => {
    if (!sessionsLoaded) return undefined;
    return focusScenarioSession();
  }, [scenario, sessionsLoaded]);

  const effectiveSurface = framedSurface() ?? surface;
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
    <SurfaceScope profile={SURFACES[effectiveSurface]}>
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
  component: MatrixLiveAppHost,
});

export const DesktopLiveWorkspace = meta.story({
  name: "Desktop · Live Interactive App",
  args: { surface: "desktop", scenario: "workspace" },
});

export const DesktopPendingApproval = meta.story({
  name: "Desktop · Live Approval & Review",
  args: { surface: "desktop", scenario: "approval" },
});

export const DesktopEmptyWorkspace = meta.story({
  name: "Desktop · Fresh Empty Workspace",
  args: { surface: "desktop", scenario: "empty" },
});

export const DesktopRecentPalette = meta.story({
  name: "Desktop · Command Palette (12 recents)",
  args: { surface: "desktop", scenario: "palette" },
  play: async ({ canvasElement }) => {
    if ((framedSurface() ?? "desktop") !== "desktop") return;
    const search = await waitFor(() => {
      const button = canvasElement.querySelector<HTMLButtonElement>('button[aria-label="Search workspace (/)"]');
      check(button && !button.disabled, "the search button is not enabled");
      return button;
    }, { timeout: 15_000 });
    search.click();
    await waitFor(() => {
      const recent = canvasElement.ownerDocument.querySelector('[data-desktop-palette] [data-picker-group="recent"]');
      check(recent?.textContent?.replace(/\s/g, "") === "Recent12", "the palette does not show 12 recents");
    });
  },
});

export const MobileLiveWorkspace = meta.story({
  name: "iPhone · Live Interactive App",
  args: { surface: "mobile", scenario: "workspace" },
});

export const MobileBrowserSessions = meta.story({
  name: "iPhone · Open a standalone browser from Sessions",
  args: { surface: "mobile", scenario: "workspace" },
  play: async ({ canvasElement }) => {
    // The scenario focuses its session on mount, closing any open drawer.
    const row = await waitFor(() => {
      check(canvasElement.querySelector('[data-desktop-item="sess-live-ui"].Mui-selected'), "no session is selected");
      const browser = canvasElement.querySelector<HTMLElement>('[data-workspace-kind="browser"]');
      check(browser && browser.textContent?.includes("Research"), "no browser row");
      return browser;
    });
    await waitFor(() => {
      canvasElement.querySelector<HTMLElement>('[aria-label="Open sessions"]')?.click();
      check(row.getBoundingClientRect().left >= 0, "the drawer is closed");
    });
  },
});

export const MobilePendingApproval = meta.story({
  name: "iPhone · Live Approval & Review",
  args: { surface: "mobile", scenario: "approval" },
});

export const TabletLiveWorkspace = meta.story({
  name: "iPad · Live Interactive App",
  args: { surface: "tablet", scenario: "workspace" },
});
